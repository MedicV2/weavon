use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;

use weavon_layout::{Doc, after_break, hcat, literal};

/// What the first inline of a list follows. Pandoc escapes a list marker at
/// the start of a line, and also after `Mark`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Start {
    /// The opening of `#emph[` or another mark. Pandoc escapes a list marker
    /// and `(`.
    Mark,
    /// Other markup or a new line. Pandoc escapes `(`.
    Markup,
    LineBlockBreak,
}

impl Start {
    /// The start of the inlines of a span or a citation that writes no markup
    /// of its own.
    pub(super) fn through(start: Option<Self>) -> Self {
        match start {
            Some(Self::Mark) => Self::Mark,
            _ => Self::Markup,
        }
    }
}

pub(super) fn markup(text: &str, smart: bool, start: Option<Start>) -> Doc {
    let end_number = text.bytes().take_while(u8::is_ascii_digit).count();
    let starts_list_number = end_number > 0
        && (weavon_core::shared::str_from(text, end_number).starts_with(". ")
            || weavon_core::shared::str_from(text, end_number) == ".");
    let mut out: Option<String> = None;
    let mut previous = None;
    for (index, c) in text.char_indices() {
        let replacement = match c {
            '’' if smart => Some("'"),
            '–' if smart => Some("--"),
            '—' if smart => Some("---"),
            '\u{a0}' => Some("~"),
            _ => None,
        };
        let backslash = replacement.is_none()
            && ("#$*<>@[\\]_`~".contains(c)
                || smart && (c == '"' || c == '\'' || c == '-' && previous == Some('-'))
                || c == '.'
                    && (smart && previous == Some('.') || previous.is_none() && text.len() > 1)
                || smart && c == '?' && previous == Some('-')
                || c == '/' && previous == Some('/'));
        if replacement.is_some() || backslash {
            let out = out.get_or_insert_with(|| {
                let mut out = String::with_capacity(text.len());
                out.push_str(text.at(..index));
                out
            });
            match replacement {
                Some(replacement) => out.push_str(replacement),
                None => {
                    out.push('\\');
                    out.push(c);
                }
            }
        } else if let Some(out) = &mut out {
            out.push(c);
        }
        previous = Some(c);
    }
    let out = out.map_or(Cow::Borrowed(text), Cow::Owned);
    let head = text.chars().next();
    let escape_after_break = starts_list_number || head.is_some_and(|c| "+-/=".contains(c));
    if head == Some(';')
        || start == Some(Start::Mark) && escape_after_break
        || head == Some('(') && matches!(start, Some(Start::Mark | Start::Markup))
    {
        literal(weavon_data::concat2("\\", &out))
    } else if escape_after_break {
        hcat([after_break("\\"), literal(out)])
    } else {
        literal(out)
    }
}
