use std::fmt::Write as _;

use crate::document::{BlockKind, DocPath, DocumentText};
use crate::error::IndexError;
use crate::limits::Interrupt;

const ABBREVIATIONS: [&str; 31] = [
    "al", "apr", "art", "aug", "co", "corp", "dec", "dr", "e.g", "eq", "etc", "feb", "fig", "i.e",
    "inc", "jan", "jul", "jun", "ltd", "mar", "mr", "mrs", "ms", "no", "nov", "oct", "prof", "sec",
    "sep", "sept", "vs",
];

/// Counts the tokens of a text for [`read_within`].
///
/// A closure `Fn(&str) -> usize` is a counter. A counter that gives a
/// count for each piece of a text and a lower count for the whole text is
/// also correct, because [`read_within`] counts the text that it returns.
pub trait TokenCounter {
    /// Returns the number of tokens of `text`.
    fn count(&self, text: &str) -> usize;
}

impl<F: Fn(&str) -> usize> TokenCounter for F {
    fn count(&self, text: &str) -> usize {
        self(text)
    }
}

/// The counter that gives one token for each UTF-8 byte.
///
/// No tokenizer that has a token for each byte, such as the byte-level BPE
/// of GPT models, gives more tokens than bytes. So this count is an upper
/// bound when the exact tokenizer is not known.
#[derive(Debug, Clone, Copy, Default)]
pub struct ByteCounter;

impl TokenCounter for ByteCounter {
    fn count(&self, text: &str) -> usize {
        text.len()
    }
}

/// What part of a document a [`read_within`] result leaves out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmissionKind {
    /// The title.
    Title,
    /// One block or more, from the block of the retry locator.
    Blocks,
    /// The text of a block after its first sentence.
    Rest,
    /// The middle rows of a table.
    Rows,
}

/// A part of a document that a [`read_within`] result leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Omission {
    /// The kind of the part.
    pub kind: OmissionKind,
    /// The number of blocks or rows, or 1 for the title and for the end of a block.
    pub count: usize,
    /// The `PATH#PART` locator that reads the first omitted block again, or
    /// the path alone for the title.
    pub retry: String,
}

/// A document that fits a token budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetedRead {
    /// The text. Each omitted part has a marker such as
    /// `[3 blocks omitted -> read report.md#b7]`.
    pub text: String,
    /// The token count of `text`. It is never above the budget.
    pub tokens: usize,
    /// The omitted parts, in reading order.
    pub omissions: Vec<Omission>,
}

impl BudgetedRead {
    /// Returns `true` when the text holds the whole document.
    pub fn is_complete(&self) -> bool {
        self.omissions.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Omitted,
    Short,
    Full,
}

struct Unit {
    heading: bool,
    locator: Option<String>,
    full: String,
    short: Option<(String, Omission)>,
    level: Level,
}

/// Returns the text of `document` in at most `max_tokens` tokens of `counter`.
///
/// The whole document comes back when it fits. Otherwise the result keeps
/// the title and each heading, the first sentence of each paragraph, and
/// the header, the first row and the last row of each table. It then gives
/// the full text back to blocks in reading order while the budget permits.
/// When the budget is too small for that, it omits blocks from the end,
/// headings last, and gives no full text back. Each omitted part has a
/// marker with a locator that reads the part again, such as
/// `[2 rows omitted -> read invoice.md#b4]`. When the budget is too small
/// for the markers, the text is empty and [`BudgetedRead::omissions`]
/// still holds each locator.
///
/// A table is a block whose lines each start with `|`, or whose lines
/// each have the same number of tabs.
///
/// # Errors
///
/// [`IndexError::Cancelled`] or [`IndexError::Timeout`] from `interrupt`.
pub fn read_within(
    path: &DocPath,
    document: &DocumentText,
    max_tokens: usize,
    counter: &dyn TokenCounter,
    interrupt: &Interrupt,
) -> Result<BudgetedRead, IndexError> {
    let mut units = Vec::with_capacity(document.blocks.len() + 1);
    if !document.title.is_empty() {
        units.push(Unit {
            heading: true,
            locator: None,
            full: format!("# {}", document.title),
            short: None,
            level: Level::Full,
        });
    }
    for block in &document.blocks {
        interrupt.check()?;
        let retry = format!("{path}#{}", block.locator.as_str());
        let (full, short) = match block.kind {
            BlockKind::Title | BlockKind::Heading => (format!("## {}", block.text), None),
            BlockKind::Body => (block.text.clone(), shorten(&block.text, &retry)),
        };
        units.push(Unit {
            heading: block.kind != BlockKind::Body,
            locator: Some(retry),
            full,
            short,
            level: Level::Full,
        });
    }
    let tokens_of = |units: &[Unit]| counter.count(&render(path, units).0);
    if tokens_of(&units) > max_tokens {
        let order: Vec<usize> = (0..units.len())
            .rev()
            .filter(|&at| !units[at].heading)
            .chain((0..units.len()).rev().filter(|&at| units[at].heading))
            .collect();
        let omit = |units: &mut [Unit], count: usize| {
            for unit in units.iter_mut() {
                unit.level = if unit.short.is_some() {
                    Level::Short
                } else {
                    Level::Full
                };
            }
            for &at in &order[..count] {
                units[at].level = Level::Omitted;
            }
        };
        let (mut low, mut high) = (0, order.len());
        while low < high {
            interrupt.check()?;
            let middle = low + (high - low) / 2;
            omit(&mut units, middle);
            if tokens_of(&units) <= max_tokens {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        omit(&mut units, low);
        if low == 0 {
            let given = give_back(&mut units, max_tokens, counter, &tokens_of, interrupt)?;
            take_back_until_fits(&mut units, given, max_tokens, &tokens_of, interrupt)?;
        }
    }
    let (mut text, omissions) = render(path, &units);
    let mut tokens = counter.count(&text);
    if tokens > max_tokens {
        text.clear();
        tokens = counter.count(&text);
    }
    Ok(BudgetedRead {
        text,
        tokens,
        omissions,
    })
}

fn give_back(
    units: &mut [Unit],
    max_tokens: usize,
    counter: &dyn TokenCounter,
    tokens_of: &dyn Fn(&[Unit]) -> usize,
    interrupt: &Interrupt,
) -> Result<Vec<usize>, IndexError> {
    let mut spare = max_tokens.saturating_sub(tokens_of(units));
    let mut given = Vec::new();
    for (at, unit) in units.iter_mut().enumerate() {
        let Some((short, _)) = &unit.short else {
            continue;
        };
        interrupt.check()?;
        let extra = counter
            .count(&unit.full)
            .saturating_sub(counter.count(short));
        if extra <= spare {
            spare -= extra;
            unit.level = Level::Full;
            given.push(at);
        }
    }
    Ok(given)
}

fn take_back_until_fits(
    units: &mut [Unit],
    mut given: Vec<usize>,
    max_tokens: usize,
    tokens_of: &dyn Fn(&[Unit]) -> usize,
    interrupt: &Interrupt,
) -> Result<(), IndexError> {
    while tokens_of(units) > max_tokens {
        interrupt.check()?;
        let Some(at) = given.pop() else {
            break;
        };
        units[at].level = Level::Short;
    }
    Ok(())
}

fn render(path: &DocPath, units: &[Unit]) -> (String, Vec<Omission>) {
    let mut text = String::new();
    let mut omissions = Vec::new();
    let mut at = 0;
    while at < units.len() {
        let unit = &units[at];
        match (unit.level, &unit.short) {
            (Level::Full, _) | (Level::Short, None) => piece(&mut text, &unit.full),
            (Level::Short, Some((short, omission))) => {
                piece(&mut text, short);
                omissions.push(omission.clone());
            }
            (Level::Omitted, _) => {
                let Some(retry) = &unit.locator else {
                    omissions.push(Omission {
                        kind: OmissionKind::Title,
                        count: 1,
                        retry: path.to_string(),
                    });
                    at += 1;
                    continue;
                };
                let count = units[at..]
                    .iter()
                    .take_while(|unit| unit.level == Level::Omitted)
                    .count();
                let noun = if count == 1 { "block" } else { "blocks" };
                piece(
                    &mut text,
                    &format!("[{count} {noun} omitted -> read {retry}]"),
                );
                omissions.push(Omission {
                    kind: OmissionKind::Blocks,
                    count,
                    retry: retry.clone(),
                });
                at += count;
                continue;
            }
        }
        at += 1;
    }
    (text, omissions)
}

fn piece(text: &mut String, part: &str) {
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(part);
}

fn shorten(text: &str, retry: &str) -> Option<(String, Omission)> {
    if let Some(table) = table_frame(text, retry) {
        return Some(table);
    }
    let end = first_sentence_end(text)?;
    let short = format!("{} [rest omitted -> read {retry}]", &text[..end]);
    let omission = Omission {
        kind: OmissionKind::Rest,
        count: 1,
        retry: retry.to_owned(),
    };
    Some((short, omission))
}

fn table_frame(text: &str, retry: &str) -> Option<(String, Omission)> {
    let lines: Vec<&str> = text.lines().collect();
    let tabs = lines.first()?.matches('\t').count();
    let piped = lines.iter().all(|line| line.trim_start().starts_with('|'));
    let tabbed = tabs > 0 && lines.iter().all(|line| line.matches('\t').count() == tabs);
    if !piped && !tabbed {
        return None;
    }
    let rule =
        |line: &str| line.contains('-') && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
    let header = if piped && lines.get(1).is_some_and(|line| rule(line)) {
        2
    } else {
        1
    };
    let rows = lines.len().checked_sub(header + 2).filter(|&n| n > 0)?;
    let mut short = lines[..=header].join("\n");
    let noun = if rows == 1 { "row" } else { "rows" };
    let _ = write!(
        short,
        "\n[{rows} {noun} omitted -> read {retry}]\n{}",
        lines[lines.len() - 1]
    );
    let omission = Omission {
        kind: OmissionKind::Rows,
        count: rows,
        retry: retry.to_owned(),
    };
    Some((short, omission))
}

fn first_sentence_end(text: &str) -> Option<usize> {
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        let ends = match c {
            '。' | '！' | '？' => true,
            '.' | '!' | '?' => {
                let after = text[end..].trim_start_matches(['"', '\'', ')', '\u{201D}']);
                let gap = after.len() - after.trim_start().len();
                let next = after.trim_start().chars().next();
                gap > 0
                    && next
                        .is_some_and(|n| n.is_uppercase() || n.is_numeric() || "\"'([“".contains(n))
                    && !(c == '.' && is_abbreviation(&text[..at]))
            }
            _ => false,
        };
        if ends {
            let close = text[end..].len()
                - text[end..]
                    .trim_start_matches(['"', '\'', ')', '\u{201D}'])
                    .len();
            let end = end + close;
            return (!text[end..].trim().is_empty()).then_some(end);
        }
    }
    None
}

fn is_abbreviation(head: &str) -> bool {
    let word_start = head
        .rfind(|c: char| !(c.is_alphanumeric() || c == '.'))
        .map_or(0, |at| at + 1);
    let word = &head[word_start..];
    let mut letters = word.chars();
    letters.next().is_some_and(char::is_alphabetic) && letters.next().is_none()
        || ABBREVIATIONS
            .iter()
            .any(|abbreviation| word.eq_ignore_ascii_case(abbreviation))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_sentence_skips_abbreviations_and_decimals() {
        fn end(text: &str) -> Option<&str> {
            first_sentence_end(text).map(|end| &text[..end])
        }
        assert_eq!(
            end("Mr. Smith paid $4.50 to Acme Inc. on Monday. Then he left."),
            Some("Mr. Smith paid $4.50 to Acme Inc. on Monday.")
        );
        assert_eq!(end("One sentence only."), None);
        assert_eq!(
            end("See A. Jones, e.g. Section 4. The rest."),
            Some("See A. Jones, e.g. Section 4.")
        );
        assert_eq!(end("他来了。我走了。"), Some("他来了。"));
        assert_eq!(end("\"Quoted.\" Next."), Some("\"Quoted.\""));
    }
}
