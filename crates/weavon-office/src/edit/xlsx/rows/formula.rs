//! The references of a formula after a row insert, by the A1 reference form
//! of ECMA-376 Part 1, 18.17.

use std::ops::Range;

use weavon_core::locator::{ColNo, RowNo};

use super::RowEdit;
use crate::edit::types::{EditResult, invalid_value, unsupported};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    NoReference,
    QuotedSheet,
    Word,
    Punct(char),
}

struct Token {
    kind: Kind,
    range: Range<usize>,
}

enum Target {
    OwnSheet,
    Sheet(String),
    Elsewhere,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Cell { row: u32, digits: usize },
    Row { row: u32, digits: usize },
    Col,
}

pub(super) fn shift(
    formula: &str,
    sheet: &str,
    on_edited_sheet: bool,
    edit: RowEdit,
) -> EditResult<Option<String>> {
    let tokens = tokens(formula);
    let text = |token: &Token| formula.get(token.range.clone()).unwrap_or_default();
    let kind = |at: usize| tokens.get(at).map(|token| token.kind);
    let mut moves: Vec<(Range<usize>, String)> = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let (target, first) = match (kind(at), kind(at + 1), kind(at + 2), kind(at + 3)) {
            (
                Some(Kind::NoReference),
                Some(Kind::Word | Kind::QuotedSheet),
                Some(Kind::Punct('!')),
                _,
            ) => (Target::Elsewhere, at + 3),
            (
                Some(Kind::Word),
                Some(Kind::Punct(':')),
                Some(Kind::Word),
                Some(Kind::Punct('!')),
            ) => {
                return Err(span_refused(formula));
            }
            (Some(Kind::Word | Kind::QuotedSheet), Some(Kind::Punct('!')), _, _) => {
                let name = sheet_name(text(&tokens[at]));
                if name.contains(':') {
                    return Err(span_refused(formula));
                }
                let target = if name.contains('[') {
                    Target::Elsewhere
                } else {
                    Target::Sheet(name)
                };
                (target, at + 2)
            }
            _ => (Target::OwnSheet, at),
        };
        let applies = match &target {
            Target::OwnSheet => on_edited_sheet,
            Target::Sheet(name) => name.to_lowercase() == sheet.to_lowercase(),
            Target::Elsewhere => false,
        };
        let Some(ends) = reference(&tokens, first, formula) else {
            at = first.max(at + 1);
            continue;
        };
        if applies {
            for (token, end) in &ends {
                if let Some(moved) = moved_end(text(&tokens[*token]), *end, edit)? {
                    moves.push((tokens[*token].range.clone(), moved));
                }
            }
        }
        at = first + 2 * ends.len() - 1;
    }
    if moves.is_empty() {
        return Ok(None);
    }
    let mut out = String::with_capacity(formula.len() + moves.len());
    let mut kept = 0;
    for (range, moved) in moves {
        out.push_str(formula.get(kept..range.start).unwrap_or_default());
        out.push_str(&moved);
        kept = range.end;
    }
    out.push_str(formula.get(kept..).unwrap_or_default());
    Ok(Some(out))
}

fn span_refused(formula: &str) -> crate::edit::types::EditError {
    unsupported(format!(
        "The formula {formula:?} has a reference to a span of sheets, and a row edit does not rewrite it"
    ))
}

fn reference(tokens: &[Token], at: usize, formula: &str) -> Option<Vec<(usize, End)>> {
    let word = |at: usize| {
        tokens
            .get(at)
            .filter(|token| token.kind == Kind::Word)
            .and_then(|token| end(formula.get(token.range.clone())?))
    };
    let next = |at: usize| tokens.get(at).map(|token| token.kind);
    let first = word(at)?;
    if next(at + 1) == Some(Kind::Punct('(')) {
        return None;
    }
    if next(at + 1) == Some(Kind::Punct(':'))
        && let Some(last) = word(at + 2)
        && std::mem::discriminant(&first) == std::mem::discriminant(&last)
        && next(at + 3) != Some(Kind::Punct('('))
    {
        return Some(vec![(at, first), (at + 2, last)]);
    }
    matches!(first, End::Cell { .. }).then(|| vec![(at, first)])
}

fn end(word: &str) -> Option<End> {
    let body = word.strip_prefix('$').unwrap_or(word);
    let letters = body.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (col, rest) = (body.get(..letters)?, body.get(letters..)?);
    if letters > 0 && column(col).is_none() {
        return None;
    }
    let row = match letters {
        0 => rest,
        _ => rest.strip_prefix('$').unwrap_or(rest),
    };
    if row.is_empty() {
        return (letters > 0 && rest.is_empty()).then_some(End::Col);
    }
    let digits = word.len() - row.len();
    let row: u32 = row
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| row.parse().ok())
        .flatten()
        .filter(|row| (1..=RowNo::MAX).contains(row))?;
    Some(if letters > 0 {
        End::Cell { row, digits }
    } else {
        End::Row { row, digits }
    })
}

fn column(letters: &str) -> Option<u16> {
    let number = letters.bytes().try_fold(0_u32, |sum, byte| {
        Some(sum * 26 + u32::from(byte.to_ascii_uppercase().checked_sub(b'A')?) + 1)
    })?;
    u16::try_from(number)
        .ok()
        .filter(|&number| number <= ColNo::MAX)
}

fn moved_end(word: &str, end: End, edit: RowEdit) -> EditResult<Option<String>> {
    let (End::Cell { row, digits } | End::Row { row, digits }) = end else {
        return Ok(None);
    };
    let moved = edit
        .map(row)
        .filter(|&moved| moved <= RowNo::MAX)
        .ok_or_else(|| {
            invalid_value(format!(
                "The reference {word} would move past the last row, {}",
                RowNo::MAX
            ))
        })?;
    if moved == row {
        return Ok(None);
    }
    Ok(Some(format!(
        "{}{moved}",
        word.get(..digits).unwrap_or_default()
    )))
}

fn sheet_name(written: &str) -> String {
    match written
        .strip_prefix('\'')
        .and_then(|name| name.strip_suffix('\''))
    {
        Some(quoted) => quoted.replace("''", "'"),
        None => written.to_owned(),
    }
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '.' | '$' | '\\' | '?')
}

fn tokens(formula: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut chars = formula.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let kind = match ch {
            '"' | '\'' => {
                while let Some((_, inner)) = chars.next() {
                    if inner == ch && chars.next_if(|&(_, after)| after == ch).is_none() {
                        break;
                    }
                }
                if ch == '"' {
                    Kind::NoReference
                } else {
                    Kind::QuotedSheet
                }
            }
            '[' => {
                let mut depth = 1_usize;
                while depth > 0
                    && let Some((_, inner)) = chars.next()
                {
                    match inner {
                        '[' => depth += 1,
                        ']' => depth -= 1,
                        _ => {}
                    }
                }
                Kind::NoReference
            }
            '#' => {
                while chars
                    .next_if(|&(_, inner)| inner.is_alphanumeric() || matches!(inner, '/' | '_'))
                    .is_some()
                {}
                let _ = chars.next_if(|&(_, inner)| matches!(inner, '!' | '?'));
                Kind::NoReference
            }
            _ if is_word(ch) => {
                while chars.next_if(|&(_, inner)| is_word(inner)).is_some() {}
                Kind::Word
            }
            _ => Kind::Punct(ch),
        };
        let end = chars.peek().map_or(formula.len(), |&(at, _)| at);
        found.push(Token {
            kind,
            range: start..end,
        });
    }
    found
}
