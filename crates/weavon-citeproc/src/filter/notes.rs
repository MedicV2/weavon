use super::{
    citations::{Collected, NoteLocation},
    *,
};
use weavon_ast::slicing::EditExt as _;

/// The `csl-quoted` class goes; the quotes are in the text already.
pub(super) fn clean_quotes(mut inlines: Vec<Inline>) -> Vec<Inline> {
    walk::walk_inlines_mut(&mut inlines, |inline| {
        if let Inline::Span(b) = inline {
            let (attr, _) = &mut **b;
            attr.classes.retain(|c| c != "csl-quoted");
        }
    });
    inlines
}

/// The output of a citation in a note style. Outside a note, the note part
/// becomes a footnote that starts with a capital letter. In a note, a
/// normal citation goes in parentheses and an author-in-text citation gets
/// a comma after the author; the final period goes. A normal citation that
/// opens a note is the text of that note: the note part stays as it is, in
/// a span with no class (oracle).
pub(super) fn note_citation(
    inlines: Vec<Inline>,
    cite: &Collected,
    lang: Option<&Lang>,
    depth: usize,
) -> Result<Vec<Inline>> {
    let mut out = Vec::with_capacity(inlines.len() + 2);
    if cite.note_location != NoteLocation::Outside {
        if cite.author_in_text {
            for inline in inlines {
                match inline {
                    Inline::Span(b) if b.0.classes == ["csl-note"] => {
                        let (_, content) = *b;
                        if content.is_empty() {
                            out.push(Inline::span(Attr::default(), content));
                        } else {
                            if !out.is_empty() {
                                out.push(Inline::Str(weavon_core::shared::text_from(",")));
                                out.push(Inline::Space);
                            }
                            out.extend(content);
                        }
                    }
                    other => out.push(other),
                }
            }
            return Ok(remove_final_period(out));
        }
        if cite.note_location == NoteLocation::Start {
            return Ok(inlines
                .into_iter()
                .map(|inline| match inline {
                    Inline::Span(b) if b.0.classes == ["csl-note"] => {
                        let (_, content) = *b;
                        Inline::span(Attr::default(), content)
                    }
                    other => other,
                })
                .collect());
        }
        let mut content = Vec::new();
        for inline in inlines {
            match inline {
                Inline::Span(b) if b.0.classes == ["csl-note"] => {
                    let (_, inner) = *b;
                    content.extend(inner);
                }
                other => content.push(other),
            }
        }
        out.push(Inline::Str(weavon_core::shared::text_from("(")));
        out.extend(remove_final_period(content));
        out.push(Inline::Str(weavon_core::shared::text_from(")")));
        return Ok(out);
    }
    for inline in inlines {
        match inline {
            Inline::Span(b) if b.0.classes == ["csl-note"] => {
                let (_, content) = *b;
                let content = crate::case_transform::add_text_case(
                    lang,
                    TextCase::CapitalizeFirst,
                    content,
                    depth,
                )
                .map_err(|_| {
                    Error::App(weavon_core::shared::text_from(
                        "the citations are nested too deeply",
                    ))
                })?;
                out.push(Inline::Note(vec![Block::Para(content)]));
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

/// `removeFinalPeriod`: the period at the end of the last text, also inside
/// formatting and before a closing quote.
fn remove_final_period(mut inlines: Vec<Inline>) -> Vec<Inline> {
    let is_quote = |c: char| matches!(c, '\u{201d}' | '\u{2019}' | '"' | '\'' | '\u{bb}');
    if let Some(Inline::Str(text)) = inlines.last()
        && !text.is_empty()
        && text.chars().all(is_quote)
    {
        let quote = inlines.pop();
        let mut out = remove_final_period(inlines);
        out.extend(quote);
        return out;
    }
    let Some(last) = inlines.last_mut() else {
        return inlines;
    };
    match last {
        Inline::Str(text) => {
            if text.ends_with('.') {
                text.pop();
            } else if let Some(quote) = text.chars().last()
                && matches!(quote, '\u{201d}' | '\u{2019}' | '"' | '\'' | '\u{bb}')
            {
                let without = text
                    .get(..text.len().saturating_sub(quote.len_utf8()))
                    .unwrap_or("");
                if let Some(stripped) = without.strip_suffix('.') {
                    *text = weavon_core::shared::text_owned(weavon_data::concat2(
                        stripped,
                        (quote).encode_utf8(&mut [0; 4]),
                    ));
                }
            }
            // An empty text stays (oracle: `Str ""` before the closing
            // parenthesis of a citation in a note).
        }
        Inline::Emph(inner)
        | Inline::Strong(inner)
        | Inline::Underline(inner)
        | Inline::SmallCaps(inner)
        | Inline::Superscript(inner)
        | Inline::Subscript(inner)
        | Inline::Strikeout(inner)
        | Inline::Quoted(_, inner) => {
            let content = std::mem::take(inner);
            *inner = remove_final_period(content);
        }
        Inline::Span(b) => {
            let (_, inner) = &mut **b;
            let content = std::mem::take(inner);
            *inner = remove_final_period(content);
        }
        Inline::Link(b) => {
            let (_, inner, _) = &mut **b;
            let content = std::mem::take(inner);
            *inner = remove_final_period(content);
        }
        _ => {}
    }
    inlines
}

/// Moves the punctuation after a footnote citation before the note, and
/// removes the space before such a citation.
pub(super) struct MoveNotes {
    pub(super) after_punctuation: bool,
    /// The locale puts a period or a comma inside quotes.
    pub(super) punctuation_in_quote: bool,
}

/// A citation that is a footnote or a superscript loses the space before it.
fn starts_with_note(content: &[Inline]) -> bool {
    matches!(
        content.first(),
        Some(Inline::Note(_) | Inline::Superscript(_))
    )
}

fn ends_with_note(content: &[Inline]) -> bool {
    matches!(
        content.last(),
        Some(Inline::Note(_) | Inline::Superscript(_))
    )
}

/// A citation whose text ends with a period takes the place of a period
/// that follows it (oracle).
fn drop_doubled_periods(inlines: &mut Vec<Inline>) {
    let doubled = |before: &Inline, inline: &Inline| {
        matches!(inline, Inline::Str(text) if text == ".")
            && matches!(before, Inline::Cite(b) if stringify(&b.1).ends_with('.'))
    };
    if !inlines.windows(2).any(|pair| doubled(&pair[0], &pair[1])) {
        return;
    }
    let old = std::mem::take(inlines);
    for inline in old {
        if inlines
            .last()
            .is_some_and(|before| doubled(before, &inline))
        {
            continue;
        }
        inlines.push(inline);
    }
}

/// Removes empty text nodes from inlines rebuilt after a punctuation move.
struct RemoveEmptyText;

impl walk::VisitorMut for RemoveEmptyText {
    fn inlines(&mut self, inlines: &mut Vec<Inline>) {
        inlines.retain(|inline| !matches!(inline, Inline::Str(text) if text.is_empty()));
    }
}

fn leading_punctuation(text: &str) -> &str {
    let end = text
        .find(|c| !matches!(c, '.' | ',' | ';' | ':' | '!' | '?'))
        .unwrap_or(text.len());
    text.get(..end).unwrap_or(text)
}

impl walk::VisitorMut for MoveNotes {
    fn inlines(&mut self, inlines: &mut Vec<Inline>) {
        drop_doubled_periods(inlines);
        if !inlines
            .iter()
            .any(|i| matches!(i, Inline::Cite(b) if starts_with_note(&b.1) || ends_with_note(&b.1)))
        {
            return;
        }
        let old = std::mem::take(inlines);
        let mut out: Vec<Inline> = Vec::with_capacity(old.len());
        let mut iter = old.into_iter();
        let mut next_inline = iter.next();
        let mut after_note = false;
        let mut rebuilt_at = None;
        while let Some(inline) = next_inline.take() {
            next_inline = iter.next();
            let follows_moved_note = std::mem::take(&mut after_note);
            match inline {
                Inline::Space | Inline::SoftBreak if matches!(&next_inline, Some(Inline::Cite(b)) if starts_with_note(&b.1)) =>
                    {}
                Inline::Cite(b) if self.after_punctuation && ends_with_note(&b.1) => {
                    let (citations, mut content) = *b;
                    let punctuation = match &next_inline {
                        Some(Inline::Str(text)) => leading_punctuation(text),
                        _ => "",
                    };
                    if punctuation.is_empty() {
                        out.push(Inline::cite(citations, content));
                        continue;
                    }
                    let punctuation_end = punctuation.len();
                    if let Some(Inline::Str(text)) = next_inline.take() {
                        next_inline = iter.next();
                        let (punctuation, rest) = text
                            .split_at_checked(punctuation_end)
                            .unwrap_or(("", &text));
                        if content.len() == 1 && !follows_moved_note {
                            let mut punctuation = weavon_core::shared::text_from(punctuation);
                            // Two notes with no text or space between them can share
                            // the punctuation before the first note.
                            if rest.is_empty()
                                && matches!(&next_inline, Some(Inline::Cite(b)) if starts_with_note(&b.1))
                                && let Some(Inline::Str(next)) = iter.as_slice().first()
                            {
                                punctuation.push_str(leading_punctuation(next));
                            }
                            match out.last_mut() {
                                Some(Inline::Quoted(_, quoted))
                                    if self.punctuation_in_quote
                                        && matches!(punctuation.as_str(), "." | ",") =>
                                {
                                    quoted.push(Inline::Str(punctuation));
                                }
                                _ => out.push(Inline::Str(punctuation)),
                            }
                        } else if let Some(note) = content.last_mut() {
                            let note = std::mem::replace(
                                note,
                                Inline::Str(weavon_core::shared::text_from(punctuation)),
                            );
                            content.push(note);
                        }
                        out.push(Inline::cite(citations, content));
                        rebuilt_at.get_or_insert(out.len());
                        if rest.is_empty() {
                            after_note = true;
                            if matches!(next_inline, Some(Inline::Space | Inline::SoftBreak)) {
                                next_inline = iter.next();
                                out.push(Inline::Space);
                            }
                        } else {
                            out.push(Inline::Str(weavon_core::shared::text_from(rest)));
                        }
                    }
                }
                other => out.push(other),
            }
        }
        if let Some(start) = rebuilt_at {
            let mut tail = out.split_from(start);
            walk::walk_mut(&mut tail, &mut RemoveEmptyText);
            out.extend(tail);
        }
        *inlines = out;
    }
}
