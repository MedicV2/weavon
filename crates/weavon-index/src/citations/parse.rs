use std::ops::{Range, RangeInclusive};

use crate::fold::fold;

const MAX_DOI_BYTES: usize = 256;
const DOI_PREFIX_DIGITS: RangeInclusive<usize> = 4..=9;
const MAX_MARKER_NUMBERS: u32 = 64;
const MAX_ENTRY_NUMBER: u32 = 999;
const REFERENCE_HEADINGS: [&str; 7] = [
    "references",
    "bibliography",
    "workscited",
    "literaturecited",
    "referencelist",
    "sources",
    "citations",
];

pub(super) struct Word {
    pub(super) span: Range<usize>,
    pub(super) folded: String,
}

pub(super) fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                out.push(Word {
                    span: from..at,
                    folded: fold(&text[from..at]),
                });
                start = None;
            }
            _ => {}
        }
    }
    out
}

pub(super) fn is_reference_heading(text: &str) -> bool {
    let key: String = words(text)
        .into_iter()
        .map(|word| word.folded)
        .skip_while(|word| word.bytes().all(|b| b.is_ascii_digit()))
        .collect();
    REFERENCE_HEADINGS.contains(&key.as_str())
}

pub(super) fn dois(text: &str) -> Vec<(Range<usize>, String)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for (start, _) in text.match_indices("10.") {
        if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'.') {
            continue;
        }
        let digits = bytes[start + 3..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let slash = start + 3 + digits;
        if !DOI_PREFIX_DIGITS.contains(&digits) || bytes.get(slash) != Some(&b'/') {
            continue;
        }
        let suffix = text[slash + 1..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>'))
            .map_or(text.len(), |end| slash + 1 + end);
        let end = slash
            + 1
            + text[slash + 1..suffix]
                .trim_end_matches(['.', ',', ';', ':', ')', ']'])
                .len();
        if end > slash + 1 && end - start <= MAX_DOI_BYTES {
            out.push((start..end, text[start..end].to_lowercase()));
        }
    }
    out
}

pub(super) fn arxiv_ids(text: &str) -> Vec<(Range<usize>, String)> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    for prefix in ["arxiv:", "arxiv.org/abs/"] {
        for (at, _) in lower.match_indices(prefix) {
            let start = at + prefix.len();
            let start = start + text[start..].len() - text[start..].trim_start().len();
            let Some((id, end)) = arxiv_id(&lower[start..]) else {
                continue;
            };
            out.push((start..start + end, id));
        }
    }
    out.sort_by_key(|(span, _)| span.start);
    out
}

fn arxiv_id(text: &str) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let (id_end, id) =
        if digits(0) == 4 && bytes.get(4) == Some(&b'.') && (4..=5).contains(&digits(5)) {
            let end = 5 + digits(5);
            (end, text[..end].to_owned())
        } else {
            let archive = text
                .find(|c: char| !(c.is_ascii_lowercase() || c == '-' || c == '.'))
                .filter(|&end| end > 0 && bytes[end] == b'/')?;
            (digits(archive + 1) == 7).then_some(())?;
            let end = archive + 8;
            (end, text[..end].to_owned())
        };
    let mut end = id_end;
    if bytes.get(end) == Some(&b'v') && digits(end + 1) > 0 {
        end += 1 + digits(end + 1);
    }
    let alone = text[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric());
    alone.then_some((id, end))
}

pub(super) struct Entry {
    pub(super) number: Option<u32>,
    pub(super) block: usize,
    pub(super) span: Range<usize>,
}

fn entry_number(line: &str) -> Option<u32> {
    let digits_at = usize::from(line.starts_with('['));
    let digits = line[digits_at..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    if digits == 0 || digits > 4 {
        return None;
    }
    let closed = matches!(
        (digits_at, line[digits_at + digits..].chars().next()),
        (1, Some(']')) | (0, Some('.' | ')'))
    );
    closed.then_some(())?;
    line[digits_at..digits_at + digits].parse().ok()
}

pub(super) fn entries(block: usize, text: &str, out: &mut Vec<Entry>) {
    let mut offset = 0;
    for line in text.split('\n') {
        let start = offset + (line.len() - line.trim_start().len());
        let end = offset + line.trim_end().len();
        offset += line.len() + 1;
        if start >= end {
            continue;
        }
        match entry_number(&text[start..end]) {
            Some(number) => out.push(Entry {
                number: Some(number),
                block,
                span: start..end,
            }),
            None => match out.last_mut() {
                Some(last) if last.block == block && last.number.is_some() => last.span.end = end,
                _ => out.push(Entry {
                    number: None,
                    block,
                    span: start..end,
                }),
            },
        }
    }
}

pub(super) fn markers(text: &str) -> Vec<(Range<usize>, Vec<u32>)> {
    let mut out = Vec::new();
    for (open, _) in text.match_indices('[') {
        let Some(close) = text[open..].find(']').map(|at| open + at) else {
            continue;
        };
        let inside = &text[open + 1..close];
        if inside.is_empty()
            || !inside
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, ',' | '-' | '\u{2013}' | ' '))
        {
            continue;
        }
        let mut numbers = Vec::new();
        for part in inside.split(',') {
            let bounds: Vec<Option<u32>> = part
                .split(['-', '\u{2013}'])
                .map(|n| n.trim().parse().ok())
                .collect();
            match bounds.as_slice() {
                [Some(one)] => numbers.push(*one),
                [Some(low), Some(high)] if low <= high && high - low < MAX_MARKER_NUMBERS => {
                    numbers.extend(*low..=*high)
                }
                _ => {
                    numbers.clear();
                    break;
                }
            }
        }
        if !numbers.is_empty() && numbers.iter().all(|&n| n <= MAX_ENTRY_NUMBER) {
            out.push((open..close + 1, numbers));
        }
    }
    out
}

pub(super) struct AuthorYear {
    pub(super) span: Range<usize>,
    pub(super) surname: String,
    pub(super) year: String,
}

pub(super) fn author_years(text: &str) -> Vec<AuthorYear> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for at in 0..text.len().saturating_sub(3) {
        let is_year = bytes[at..at + 4].iter().all(u8::is_ascii_digit)
            && matches!(&bytes[at..at + 2], b"19" | b"20")
            && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric());
        if !is_year {
            continue;
        }
        let mut year_end = at + 4;
        if bytes.get(year_end).is_some_and(u8::is_ascii_lowercase) {
            year_end += 1;
        }
        if bytes.get(year_end).is_some_and(u8::is_ascii_alphanumeric) {
            continue;
        }
        let (names, end) = if let Some(head) = text[..at].strip_suffix(", ") {
            (
                closes_parenthetical(head, &text[year_end..]).then_some(head),
                year_end,
            )
        } else if let Some(head) = text[..at].strip_suffix('(')
            && bytes.get(year_end) == Some(&b')')
        {
            (Some(head.trim_end()), year_end + 1)
        } else {
            (None, year_end)
        };
        let Some(names) = names else {
            continue;
        };
        let Some(start) = trailing_names(names) else {
            continue;
        };
        if let Some(surname) = first_surname(&names[start..]) {
            out.push(AuthorYear {
                span: start..end,
                surname,
                year: text[at..at + 4].to_owned(),
            });
        }
    }
    out
}

fn closes_parenthetical(head: &str, tail: &str) -> bool {
    let paren = head
        .rfind(['(', ';'])
        .and_then(|open| head[..=open].rfind('('));
    paren.is_some_and(|paren| !head[paren..].contains(')') && tail.starts_with([')', ';']))
}

fn trailing_names(text: &str) -> Option<usize> {
    let mut offset = 0;
    let words: Vec<(usize, &str)> = text
        .split(' ')
        .map(|word| {
            let start = offset;
            offset += word.len() + 1;
            (start, word.trim_start_matches(['(', ';']))
        })
        .collect();
    let capital = |word: &str| word.starts_with(char::is_uppercase);
    match words.as_slice() {
        [.., (start, first), (_, "et"), (_, "al.")] if capital(first) => Some(*start),
        [.., (start, first), (_, "and" | "&"), (_, second)]
            if capital(first) && capital(second) =>
        {
            Some(*start)
        }
        [.., (start, last)] if capital(last) => Some(*start),
        _ => None,
    }
    .map(|start| start + text[start..].len() - text[start..].trim_start_matches(['(', ';']).len())
}

fn first_surname(item: &str) -> Option<String> {
    let item = item.strip_suffix(" et al.").unwrap_or(item);
    let first = item
        .split(" and ")
        .next()
        .and_then(|part| part.split(" & ").next())?
        .trim();
    let valid = first.starts_with(char::is_uppercase)
        && first
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '-' | '\''));
    valid.then(|| fold(first))
}

pub(super) fn entry_matches(entry: &str, surname: &str, year: &str) -> bool {
    let words = words(entry);
    let dated = words.iter().any(|word| {
        word.folded == year || (word.folded.len() == 5 && word.folded.starts_with(year))
    });
    first_author(&words).is_some_and(|word| word.folded == surname) && dated
}

fn first_author(words: &[Word]) -> Option<&Word> {
    words.iter().find(|word| {
        word.folded.chars().count() > 1 && !word.folded.bytes().all(|b| b.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_found_with_their_ranges() {
        let text =
            "See doi:10.5555/wv.2021.0007. Also https://doi.org/10.1000/ABC-1); not 210.1234/x.";
        let found: Vec<String> = dois(text).into_iter().map(|(_, key)| key).collect();
        assert_eq!(found, ["10.5555/wv.2021.0007", "10.1000/abc-1"]);
        let text = "arXiv:2104.01234v2 and arxiv.org/abs/hep-th/9901001, not arXiv:21.1";
        let found: Vec<String> = arxiv_ids(text).into_iter().map(|(_, key)| key).collect();
        assert_eq!(found, ["2104.01234", "hep-th/9901001"]);
    }

    #[test]
    fn markers_and_entries_carry_their_numbers() {
        let found: Vec<Vec<u32>> = markers("as in [2], [4-6], [1, 3] but not [a] or [2023-2025]")
            .into_iter()
            .map(|(_, numbers)| numbers)
            .collect();
        assert_eq!(found, [vec![2], vec![4, 5, 6], vec![1, 3]]);
        let mut out = Vec::new();
        entries(
            0,
            "[1] A. Lima. One.\n  Venue, 2019.\n[2] B. Okafor. Two.",
            &mut out,
        );
        let numbers: Vec<Option<u32>> = out.iter().map(|entry| entry.number).collect();
        assert_eq!(numbers, [Some(1), Some(2)]);
        assert_eq!(out[0].span, 0..32);
    }

    #[test]
    fn author_year_citations_give_the_first_surname() {
        let text =
            "as shown (Lima et al., 2021; Chen & Diaz, 2018b) and Park (2020) found, not in 2019.";
        let found: Vec<(String, String)> = author_years(text)
            .into_iter()
            .map(|cite| (cite.surname, cite.year))
            .collect();
        assert_eq!(
            found,
            [
                ("lima".to_owned(), "2021".to_owned()),
                ("chen".to_owned(), "2018".to_owned()),
                ("park".to_owned(), "2020".to_owned()),
            ]
        );
        assert!(entry_matches(
            "Lima, A., & Chen, C. (2021). Title.",
            "lima",
            "2021"
        ));
        assert!(entry_matches(
            "[4] A. Lima, C. Chen. Title. 2021a.",
            "lima",
            "2021"
        ));
        assert!(!entry_matches(
            "Chen, C., & Lima, A. (2021). Title.",
            "lima",
            "2021"
        ));
        assert!(!entry_matches("Lima, A. (2020). Title.", "lima", "2021"));
    }

    #[test]
    fn reference_headings_are_known() {
        assert!(is_reference_heading("7. References"));
        assert!(is_reference_heading("Works Cited"));
        assert!(!is_reference_heading("Referenced Works of Art"));
    }
}
