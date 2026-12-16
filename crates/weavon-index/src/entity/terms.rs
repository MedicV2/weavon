use std::ops::Range;

use super::{EntityKind, Found, Scan, ceil_boundary, floor_boundary, key_text};
use crate::error::IndexError;

const MAX_TERM_CHARS: usize = 100;
const MAX_PARENTHETICAL_BYTES: usize = 240;
const MAX_PARTY_SEGMENT_BYTES: usize = 400;
const MAX_PARTY_NAME_BYTES: usize = 120;
const MAX_PARTIES: usize = 8;

const FILLER: [&str; 21] = [
    "a",
    "also",
    "an",
    "and",
    "as",
    "called",
    "collectively",
    "each",
    "hereinafter",
    "herein",
    "individually",
    "jointly",
    "known",
    "or",
    "referred",
    "separately",
    "severally",
    "the",
    "this",
    "to",
    "together",
];
const MEANS: [&str; 6] = [
    "means",
    "shall mean",
    "will mean",
    "shall have the meaning",
    "has the meaning",
    "refers to",
];
const NAME_CONNECTORS: [&str; 12] = [
    "of", "and", "&", "de", "du", "la", "le", "von", "van", "der", "den", "for",
];
const LOWERCASE_FORMS: [&str; 2] = ["plc", "p.l.c."];

struct Quoted {
    open: usize,
    content: Range<usize>,
    end: usize,
}

struct Parenthetical {
    open: usize,
    end: usize,
    terms: Vec<Range<usize>>,
}

pub(super) fn defined_terms_and_parties(
    scan: &Scan<'_>,
    found: &mut Found<'_>,
) -> Result<(), IndexError> {
    let text = scan.text;
    let quoted = quoted_texts(text);
    let parentheticals = parentheticals(text, &quoted);
    let mut defined: Vec<Range<usize>> = parentheticals
        .iter()
        .flat_map(|paren| paren.terms.iter().cloned())
        .collect();
    for quote in &quoted {
        if means_follows(scan, quote.end) || hereinafter_before(scan, quote.open) {
            defined.push(quote.content.clone());
        }
    }
    for span in defined {
        found.push(scan.entity(EntityKind::DefinedTerm, key_text(&text[span.clone()]), span))?;
    }
    for trigger in ["between", "among", "amongst"] {
        for start in scan.words(trigger) {
            parties(scan, start + trigger.len(), &parentheticals, found)?;
        }
    }
    Ok(())
}

fn quoted_texts(text: &str) -> Vec<Quoted> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(found_at) = text[at..].find(['"', '\u{201C}']) {
        let open = at + found_at;
        let curly = text[open..].starts_with('\u{201C}');
        let start = open + if curly { '\u{201C}'.len_utf8() } else { 1 };
        at = start;
        let Some(close) = text[start..]
            .find(['"', '\u{201C}', '\u{201D}', '\n'])
            .map(|offset| start + offset)
        else {
            break;
        };
        let closes = if curly {
            text[close..].starts_with(['\u{201D}', '"'])
        } else {
            text[close..].starts_with('"')
        };
        let content = trim_term(text, start..close);
        let inner = &text[content.clone()];
        let valid = closes
            && !inner.is_empty()
            && inner.chars().count() <= MAX_TERM_CHARS
            && inner.chars().next().is_some_and(char::is_alphanumeric)
            && inner == inner.trim();
        if valid {
            let end = close + text[close..].chars().next().map_or(0, char::len_utf8);
            found.push(Quoted { open, content, end });
            at = end;
        }
    }
    found
}

fn trim_term(text: &str, span: Range<usize>) -> Range<usize> {
    let inner = &text[span.clone()];
    let kept = inner.trim_end_matches([',', '.', ';', ':']);
    span.start..span.start + kept.len()
}

fn parentheticals(text: &str, quoted: &[Quoted]) -> Vec<Parenthetical> {
    let mut found = Vec::new();
    for (open, _) in text.match_indices('(') {
        let window = &text[open + 1..floor_boundary(text, open + 1 + MAX_PARENTHETICAL_BYTES)];
        let Some(close) = window
            .find([')', '('])
            .filter(|&at| window[at..].starts_with(')'))
        else {
            continue;
        };
        let close = open + 1 + close;
        let first = quoted.partition_point(|q| q.open <= open);
        let inside: Vec<&Quoted> = quoted[first..]
            .iter()
            .take_while(|q| q.open < close)
            .collect();
        if inside.is_empty() || inside.iter().any(|q| q.end > close) {
            continue;
        }
        let mut cursor = open + 1;
        let mut only_filler = true;
        for (gap_end, next) in inside
            .iter()
            .map(|q| (q.open, q.end))
            .chain([(close, close)])
        {
            let between = &text[cursor..gap_end];
            only_filler &= between
                .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
                .filter(|word| !word.is_empty())
                .all(|word| FILLER.contains(&word.to_ascii_lowercase().as_str()));
            cursor = next;
        }
        if only_filler {
            found.push(Parenthetical {
                open,
                end: close + 1,
                terms: inside.iter().map(|q| q.content.clone()).collect(),
            });
        }
    }
    found
}

fn means_follows(scan: &Scan<'_>, end: usize) -> bool {
    let at = super::spaces_end(scan.text, end);
    let at = if scan.text[at..].starts_with(',') {
        super::spaces_end(scan.text, at + 1)
    } else {
        at
    };
    MEANS.iter().any(|phrase| {
        scan.lower[at..].starts_with(phrase) && scan.boundary_after(at + phrase.len())
    })
}

fn hereinafter_before(scan: &Scan<'_>, open: usize) -> bool {
    let before = &scan.lower[ceil_boundary(&scan.lower, open.saturating_sub(60))..open];
    let Some(at) = before.rfind("hereinafter") else {
        return false;
    };
    before[at + "hereinafter".len()..]
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty())
        .all(|word| FILLER.contains(&word))
}

fn parties(
    scan: &Scan<'_>,
    after: usize,
    parentheticals: &[Parenthetical],
    found: &mut Found<'_>,
) -> Result<(), IndexError> {
    let first = parentheticals.partition_point(|paren| paren.open < after);
    let mut cursor = after;
    let mut count = 0;
    for paren in &parentheticals[first..] {
        if count == MAX_PARTIES || paren.open - cursor > MAX_PARTY_SEGMENT_BYTES {
            break;
        }
        if paren.terms.len() != 1 {
            continue;
        }
        let Some(name) = party_name(scan.text, cursor..paren.open) else {
            break;
        };
        found.push(scan.entity(EntityKind::Party, key_text(&scan.text[name.clone()]), name))?;
        cursor = paren.end;
        count += 1;
    }
    Ok(())
}

fn party_name(text: &str, segment: Range<usize>) -> Option<Range<usize>> {
    let mut start = segment.start;
    loop {
        let rest = &text[start..segment.end];
        let trimmed =
            rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':'));
        start += rest.len() - trimmed.len();
        let joined = ["and ", "or "].into_iter().find(|word| {
            trimmed
                .get(..word.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(word))
        });
        match joined {
            Some(word) => start += word.len(),
            None => break,
        }
    }
    let rest = &text[start..segment.end];
    let mut end = rest.find(['(', ';', '\n']).unwrap_or(rest.len());
    if let Some(comma) = rest[..end].match_indices(", ").find(|(at, _)| {
        rest[at + 2..]
            .chars()
            .next()
            .is_some_and(char::is_lowercase)
    }) {
        end = comma.0;
    }
    let mut offset = 0;
    for word in rest[..end].split(' ') {
        let first = word.chars().next();
        let name_word = NAME_CONNECTORS.contains(&word) || LOWERCASE_FORMS.contains(&word);
        if first.is_some_and(char::is_lowercase) && !name_word {
            end = offset;
            break;
        }
        offset += word.len() + 1;
    }
    let mut name = rest[..end.min(rest.len())].trim_end();
    loop {
        let trimmed = name.trim_end_matches([',', ';', ':', ' ']);
        let without = NAME_CONNECTORS
            .iter()
            .find_map(|word| {
                trimmed
                    .strip_suffix(word)
                    .filter(|head| head.ends_with(' '))
            })
            .unwrap_or(trimmed);
        if without.len() == name.len() {
            break;
        }
        name = without.trim_end();
    }
    let valid = !name.is_empty()
        && name.len() <= MAX_PARTY_NAME_BYTES
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_uppercase() || c.is_ascii_digit());
    valid.then_some(start..start + name.len())
}
