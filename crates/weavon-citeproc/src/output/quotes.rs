use super::*;
use weavon_ast::slicing::EditExt as _;

/// `localizeQuotes` (`convertQuotes`): each `csl-quoted` span gets the
/// quotation marks of the locale, outer and inner in turn.
pub(super) fn localize_quotes(locale: &Locale, inlines: &mut [Inline]) {
    let quotes = locale_quotes(locale);
    convert_quotes(inlines, true, &quotes.outer, &quotes.inner);
}

/// `lookupQuotes`: the first term of each quote name, else the default mark.
pub(super) fn locale_quotes(locale: &Locale) -> Quotes {
    let term = |name: &str, default: String| {
        locale
            .term_list(name)
            .and_then(|terms| terms.first())
            .map_or(default, |(_, text)| text.clone())
    };
    let Quotes { outer, inner } = Quotes::default();
    Quotes {
        outer: (term("open-quote", outer.0), term("close-quote", outer.1)),
        inner: (
            term("open-inner-quote", inner.0),
            term("close-inner-quote", inner.1),
        ),
    }
}

fn convert_quotes(
    inlines: &mut [Inline],
    outer_level: bool,
    outer: &(String, String),
    inner: &(String, String),
) {
    for inline in inlines {
        match inline {
            Inline::Span(b) if is_csl_quoted(&b.0) => {
                let (_, parts) = &mut **b;
                let (open, close) = if outer_level { outer } else { inner };
                convert_quotes(parts, !outer_level, outer, inner);
                parts.insert_at(0, Inline::Str(weavon_core::shared::text_from(open)));
                parts.push(Inline::Str(weavon_core::shared::text_from(close)));
            }
            Inline::Span(..)
            | Inline::Quoted(..)
            | Inline::SmallCaps(_)
            | Inline::Superscript(_)
            | Inline::Subscript(_)
            | Inline::Emph(_)
            | Inline::Underline(_)
            | Inline::Strong(_)
            | Inline::Strikeout(_)
            | Inline::Cite(..)
            | Inline::Link(..)
            | Inline::Image(..) => {
                if let Some(parts) = children_mut(inline) {
                    convert_quotes(parts, outer_level, outer, inner);
                }
            }
            _ => {}
        }
    }
}

fn is_csl_quoted(attr: &Attr) -> bool {
    attr.id.is_empty() && attr.classes == ["csl-quoted"] && attr.attributes.is_empty()
}

/// `punctuationInsideQuotes` (`go . walk go`): a period or a comma after a
/// quoted part moves inside it; when the part ends with punctuation, the
/// character goes. `walk` reaches the top list too, so the top list gets
/// the rule two times (oracle: `“q”..` gives `“q.”`). The caller checks the
/// depth.
pub(super) fn move_punctuation_inside_quotes(mut inlines: Vec<Inline>) -> Vec<Inline> {
    walk_lists(&mut inlines);
    move_after_quotes(move_after_quotes(inlines))
}

/// `walk go`: the rule on each nested list of inlines, the innermost first.
fn walk_lists(inlines: &mut [Inline]) {
    for inline in inlines.iter_mut() {
        if let Some(parts) = children_mut(inline) {
            walk_lists(parts);
            *parts = move_after_quotes(std::mem::take(parts));
        }
    }
}

/// The parts of the quote that a period or a comma after `inline` moves into:
/// `inline` itself when it is quoted, else the first quote at the end of an
/// italic, bold or span part.
fn trailing_quote_mut(inline: &mut Inline) -> Option<&mut Vec<Inline>> {
    match inline {
        Inline::Quoted(_, parts) => Some(parts),
        Inline::Span(b) => {
            let (attr, parts) = &mut **b;
            if is_csl_quoted(attr) {
                Some(parts)
            } else {
                parts.last_mut().and_then(trailing_quote_mut)
            }
        }
        Inline::Emph(parts) | Inline::Strong(parts) => {
            parts.last_mut().and_then(trailing_quote_mut)
        }
        _ => None,
    }
}

fn move_after_quotes(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    let mut rest = inlines.into_iter().peekable();
    while let Some(mut inline) = rest.next() {
        let movable = matches!(rest.peek(), Some(Inline::Str(t)) if t.starts_with(['.', ',']));
        if !movable || trailing_quote_mut(&mut inline).is_none() {
            out.push(inline);
            continue;
        }
        let Some(Inline::Str(text)) = rest.next() else {
            out.push(inline);
            continue;
        };
        let first_len = text.chars().next().map_or(0, char::len_utf8);
        let (first, after) = text.split_at(first_len);
        if let Some(parts) = trailing_quote_mut(&mut inline)
            && !ends_with_punctuation(parts)
        {
            parts.push(Inline::Str(weavon_core::shared::text_from(first)));
        }
        let after = weavon_core::shared::text_from(after);
        out.push(inline);
        if !after.is_empty() {
            out.push(Inline::Str(after));
        }
    }
    out
}

/// `endWithPunct`.
fn ends_with_punctuation(inlines: &[Inline]) -> bool {
    if inlines.is_empty() {
        return false;
    }
    match stringify(inlines).chars().next_back() {
        None => true,
        Some(c) => ".,;:!?".contains(c),
    }
}

pub(super) enum Piece<'a> {
    Inline(&'a Inline),
    Text(&'a str),
}
