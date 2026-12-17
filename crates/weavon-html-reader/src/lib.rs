//! The `html` reader: HTML text to the document tree, with the results of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
//!
//! The reader has two layers. The module `tokens` splits the input into
//! tags, text and comments. It is a port of `tagsoup`, the lenient tokenizer
//! that Pandoc uses. The module `parse` builds the tree from the tokens with
//! rules that were found with Pandoc as a black box.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod gdocs;
mod iframe;
mod parse;
mod readability;
#[cfg(test)]
mod span_tests;
mod table;
mod text;

use std::sync::Arc;
use weavon_ast::SortCold as _;

use weavon_ast::{Block, Inline, Meta, Pandoc, Text};
use weavon_core::shared::{
    FastIdentifierSet, IdentifierSet, ascii_auto_identifier_into, auto_identifier,
};
use weavon_core::{
    Context, Error, Extension, FormatId, LogMessage, Reader, ReaderOptions, Result, SourcePos,
    Sources,
};

pub use crate::gdocs::{is_google_docs_html, normalize_google_docs_html, unwrap_google_redirect};
use crate::parse::{Parser, Stop};
pub use crate::readability::{
    MainContentOptions, extract_main_html, read_html_main_content, read_html_main_content_with,
};

/// Returns the reader when the format name is `html`.
pub fn reader(format: &str) -> Option<Reader> {
    (format == FormatId::Html).then(|| Reader::Text(Arc::new(read)))
}

/// The source name in each position of a message. Pandoc reads the tokens,
/// not the files, so the name is the same for each input.
const SOURCE_NAME: &str = "input";

fn read(sources: &Sources, options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    // Pandoc gives its HTML reader one more newline after the joined input.
    // An element or a comment that the input does not close shows it.
    let input = match sources.as_cow() {
        std::borrow::Cow::Borrowed("") => String::new(),
        std::borrow::Cow::Borrowed(text) => [text, "\n"].concat(),
        std::borrow::Cow::Owned(mut text) => {
            text.push('\n');
            text
        }
    };
    read_html(&input, SOURCE_NAME, options, context)
}

/// Reads HTML text. `source` is the source name for the positions in messages.
fn read_html(
    input: &str,
    source: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let limits = context.conversion_limits();
    let track = context.track_source_spans();
    let native = context.compat_mode().is_native();
    let normalized = (native && gdocs::is_google_docs_html(input))
        .then(|| gdocs::normalize_google_docs_html(input));
    let blanked = (native && normalized.is_none())
        .then(|| blank_doctype_subset(input))
        .flatten();
    let effective = normalized
        .as_deref()
        .or(blanked.as_deref())
        .unwrap_or(input);
    let mut iframes = iframe::Iframes::new(context);
    let (doc, logs, spans) = read_document(
        effective,
        source,
        options,
        limits,
        &mut iframes,
        track && normalized.is_none(),
        native,
    )?;
    for message in logs {
        context.report(message);
    }
    context.store_spans(spans, &doc.blocks);
    Ok(doc)
}

/// Returns `input` with the internal DTD subset of its first DOCTYPE
/// replaced by spaces, or `None` when it has none. HTML has no internal
/// subset, so the tokenizer would end the DOCTYPE at the first `>` in it and
/// read the rest as text. The newlines stay, so the positions do not move.
fn blank_doctype_subset(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let start = bytes
        .windows(9)
        .position(|window| window.eq_ignore_ascii_case(b"<!DOCTYPE"))?;
    let subset = weavon_core::shared::xml_scan::doctype_subset(&bytes[start..])?;
    let mut blanked = bytes.to_vec();
    for byte in &mut blanked[start + subset.start..start + subset.end] {
        if !matches!(*byte, b'\n' | b'\r') {
            *byte = b' ';
        }
    }
    String::from_utf8(blanked).ok()
}

fn read_document(
    input: &str,
    source: &str,
    options: &ReaderOptions,
    limits: weavon_core::ConversionLimits,
    iframes: &mut iframe::Iframes<'_>,
    track: bool,
    native: bool,
) -> Result<(Pandoc, Vec<LogMessage>, Option<weavon_core::SpanRecorder>)> {
    let (mut tokens, all_canonical) = weavon_tagsoup::tokenize_compact(input);
    if !all_canonical {
        canonicalize_compact(input, &mut tokens);
    }
    let extensions = options.extensions;
    let mut read_iframe = |src: &str, depth| {
        iframes.read(
            src,
            options,
            depth,
            SOURCE_NAME,
            |input, source, opts, lim, ifr| {
                read_document(input, source, opts, lim, ifr, false, false)
                    .map(|(doc, msgs, _)| (doc, msgs))
            },
        )
    };
    let mut parser = Parser::new(
        input,
        &tokens,
        extensions,
        weavon_ast::Text::new(source),
        &limits,
    );
    parser.read_iframe = Some(&mut read_iframe);
    parser.spans = track.then(weavon_core::SpanRecorder::new);
    parser.native = native;
    let mut blocks = parser.document().map_err(|stop| {
        Error::Parse(match stop {
            Stop::TooDeep => Text::new("the document is nested too deeply"),
            Stop::TooLarge => {
                use std::fmt::Write as _;
                let mut msg = Text::default();
                let _ = write!(
                    msg,
                    "the tables need more than {} cells that the input does not write",
                    limits.limits.max_table_cells
                );
                msg
            }
            Stop::Fail | Stop::Budget => Text::new("the document needs too much backtracking"),
            Stop::Fatal(index) => {
                if index < tokens.tokens.len() {
                    Text::new(weavon_tagsoup::show_compact_token(input, &tokens, index))
                } else {
                    Text::default()
                }
            }
        })
    })?;
    let line_index = std::cell::OnceCell::new();
    let position = |index: usize| {
        let (line, column) =
            tokens
                .tokens
                .get(index)
                .or(tokens.tokens.last())
                .map_or((1, 1), |token| {
                    let idx = line_index.get_or_init(|| weavon_tagsoup::LineIndex::new(input));
                    idx.position(input, token.start_byte())
                });
        SourcePos::new(source, line, column)
    };
    let mut logs = std::mem::take(&mut parser.logs);
    let mut notes = std::mem::take(&mut parser.notes);
    identify_headings(
        &mut blocks,
        &mut notes,
        options,
        &parser.heading_ends,
        parser.has_nested_headings,
        parser.has_id_div,
        &position,
        &mut logs,
    );
    let mut missing_notes = Vec::new();
    // Without a note reference, the walks of `resolve_notes` change nothing.
    if parser.note_refs > 0 {
        resolve_notes_fast(
            &mut blocks,
            notes,
            &parser.note_ref_counts,
            &parser.note_ref_blocks,
            parser.note_refs,
            &position,
            &mut missing_notes,
        );
    }
    logs.sort_cold_by_key(|(index, _)| *index);
    let messages = logs
        .into_iter()
        .chain(missing_notes)
        .map(|(_, message)| message);
    let mut blocks = if parser.has_main_div {
        main_content(blocks)
    } else {
        blocks
    };
    parser.resolve_iframes(&mut blocks);
    let mut document_meta = Meta::default();
    for (key, value) in parser.meta {
        document_meta.insert(key, value);
    }
    Ok((
        Pandoc {
            meta: document_meta,
            blocks,
        },
        messages.collect(),
        parser.spans.take(),
    ))
}

use weavon_html_reader_cold::post::{canonicalize_compact, heading_owners, main_content};

/// Fast hot-crate note resolver compiled at `opt-level = "s"`. Skips walking
/// notes that contain no nested note references, moves single-use notes instead
/// of deep-cloning them, and stops walking once all references have been
/// resolved. Uses randomized `HashMap` because note IDs come from untrusted HTML.
fn resolve_notes_fast(
    blocks: &mut [Block],
    notes: Vec<(Text, Vec<Block>, std::ops::Range<usize>, bool)>,
    ref_counts: &std::collections::HashMap<Text, u32>,
    note_ref_blocks: &[usize],
    total_refs: usize,
    position: &dyn Fn(usize) -> SourcePos,
    missing: &mut Vec<(usize, LogMessage)>,
) {
    let mut table: std::collections::HashMap<Text, (Vec<Block>, bool)> =
        std::collections::HashMap::with_capacity(notes.len());
    for (id, mut content, _, has_refs) in notes {
        if has_refs {
            // A note is not read a second time, so a reference inside a note is empty.
            weavon_ast::walk::walk_inlines_mut(&mut content, |inline| {
                if matches!(inline, Inline::RawInline(b) if b.0.0 == parse::NOTE_REF_FORMAT) {
                    *inline = Inline::Note(Vec::new());
                }
            });
        }
        let single_use = ref_counts.get(id.as_str()).copied().unwrap_or(0) <= 1;
        // The last note with an identifier wins.
        table.insert(id, (content, single_use));
    }
    let mut remaining = total_refs;
    for &idx in note_ref_blocks {
        if remaining == 0 {
            break;
        }
        if let Some(block) = blocks.get_mut(idx) {
            replace_note_refs_in_blocks(
                std::slice::from_mut(block),
                &mut table,
                &mut remaining,
                position,
                missing,
            );
        }
    }
}

fn replace_note_refs_in_blocks(
    blocks: &mut [Block],
    table: &mut std::collections::HashMap<Text, (Vec<Block>, bool)>,
    remaining: &mut usize,
    position: &dyn Fn(usize) -> SourcePos,
    missing: &mut Vec<(usize, LogMessage)>,
) {
    for block in blocks {
        if *remaining == 0 {
            return;
        }
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                replace_note_refs_in_inlines(inlines, table, remaining, position, missing);
            }
            Block::LineBlock(lines) => {
                for line in lines {
                    replace_note_refs_in_inlines(line, table, remaining, position, missing);
                }
            }
            Block::Header(b) => {
                replace_note_refs_in_inlines(&mut b.2, table, remaining, position, missing);
            }
            Block::BlockQuote(inner) => {
                replace_note_refs_in_blocks(inner, table, remaining, position, missing);
            }
            Block::Div(b) => {
                replace_note_refs_in_blocks(&mut b.1, table, remaining, position, missing);
            }
            Block::BulletList(items) => {
                for item in items {
                    replace_note_refs_in_blocks(item, table, remaining, position, missing);
                }
            }
            Block::OrderedList(b) => {
                for item in &mut b.1 {
                    replace_note_refs_in_blocks(item, table, remaining, position, missing);
                }
            }
            Block::DefinitionList(items) => {
                for (term, defs) in items {
                    replace_note_refs_in_inlines(term, table, remaining, position, missing);
                    for def in defs {
                        replace_note_refs_in_blocks(def, table, remaining, position, missing);
                    }
                }
            }
            Block::Table(t) => {
                if let Some(short) = &mut t.caption.short {
                    replace_note_refs_in_inlines(short, table, remaining, position, missing);
                }
                replace_note_refs_in_blocks(
                    &mut t.caption.long,
                    table,
                    remaining,
                    position,
                    missing,
                );
                for row in &mut t.head.rows {
                    for cell in &mut row.cells {
                        replace_note_refs_in_blocks(
                            &mut cell.content,
                            table,
                            remaining,
                            position,
                            missing,
                        );
                    }
                }
                for body in &mut t.bodies {
                    for row in body.head.iter_mut().chain(body.body.iter_mut()) {
                        for cell in &mut row.cells {
                            replace_note_refs_in_blocks(
                                &mut cell.content,
                                table,
                                remaining,
                                position,
                                missing,
                            );
                        }
                    }
                }
                for row in &mut t.foot.rows {
                    for cell in &mut row.cells {
                        replace_note_refs_in_blocks(
                            &mut cell.content,
                            table,
                            remaining,
                            position,
                            missing,
                        );
                    }
                }
            }
            Block::Figure(b) => {
                if let Some(short) = &mut b.1.short {
                    replace_note_refs_in_inlines(short, table, remaining, position, missing);
                }
                replace_note_refs_in_blocks(&mut b.1.long, table, remaining, position, missing);
                replace_note_refs_in_blocks(&mut b.2, table, remaining, position, missing);
            }
            Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
        }
    }
}

fn replace_note_refs_in_inlines(
    inlines: &mut [Inline],
    table: &mut std::collections::HashMap<Text, (Vec<Block>, bool)>,
    remaining: &mut usize,
    position: &dyn Fn(usize) -> SourcePos,
    missing: &mut Vec<(usize, LogMessage)>,
) {
    for inline in inlines {
        if *remaining == 0 {
            return;
        }
        match inline {
            Inline::Str(_)
            | Inline::Space
            | Inline::SoftBreak
            | Inline::LineBreak
            | Inline::Code(_)
            | Inline::Math(..) => {}
            Inline::RawInline(b) if b.0.0 == parse::NOTE_REF_FORMAT => {
                *remaining -= 1;
                let reference = &b.1;
                let (id, index) = reference
                    .rsplit_once('\u{0}')
                    .unwrap_or((reference.as_str(), ""));
                let content = match table.get_mut(id) {
                    Some((blocks, single_use)) if *single_use => std::mem::take(blocks),
                    Some((blocks, _)) => blocks.clone(),
                    None => {
                        let index = index.parse::<usize>().unwrap_or(0);
                        missing.push((
                            index,
                            LogMessage::ReferenceNotFound(
                                weavon_ast::Text::new(id),
                                position(index),
                            ),
                        ));
                        Vec::new()
                    }
                };
                *inline = Inline::Note(content);
            }
            Inline::RawInline(_) => {}
            Inline::Emph(inner)
            | Inline::Underline(inner)
            | Inline::Strong(inner)
            | Inline::Strikeout(inner)
            | Inline::Superscript(inner)
            | Inline::Subscript(inner)
            | Inline::SmallCaps(inner)
            | Inline::Quoted(_, inner) => {
                replace_note_refs_in_inlines(inner, table, remaining, position, missing);
            }
            Inline::Span(b) => {
                replace_note_refs_in_inlines(&mut b.1, table, remaining, position, missing);
            }
            Inline::Link(b) | Inline::Image(b) => {
                replace_note_refs_in_inlines(&mut b.1, table, remaining, position, missing);
            }
            Inline::Cite(b) => {
                for c in &mut b.0 {
                    replace_note_refs_in_inlines(
                        &mut c.prefix,
                        table,
                        remaining,
                        position,
                        missing,
                    );
                    replace_note_refs_in_inlines(
                        &mut c.suffix,
                        table,
                        remaining,
                        position,
                        missing,
                    );
                }
                replace_note_refs_in_inlines(&mut b.1, table, remaining, position, missing);
            }
            Inline::Note(inner) => {
                replace_note_refs_in_blocks(inner, table, remaining, position, missing);
            }
        }
    }
}

/// Calls `f` for each block of `blocks`, children first, in the order of
/// `walk_blocks_mut`. It does not read the inlines: before `resolve_notes`
/// puts the notes in, no inline of the tree holds blocks.
fn walk_blocks_only(blocks: &mut [Block], f: &mut impl FnMut(&mut Block)) {
    for block in blocks {
        match block {
            Block::BlockQuote(inner) => walk_blocks_only(inner, f),
            Block::Div(b) => {
                let (_, inner) = &mut **b;
                walk_blocks_only(inner, f)
            }
            Block::BulletList(items) => {
                for item in items {
                    walk_blocks_only(item, f);
                }
            }
            Block::OrderedList(b) => {
                let (_, items) = &mut **b;
                for item in items {
                    walk_blocks_only(item, f);
                }
            }
            Block::DefinitionList(items) => {
                for definition in items.iter_mut().flat_map(|(_, definitions)| definitions) {
                    walk_blocks_only(definition, f);
                }
            }
            Block::Table(table) => {
                walk_blocks_only(&mut table.caption.long, f);
                let bodies = table.bodies.iter_mut();
                let rows = table
                    .head
                    .rows
                    .iter_mut()
                    .chain(bodies.flat_map(|body| body.head.iter_mut().chain(body.body.iter_mut())))
                    .chain(table.foot.rows.iter_mut());
                for cell in rows.flat_map(|row| row.cells.iter_mut()) {
                    walk_blocks_only(&mut cell.content, f);
                }
            }
            Block::Figure(b) => {
                let (_, caption, inner) = &mut **b;
                walk_blocks_only(&mut caption.long, f);
                walk_blocks_only(inner, f);
            }
            Block::Plain(_)
            | Block::Para(_)
            | Block::LineBlock(_)
            | Block::CodeBlock(..)
            | Block::RawBlock(..)
            | Block::Header(..)
            | Block::HorizontalRule => {}
        }
        f(block);
    }
}

#[cfg(test)]
use weavon_html_reader_cold::post::OWNER_STEPS;

/// Gives each heading without an identifier an automatic identifier, and
/// reports an explicit identifier that is in use. Both go in source order, so
/// a heading of a note comes where the note is, not where it is referenced.
#[allow(
    clippy::too_many_arguments,
    reason = "the blocks, the notes, the options and the heading flags are separate inputs of one pass"
)]
fn identify_headings(
    blocks: &mut Vec<Block>,
    notes: &mut [(Text, Vec<Block>, std::ops::Range<usize>, bool)],
    options: &ReaderOptions,
    ends: &[usize],
    has_nested_headings: bool,
    has_id_div: bool,
    position: &dyn Fn(usize) -> SourcePos,
    logs: &mut Vec<(usize, LogMessage)>,
) {
    if ends.is_empty() {
        return;
    }
    let automatic = options.extensions.contains(Extension::AutoIdentifiers);
    // Fast single-pass path when no note holds any heading: document headings
    // are already in source order and children are visited before enclosing divs.
    if notes.iter().all(|(_, _, headings, _)| headings.is_empty()) {
        let mut ids = FastIdentifierSet::default();
        ids.reserve(ends.len());
        let mut heading_idx = 0usize;
        let mut scratch = String::with_capacity(64);
        let mut handle_header = |attr: &mut weavon_ast::Attr, inlines: &[Inline]| {
            let Some(&end) = ends.get(heading_idx) else {
                return;
            };
            heading_idx += 1;
            if !attr.id.is_empty() {
                if !ids.register(&attr.id) {
                    logs.push((
                        end,
                        LogMessage::DuplicateIdentifier(attr.id.clone(), position(end)),
                    ));
                }
            } else if automatic {
                if ascii_auto_identifier_into(inlines, options.extensions, &mut scratch) {
                    attr.id = ids.unique(&scratch);
                } else {
                    let base = auto_identifier(inlines, options.extensions);
                    attr.id = ids.unique(&base);
                }
            }
        };
        if !has_nested_headings && !has_id_div {
            for block in blocks.iter_mut() {
                if let Block::Header(b) = block {
                    let (_, attr, inlines) = &mut **b;
                    handle_header(attr, inlines);
                }
            }
            return;
        }
        walk_blocks_only(blocks, &mut |block: &mut Block| match block {
            Block::Header(b) => {
                let (_, attr, inlines) = &mut **b;
                handle_header(attr, inlines);
            }
            Block::Div(b) if !b.0.id.is_empty() => {
                let (attr, content) = &mut **b;
                if let Some(Block::Header(b)) = content.first_mut()
                    && b.1.id == attr.id
                {
                    let (_, heading, _) = &mut **b;
                    heading.id.clear();
                }
            }
            _ => {}
        });
        return;
    }
    enum HeadingId {
        Explicit(Text),
        Auto(Text),
        None,
    }
    let owner = heading_owners(
        ends.len(),
        notes.iter().map(|(_, _, headings, _)| headings.clone()),
    );
    let mut order: Vec<Vec<usize>> = vec![Vec::new(); notes.len() + 1];
    for (heading, container) in owner.iter().enumerate() {
        if let Some(list) = order.get_mut(container.unwrap_or(0)) {
            list.push(heading);
        }
    }
    // The explicit identifier or the base of an automatic identifier of each heading.
    let mut found: Vec<HeadingId> = (0..ends.len()).map(|_| HeadingId::None).collect();
    let mut containers: Vec<&mut Vec<Block>> = vec![blocks];
    containers.extend(notes.iter_mut().map(|(_, content, _, _)| content));
    for (container, list) in containers.iter_mut().zip(&order) {
        let mut list = list.iter();
        walk_blocks_only(container, &mut |block: &mut Block| {
            if let Block::Header(b) = block
                && let Some(slot) = list.next().and_then(|heading| found.get_mut(*heading))
            {
                let (_, attr, inlines) = &**b;
                *slot = if !attr.id.is_empty() {
                    HeadingId::Explicit(attr.id.clone())
                } else if automatic {
                    HeadingId::Auto(auto_identifier(inlines, options.extensions))
                } else {
                    HeadingId::None
                };
            }
        });
    }
    let mut ids = IdentifierSet::new();
    let mut assigned: Vec<Option<Text>> = found
        .into_iter()
        .zip(ends)
        .map(|(heading, end)| match heading {
            HeadingId::Explicit(id) => {
                if !ids.register(&id) {
                    logs.push((*end, LogMessage::DuplicateIdentifier(id, position(*end))));
                }
                None
            }
            HeadingId::Auto(base) => Some(ids.unique(&base)),
            HeadingId::None => Some(Text::default()),
        })
        .collect();
    for (container, list) in containers.iter_mut().zip(&order) {
        let mut list = list.iter();
        // The walk visits a division after its content.
        walk_blocks_only(container, &mut |block: &mut Block| match block {
            Block::Header(b) => {
                let (_, attr, _) = &mut **b;
                if let Some(Some(id)) = list
                    .next()
                    .and_then(|heading| assigned.get_mut(*heading))
                    .map(Option::take)
                {
                    attr.id = id;
                }
            }
            // Pandoc does not give a heading the identifier of the division
            // around it: the section division of its HTML writer has the
            // identifier of its heading.
            Block::Div(b) if !b.0.id.is_empty() => {
                let (attr, content) = &mut **b;
                if let Some(Block::Header(b)) = content.first_mut()
                    && b.1.id == attr.id
                {
                    let (_, heading, _) = &mut **b;
                    heading.id.clear();
                }
            }
            _ => {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_ast::json;
    use weavon_core::Extensions;

    fn read_with(input: &str, extensions: &[Extension]) -> (String, Vec<LogMessage>) {
        let mut options = ReaderOptions::default();
        options.extensions = Extensions::from_list(extensions);
        let mut context = Context::pure();
        let doc = read_html(input, "", &options, &mut context);
        let text = match doc {
            Ok(doc) => json::value_to_json(&doc.blocks),
            Err(error) => format!("error: {error}"),
        };
        (text, context.log().to_vec())
    }

    // A base with N characters and N links: the base is read once. Pandoc
    // 3.14 keeps each absolute target.
    #[test]
    fn the_base_uri_is_read_once() {
        let chars = |count: usize| {
            let input = format!(
                "<head><base href=\"{}\"></head>{}",
                "a".repeat(count),
                "<a href=\"https://x/z\">x</a>".repeat(count)
            );
            parse::URI_CHARS.with(|chars| chars.set(0));
            let text = blocks(&input);
            assert!(text.contains("https://x/z") && !text.contains("aaa"));
            parse::URI_CHARS.with(std::cell::Cell::get)
        };
        let (small, large) = (chars(250), chars(1000));
        assert!(
            large <= small * 5,
            "{small} characters for 250 links, {large} for 1000"
        );
    }

    fn blocks(input: &str) -> String {
        read_with(
            input,
            &[
                Extension::AutoIdentifiers,
                Extension::NativeDivs,
                Extension::NativeSpans,
            ],
        )
        .0
    }

    #[test]
    fn the_cell_budget_comes_from_the_limits_of_the_context() {
        let input = "<table><tr><td colspan=\"10\">a</td><td>b</td></tr></table>";
        let mut context = Context::pure();
        context.limits.max_table_cells = 20;
        let options = ReaderOptions::default();
        let error = read_html(&input.repeat(2), "", &options, &mut context).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the tables need more than 20 cells that the input does not write"
        );
        assert!(read_html(input, "", &options, &mut context).is_ok());
    }

    // Pandoc has no limit. Weavon stops when the tables of one document need
    // more than `Limits::max_table_cells` cells that the input does not write.
    // The spans stay small, so that a broken budget costs megabytes only;
    // huge values are checked in `table::tests` on the pure functions.
    #[test]
    fn the_cell_budget_is_for_the_document() {
        let spanning = |span: usize| {
            format!("<table><tr><td colspan=\"{span}\">a</td><td>b</td></tr></table>")
        };
        let error = "error: the tables need more than 200000 cells that the input does not write";
        // Each table costs 19,999 column specifications and 19,997 span slots.
        assert!(blocks(&spanning(19_998).repeat(5)).starts_with(r#"[{"t":"Table""#));
        assert_eq!(blocks(&spanning(19_998).repeat(16)), error);
        // A table inside a table counts too.
        let nested = format!(
            "<table><tr><td>{}</td><td colspan=\"60000\">x</td></tr></table>",
            spanning(60_000)
        );
        assert_eq!(blocks(&nested), error);
        assert!(blocks(&spanning(50_000)).starts_with(r#"[{"t":"Table""#));
        // Cells that the input writes cost nothing: 2,001 rows of 100 cells.
        let row = format!("<tr>{}</tr>", "<td>1</td>".repeat(100));
        let ordinary = format!("<table>{}</table>", row.repeat(2_001));
        assert!(blocks(&ordinary).starts_with(r#"[{"t":"Table""#));
    }

    // Each expected value below is the result of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for the same input.

    #[test]
    fn row_head_sums_of_the_largest_spans_do_not_overflow() {
        let empty = r#"[{"t":"Table","c":[["",[],[]],[null,[]],[],[["",[],[]],[]],[[["",[],[]],0,[],[[["",[],[]],[]]]]],[["",[],[]],[]]]}]"#;
        assert_eq!(
            blocks("<table><tr><th colspan=9223372036854775807><th><td></table>"),
            empty
        );
        assert_eq!(
            blocks(
                "<table><tr><th colspan=4611686018427387904><th colspan=4611686018427387904><td></table>"
            ),
            empty
        );
        assert_eq!(
            blocks(
                r#"<table><tr><th rowspan="2">h</th><td>a</td></tr><tr><td>b</td></tr></table>"#
            ),
            r#"[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidthDefault"}],[{"t":"AlignDefault"},{"t":"ColWidthDefault"}]],[["",[],[]],[]],[[["",[],[]],1,[],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},2,1,[{"t":"Plain","c":[{"t":"Str","c":"h"}]}]],[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"a"}]}]]]],[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Plain","c":[{"t":"Str","c":"b"}]}]]]]]]],[["",[],[]],[]]]}]"#
        );
    }

    #[test]
    fn reads_paragraphs_and_loose_text() {
        assert_eq!(
            blocks("text <i>i</i>\n<p>p</p>\nmore"),
            r#"[{"t":"Para","c":[{"t":"Str","c":"text"},{"t":"Space"},{"t":"Emph","c":[{"t":"Str","c":"i"}]}]},{"t":"Para","c":[{"t":"Str","c":"p"}]},{"t":"Para","c":[{"t":"Str","c":"more"}]}]"#
        );
        assert_eq!(
            blocks("<div>text<p>p</p></div>"),
            r#"[{"t":"Div","c":[["",[],[]],[{"t":"Plain","c":[{"t":"Str","c":"text"}]},{"t":"Para","c":[{"t":"Str","c":"p"}]}]]}]"#
        );
    }

    #[test]
    fn an_unclosed_inline_element_is_unknown_markup() {
        let (text, logs) = read_with("<div><b>bold <i>it</div>", &[Extension::NativeDivs]);
        assert_eq!(
            text,
            r#"[{"t":"Div","c":[["",[],[]],[{"t":"Plain","c":[{"t":"Str","c":"bold"}]},{"t":"Plain","c":[{"t":"Str","c":"it"}]}]]}]"#
        );
        let skipped: Vec<Text> = logs
            .iter()
            .filter_map(|message| match message {
                LogMessage::SkippedContent(text, _) => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(skipped, vec!["<b>", "<i>"]);
    }

    #[test]
    fn numbers_headings_in_document_order() {
        assert_eq!(
            blocks("<h1>A</h1><div><h1>A</h1></div><h2 id=\"a\">B</h2>"),
            r#"[{"t":"Header","c":[1,["a",[],[]],[{"t":"Str","c":"A"}]]},{"t":"Div","c":[["",[],[]],[{"t":"Header","c":[1,["a-1",[],[]],[{"t":"Str","c":"A"}]]}]]},{"t":"Header","c":[2,["a",[],[]],[{"t":"Str","c":"B"}]]}]"#
        );
        let (_, logs) = read_with("<h1 id=\"x\">A</h1><h1 id=\"x\">B</h1><p>x</p>", &[]);
        assert_eq!(
            logs,
            vec![LogMessage::DuplicateIdentifier(
                "x".into(),
                SourcePos::new("", 1, 30)
            )]
        );
    }

    #[test]
    fn reads_the_notes_of_the_html_writer() {
        let input = "<p>fn<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\" role=\"doc-noteref\"><sup>1</sup></a></p><section id=\"footnotes\" class=\"footnotes footnotes-end-of-document\" role=\"doc-endnotes\"><hr /><ol><li id=\"fn1\"><p>note<a href=\"#fnref1\" class=\"footnote-back\" role=\"doc-backlink\">\u{21a9}\u{fe0e}</a></p></li></ol></section>";
        assert_eq!(
            blocks(input),
            r#"[{"t":"Para","c":[{"t":"Str","c":"fn"},{"t":"Note","c":[{"t":"Para","c":[{"t":"Str","c":"note"}]}]}]}]"#
        );
        let (text, logs) = read_with(
            "<p>x<a href=\"#nope\" role=\"doc-noteref\">9</a> y</p>",
            &[],
        );
        assert_eq!(
            text,
            r#"[{"t":"Para","c":[{"t":"Str","c":"x"},{"t":"Note","c":[]},{"t":"Space"},{"t":"Str","c":"y"}]}]"#
        );
        assert_eq!(
            logs,
            vec![LogMessage::ReferenceNotFound(
                "nope".into(),
                SourcePos::new("", 1, 5)
            )]
        );
    }

    #[test]
    fn reads_only_the_main_element() {
        assert_eq!(
            blocks("<p>out</p><main><p>m</p></main><p>out</p>"),
            r#"[{"t":"Para","c":[{"t":"Str","c":"m"}]}]"#
        );
        assert_eq!(
            blocks("<p>out</p><main id=\"i\"><p>m</p></main>"),
            r#"[{"t":"Div","c":[["i",[],[["role","main"]]],[{"t":"Para","c":[{"t":"Str","c":"m"}]}]]}]"#
        );
    }

    #[test]
    fn svg_data_keeps_close_tags_for_empty_circles() {
        let (blocks, _) = read_with("<svg><circle/><rect></rect></svg>", &[]);
        // The encoded content is <svg><circle></circle><rect /></svg>.
        assert!(blocks.contains(
            "data:image/svg+xml;base64,PHN2Zz48Y2lyY2xlPjwvY2lyY2xlPjxyZWN0IC8+PC9zdmc+"
        ));
    }

    #[test]
    fn iframe_with_a_relative_source_reports_the_oracle_warning() {
        let (blocks, logs) = read_with(r#"<iframe src="x.html"></iframe>"#, &[]);
        assert_eq!(blocks, "[]");
        assert!(matches!(&logs[..], [
            LogMessage::Fetching(source),
            LogMessage::CouldNotFetchResource(resource, reason),
            LogMessage::SkippedContent(_, _)
        ] if source == "x.html" && resource == source
            && reason == "Could not fetch x.html\nInvalidUrlException \"x.html\" \"Invalid URL\""));
    }

    #[test]
    fn iframe_with_a_data_image_uses_its_source_as_the_image_target() {
        let src = "data:image/png;base64,YQ==";
        let input = format!(r#"<iframe id="box" src="{src}"><!-- empty --></iframe>"#);
        let mut context = Context::pure();
        let document =
            read_html(&input, SOURCE_NAME, &ReaderOptions::default(), &mut context).unwrap();
        assert_eq!(
            document.blocks,
            [Block::div(
                weavon_ast::Attr::new("", vec!["iframe".into()], Vec::new()),
                vec![Block::Plain(vec![Inline::image(
                    weavon_ast::Attr::default(),
                    Vec::new(),
                    weavon_ast::Target::new(src, "")
                )])]
            )]
        );
        assert!(context.log().is_empty());
    }

    #[test]
    fn iframe_html_fetch_respects_the_host_sandbox_and_nesting_limit() {
        const URL: &str = "https://example.invalid/frame";
        const INPUT: &str = r#"<iframe src="https://example.invalid/frame"></iframe>"#;
        const INNER: &str = "https://example.invalid/inner";
        struct Host {
            sandboxed: bool,
        }
        impl weavon_core::Host for Host {
            fn is_sandboxed(&self) -> bool {
                self.sandboxed
            }

            fn fetch_url(
                &mut self,
                url: &str,
                _: &[(Text, Text)],
            ) -> Result<(Vec<u8>, Option<Text>)> {
                assert!(!self.sandboxed);
                assert_eq!(url, URL);
                let html = format!(r#"<h1>Example</h1><iframe src="{INNER}"></iframe>"#);
                Ok((html.into_bytes(), Some("text/html; charset=UTF-8".into())))
            }
        }

        let mut options = ReaderOptions::default();
        options.extensions = Extensions::from_list(&[Extension::AutoIdentifiers]);
        let mut context = Context::new(Box::new(Host { sandboxed: false }));
        context.limits.max_nesting_depth = 2;
        let input = format!("<h1>Example</h1>{INPUT}");
        let doc = read_html(&input, SOURCE_NAME, &options, &mut context).unwrap();
        assert!(matches!(&doc.blocks[..], [Block::Header(h), Block::Div(d)]
            if matches!(&d.1[..], [Block::Header(bx)] if h.1.id == "example" && h.1.id == bx.1.id)));
        assert!(context.log().iter().any(|log| matches!(
            log,
            LogMessage::CouldNotFetchResource(url, detail)
                if url == INNER && detail.contains("nested too deeply")
        )));

        let mut context = Context::new(Box::new(Host { sandboxed: true }));
        for input in [
            INPUT,
            r#"<iframe src="data:text/html,%3Cp%3Etest"></iframe>"#,
        ] {
            let doc = read_html(input, SOURCE_NAME, &options, &mut context).unwrap();
            assert!(doc.blocks.is_empty());
        }
        assert!(
            context
                .log()
                .iter()
                .all(|log| !matches!(log, LogMessage::Fetching(_)))
        );
    }

    #[test]
    fn failed_table_discards_logs_before_raw_fallback() {
        let input = "<table><tr><td><foo>x</foo></td></tr>junk</table>\
            <table><tr><td>Y</td></tr></table>";
        let mut context = Context::pure();
        let doc = read_html(input, SOURCE_NAME, &ReaderOptions::default(), &mut context).unwrap();
        let [Block::Plain(first), Block::Plain(second), Block::Table(_)] = doc.blocks.as_slice()
        else {
            panic!("expected two text blocks and one table");
        };
        assert_eq!(first, &[Inline::Str("x".into())]);
        assert_eq!(second, &[Inline::Str("junk".into())]);
        let skipped: Vec<_> = context
            .log()
            .iter()
            .filter_map(|log| match log {
                LogMessage::SkippedContent(text, _) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            skipped,
            [
                "<table>", "<tr>", "<td>", "<foo>", "</foo>", "</td>", "</tr>", "</table>"
            ]
        );
    }

    #[test]
    fn list_style_is_a_fallback_for_list_style_type() {
        use weavon_ast::ListNumberStyle::{Decimal, DefaultStyle, LowerRoman};

        for (style, expected) in [
            ("list-style:lower-roman", LowerRoman),
            ("list-style:lower-roman;list-style-type:decimal", Decimal),
            ("list-style:inside lower-roman", DefaultStyle),
        ] {
            let input = format!(r#"<ol style="{style}"><li>A</li></ol>"#);
            let doc = read_html(
                &input,
                SOURCE_NAME,
                &ReaderOptions::default(),
                &mut Context::pure(),
            )
            .unwrap();
            let [Block::OrderedList(bx)] = doc.blocks.as_slice() else {
                panic!("expected one ordered list");
            };
            let (attrs, _) = &**bx;
            assert_eq!(attrs.style, expected);
        }
    }

    #[test]
    fn a_footer_opener_closes_the_table_body() {
        let input = "<table><thead><tr><td>A</td></tr><tbody><tr><td>B</td></tr><tfoot><tr><td>C</td></tr></table>";
        let with_close = input.replace("<tfoot>", "</tbody><tfoot>");
        let expected = blocks(&with_close);
        assert!(expected.starts_with(r#"[{"t":"Table""#));
        assert_eq!(blocks(input), expected);
    }

    #[test]
    fn native_zero_rowspan_stops_at_each_row_group() {
        use weavon_core::CompatMode;

        let input = r#"<table>
          <thead><tr><th>Quarter</th><th>Month</th><th>Total</th></tr></thead>
          <tbody><tr><th rowspan="0">Q1</th><th>January</th><td>12</td></tr>
          <tr><th>February</th><td>13</td></tr><tr><th>March</th><td>15</td></tr></tbody>
          <tbody><tr><th rowspan="0">Q2</th><th>April</th><td>9</td></tr>
          <tr><th>May</th><td>10</td></tr></tbody>
          <tfoot><tr><th colspan="2">Total</th><td>59</td></tr></tfoot>
        </table>"#;
        let explicit = input
            .replacen(r#"rowspan="0""#, r#"rowspan="3""#, 1)
            .replace(r#"rowspan="0""#, r#"rowspan="2""#);
        let read = |input, mode| {
            let mut context = Context::pure().with_compat(mode);
            read_html(input, SOURCE_NAME, &ReaderOptions::default(), &mut context).unwrap()
        };
        let compat = read(input, CompatMode::Pandoc3_14);
        let [Block::Table(table)] = compat.blocks.as_slice() else {
            panic!("expected a table");
        };
        assert_eq!(table.bodies[0].body[0].cells[0].row_span, 1);
        assert_eq!(
            read(input, CompatMode::Native),
            read(&explicit, CompatMode::Native)
        );
    }

    #[test]
    fn a_row_span_past_the_section_merges_later_sections() {
        let rows = r#"<tbody id="body"><tr><td>b</tr></tbody>
            <tfoot><tr><td>c</tr></tfoot>"#;
        let first = "<tr><th rowspan=2>h</tr>";
        for tag in ["thead", "tbody"] {
            let input = format!(r#"<table><{tag} id="first">{first}</{tag}>{rows}</table>"#);
            let mut context = Context::pure();
            let doc =
                read_html(&input, SOURCE_NAME, &ReaderOptions::default(), &mut context).unwrap();
            let [Block::Table(table)] = doc.blocks.as_slice() else {
                panic!("expected a table");
            };
            assert!(table.foot.rows.is_empty());
            if tag == "thead" {
                assert_eq!(table.head.attr.id, "first");
                assert_eq!(table.head.rows.len(), 3);
                assert_eq!(table.head.rows[0].cells[0].row_span, 2);
                assert!(table.bodies.is_empty());
            } else {
                let [body] = table.bodies.as_slice() else {
                    panic!("expected one table body");
                };
                assert_eq!(body.attr.id, "first");
                assert_eq!(body.head.len() + body.body.len(), 3);
            }
        }
    }

    /// The units of `conformance/cases/html-reader` that differ from Pandoc.
    /// Each one has a row in `docs/ISSUES.md`.
    const KNOWN_DIFFERENCES: &[&str] = &[
        "blocks/blocks-037",
        "extensions/extensions-016",
        "extensions/math-038",
        "extensions/math-189",
        "extensions/tex-100",
        "inlines/inlines-029",
    ];

    /// Runs the reader as the program does and returns the standard output,
    /// the standard error output and the exit code.
    fn run_as_program(format: &str, input: &str) -> (String, String, i64) {
        let mut options = ReaderOptions::default();
        options.extensions = weavon_core::FormatSpec::parse(format).extensions().unwrap();
        let mut context = Context::pure();
        match read(&Sources::from_text(input), &options, &mut context) {
            Ok(doc) => {
                let warnings: String = context
                    .log()
                    .iter()
                    .filter(|message| message.level() == weavon_core::Verbosity::Warning)
                    .map(LogMessage::render)
                    .collect();
                (format!("{}\n", json::to_json(&doc)), warnings, 0)
            }
            Err(error) => (
                String::new(),
                format!("{error}\n"),
                i64::from(error.exit_code()),
            ),
        }
    }

    /// Replays the recorded oracle results of the suite in this process.
    #[test]
    fn recorded_oracle_results_match() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance");
        let mut names: Vec<String> = std::fs::read_dir(format!("{root}/cases/html-reader"))
            .unwrap()
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| !name.starts_with("._"))
            .filter_map(|name| name.strip_suffix(".toml").map(str::to_owned))
            .collect();
        names.sort_cold();
        let mut checked = 0;
        let mut different: Vec<String> = Vec::new();
        for name in &names {
            let path = format!("{root}/cases/html-reader/{name}.toml");
            let cases: toml::Table =
                toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            let path = format!("{root}/expected/html-reader/{name}.json");
            let expected: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            let default_format = cases["from"].as_str().unwrap();
            for case in cases["case"].as_array().unwrap() {
                let id = case["id"].as_str().unwrap();
                let format = case
                    .get("from")
                    .and_then(|from| from.as_str())
                    .unwrap_or(default_format);
                let unit = &expected["units"][format!("{id}#read")];
                let (stdout, stderr, exit) =
                    run_as_program(format, case["input"].as_str().unwrap());
                checked += 1;
                let equal = unit["exit"].as_i64() == Some(exit)
                    && unit["stdout"].as_str() == Some(stdout.as_str())
                    && unit["stderr"].as_str() == Some(stderr.as_str());
                if !equal {
                    different.push(format!("{name}/{id}"));
                }
            }
        }
        assert!(checked >= 1200, "{checked} cases");
        assert_eq!(different, KNOWN_DIFFERENCES);
    }

    fn nested(open: &str, close: &str, depth: usize) -> String {
        let mut input = open.repeat(depth);
        input.push('x');
        input.push_str(&close.repeat(depth));
        input
    }

    const CONTAINERS: &[(&str, &str)] = &[
        ("<div>", "</div>"),
        ("<blockquote>", "</blockquote>"),
        ("<ul><li>", "</li></ul>"),
        ("<ol><li>", "</li></ol>"),
        ("<dl><dt>t</dt><dd>", "</dd></dl>"),
        ("<table><tr><td>", "</td></tr></table>"),
        ("<figure>", "</figure>"),
        ("<figure><figcaption>", "</figcaption></figure>"),
        ("<section>", "</section>"),
        ("<b>", "</b>"),
        ("<i><b>", "</b></i>"),
        ("<span>", "</span>"),
        ("<a href=\"u\">", "</a>"),
        ("<q>", "</q>"),
        ("<sub>", "</sub>"),
        ("<code>", "</code>"),
        ("<p><b>", ""),
        ("<h1>", ""),
        ("<details>", "</details>"),
        ("<b>", ""),
        ("<dl><dd>", ""),
        ("<table><tr><td>", ""),
        ("<svg>", "</svg>"),
        ("<a role=\"doc-noteref\" href=\"#x\">", "</a>"),
        ("<tt><b>", "</b></tt>"),
        ("<q><code>", "</code></q>"),
        ("<pre>", "</pre>"),
        ("<div class=\"line-block\">", "</div>"),
        (
            "<section role=\"doc-endnotes\"><ol><li id=\"n\"><h1>a</h1>",
            "</li></ol></section>",
        ),
    ];

    /// Text that nests quotation marks, math groups or braces: the scans
    /// of a text token do not recurse below the quotation limit.
    #[test]
    fn deep_text_constructs_are_safe() {
        on_small_stack(|| {
            let extensions = [
                Extension::Smart,
                Extension::TexMathDollars,
                Extension::TexMathSingleBackslash,
                Extension::RawTex,
            ];
            for unit in ["\"a '", "$\\text{", "\\ref{", "\\ref[", "{"] {
                for count in [10_000, 100_000] {
                    let input = format!("<p>{}</p>", unit.repeat(count));
                    let (text, _) = read_with(&input, &extensions);
                    assert!(text.starts_with('['), "{unit} at {count}");
                }
            }
        });
    }

    /// Runs `test` on a thread with a 2 MB stack, as a library user has.
    fn on_small_stack(test: impl FnOnce() + Send + 'static) {
        let handle = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(test);
        let joined = handle.map(std::thread::JoinHandle::join);
        assert!(matches!(joined, Ok(Ok(()))), "the test thread failed");
    }

    #[test]
    fn deep_nesting_gives_the_depth_error_or_a_result() {
        on_small_stack(|| {
            for (open, close) in CONTAINERS {
                for depth in [10_000, 100_000] {
                    let (text, _) = read_with(
                        &nested(open, close, depth),
                        &[
                            Extension::NativeDivs,
                            Extension::NativeSpans,
                            Extension::AutoIdentifiers,
                        ],
                    );
                    assert!(
                        text.starts_with('[') || text == "error: the document is nested too deeply",
                        "{open} at {depth}: {}",
                        text.chars().take(80).collect::<String>()
                    );
                }
            }
            let flat: String = (1..=10_000)
                .map(|level| format!("<h{level}>x</h{level}>"))
                .collect();
            assert!(blocks(&flat).starts_with('['));
        });
    }

    #[test]
    fn the_default_depth_limit_is_safe() {
        on_small_stack(|| {
            for (open, close) in CONTAINERS {
                for depth in [127, 128, 129] {
                    let (text, _) = read_with(
                        &nested(open, close, depth),
                        &[
                            Extension::NativeDivs,
                            Extension::NativeSpans,
                            Extension::AutoIdentifiers,
                        ],
                    );
                    assert!(
                        text.starts_with('[') || text == "error: the document is nested too deeply",
                        "{open} at {depth}"
                    );
                }
            }
        });
    }

    #[test]
    fn converts_mathml_to_tex() {
        use weavon_ast::MathType;

        let mathml = "<msup><mi>x</mi><mn>2</mn></msup>";
        for (display, kind) in [
            ("", MathType::InlineMath),
            (" display=\"block\"", MathType::DisplayMath),
        ] {
            let mut context = Context::pure();
            let document = read_html(
                &format!("<p>é <math{display}>{mathml}</math></p>"),
                SOURCE_NAME,
                &ReaderOptions::default(),
                &mut context,
            )
            .unwrap();
            assert_eq!(
                document.blocks,
                [Block::Para(vec![
                    Inline::Str("é".into()),
                    Inline::Space,
                    Inline::Math(kind, "x^{2}".into())
                ])]
            );
        }
    }

    #[test]
    fn unsupported_mathml_keeps_text_and_attributes() {
        let (actual, _) = read_with(
            "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mlongdiv>\n<mn>3</mn>\n<mn>12</mn>\n</mlongdiv></math>",
            &[Extension::RawHtml],
        );
        assert_eq!(
            actual,
            r#"[{"t":"Plain","c":[{"t":"Span","c":[["",["math"],[["xmlns","http://www.w3.org/1998/Math/MathML"]]],[{"t":"SoftBreak"},{"t":"Str","c":"3"},{"t":"SoftBreak"},{"t":"Str","c":"12"},{"t":"SoftBreak"}]]}]}]"#
        );
    }

    /// Returns the parser steps for an input that repeats `unit` `count` times.
    fn steps(unit: &str, count: usize) -> u64 {
        let input = unit.repeat(count);
        let (mut tokens, all_canonical) = weavon_tagsoup::tokenize_compact(&input);
        if !all_canonical {
            canonicalize_compact(&input, &mut tokens);
        }
        let extensions = Extensions::from_list(&[Extension::NativeDivs, Extension::NativeSpans]);
        let mut parser = Parser::new(
            &input,
            &tokens,
            extensions,
            Text::default(),
            &weavon_core::ConversionLimits::default(),
        );
        let result = parser.document();
        assert_ne!(result.err(), Some(Stop::Budget), "{unit}");
        parser.steps
    }

    /// Returns the minimum time of 5 reads of `unit` repeated `count` times.
    fn read_time(unit: &str, count: usize) -> std::time::Duration {
        let input = unit.repeat(count);
        (0..5)
            .map(|_| {
                let start = std::time::Instant::now();
                read_with(&input, &[]);
                start.elapsed()
            })
            .min()
            .unwrap_or_default()
    }

    /// The step test below does not see a scan that skips tokens without a
    /// step, so this test also checks the time in the timing profile.
    #[test]
    fn repeated_definition_list_tags_take_linear_time() {
        for unit in ["<dl>", "<dl><dt>a</dt>", "<dl><p>x</p>"] {
            let (small, large) = (read_time(unit, 1000), read_time(unit, 8000));
            if std::env::var_os("WEAVON_TIMING").is_some() {
                assert!(
                    large < small * 24,
                    "{unit}: {small:?} for 1000, {large:?} for 8000"
                );
            }
        }
    }

    /// Returns the inlines that `codify` visits for `count` nested pairs of a
    /// code element and a formatting element.
    fn code_visits(count: usize) -> u64 {
        let input = format!("{}x{}", "<tt><b>".repeat(count), "</b></tt>".repeat(count));
        let (mut tokens, all_canonical) = weavon_tagsoup::tokenize_compact(&input);
        if !all_canonical {
            canonicalize_compact(&input, &mut tokens);
        }
        let mut limits = weavon_core::ConversionLimits::default();
        limits.limits.max_nesting_depth = 4 * count;
        let mut parser = Parser::new(
            &input,
            &tokens,
            Extensions::empty(),
            Text::default(),
            &limits,
        );
        parse::CODIFY_VISITS.with(|visits| visits.set(0));
        let blocks = parser.document();
        assert!(blocks.is_ok_and(|blocks| !json::value_to_json(&blocks).contains("Cite")));
        parse::CODIFY_VISITS.with(std::cell::Cell::get)
    }

    #[test]
    fn nested_code_elements_are_converted_once() {
        let (small, large) = (code_visits(40), code_visits(160));
        assert!(large <= small * 5, "{small} visits for 40, {large} for 160");
    }

    #[test]
    fn the_work_is_linear_in_the_input() {
        let units = [
            "<p>a <b>b</b> <i>c</i></p>",
            "<b>",
            "</b>",
            "<p><b>x",
            "<div><b>x</div>",
            "<ul><li>a</li></ul>",
            "<li>a",
            "<table><tr><td>a</td></tr></table>",
            "<table><tr><td>a",
            "<dl><dt>a</dt><dd>b</dd></dl>",
            "<dl><dt>a</dt>",
            "<dl>",
            "<dl><p>x</p>",
            "<dt>a<dd>b",
            "<style>",
            "<svg>",
            "<script>x</script>",
            "<a href=\"#x\" role=\"doc-noteref\">",
            "<h1>x",
            "<span a=\"1\" b=\"2\">",
            "<pre><code>",
            "&amp;&#65;<!-- c -->",
            "<q>",
            "<td>",
            "<tr>",
            "<table>",
            "<math>",
        ];
        for unit in units {
            let (small, large) = (steps(unit, 500), steps(unit, 2000));
            assert!(
                large <= small.saturating_mul(5).saturating_add(1000),
                "{unit}: {small} steps for 500, {large} steps for 2000"
            );
        }
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    fn plain_owners(count: usize, ranges: &[std::ops::Range<usize>]) -> Vec<Option<usize>> {
        let mut owner = vec![None; count];
        for (index, range) in ranges.iter().enumerate() {
            for slot in owner.get_mut(range.clone()).unwrap_or_default() {
                slot.get_or_insert(index + 1);
            }
        }
        owner
    }

    // N nested notes around the same N headings.
    #[test]
    fn nested_notes_give_each_heading_its_owner_once() {
        let steps = |count: usize| {
            OWNER_STEPS.with(|steps| steps.set(0));
            let owner = heading_owners(count, (0..count).map(|_| 0..count));
            assert!(owner.iter().all(|owner| *owner == Some(1)));
            OWNER_STEPS.with(std::cell::Cell::get)
        };
        let (small, large) = (steps(500), steps(2000));
        assert!(
            large <= small * 5 + 8,
            "{small} steps for 500 notes, {large} for 2000"
        );
        let mut seed: u64 = 3;
        let mut next = |limit: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            usize::try_from(seed >> 33).unwrap_or(0) % limit
        };
        for _ in 0..2000 {
            let count = next(12);
            let ranges: Vec<_> = (0..next(6))
                .map(|_| {
                    let start = next(14);
                    start..start + next(8)
                })
                .collect();
            assert_eq!(
                heading_owners(count, ranges.iter().cloned()),
                plain_owners(count, &ranges),
                "{count} {ranges:?}"
            );
        }
    }
}

#[cfg(test)]
mod gdocs_integration_tests {
    use super::*;
    use weavon_ast::json;
    use weavon_core::{CompatMode, Extensions};

    #[test]
    fn google_docs_html_is_normalized_only_in_native_mode() {
        let gdocs = concat!(
            r#"<html><head><meta content="text/html; charset=UTF-8" http-equiv="content-type">"#,
            r#"<style type="text/css">.c0{color:#000}.c1{font-weight:700}.c2{font-style:italic}</style>"#,
            r#"</head><body class="c0 doc-content">"#,
            r#"<h1 class="c0" id="h.abc999"><span class="c0">Project Plan</span></h1>"#,
            r#"<p class="c0"><span class="c1">Important</span> "#,
            r#"<span class="c2">note</span> "#,
            r#"<span style="text-decoration:line-through">old</span> "#,
            r#"<span style="font-family:'Roboto Mono'">cargo test</span>"#,
            r##"<sup><a href="#cmnt1" id="cmnt_ref1">[a]</a></sup> "##,
            r#"<a class="c0" href="https://www.google.com/url?q=https%3A%2F%2Fexample.com%2Fspec&amp;sa=D&amp;ust=123">Spec</a>"#,
            r#"</p></body></html>"#,
        );

        let mut opts = ReaderOptions::default();
        opts.extensions = Extensions::from_list(&[
            Extension::AutoIdentifiers,
            Extension::NativeDivs,
            Extension::NativeSpans,
        ]);

        // Native mode: normalizes Google Docs markup cleanly.
        let mut native_opts = opts.clone();
        native_opts.native_features = true;
        let mut native_ctx = Context::pure().with_compat(CompatMode::Native);
        let native_doc = read_html(gdocs, "", &native_opts, &mut native_ctx)
            .ok()
            .unwrap_or_default();
        let native_json = json::value_to_json(&native_doc.blocks);
        assert!(native_json.contains(r#""project-plan""#), "{native_json}");
        assert!(!native_json.contains("h.abc999"), "{native_json}");
        assert!(
            native_json.contains(r#"{"t":"Strong","c":[{"t":"Str","c":"Important"}]}"#),
            "{native_json}"
        );
        assert!(
            native_json.contains(r#"{"t":"Emph","c":[{"t":"Str","c":"note"}]}"#),
            "{native_json}"
        );
        assert!(
            native_json.contains(r#"{"t":"Strikeout","c":[{"t":"Str","c":"old"}]}"#),
            "{native_json}"
        );
        assert!(
            native_json.contains(r#"{"t":"Code","c":[["",[],[]],"cargo test"]}"#),
            "{native_json}"
        );
        assert!(
            native_json.contains(r#""https://example.com/spec""#),
            "{native_json}"
        );
        assert!(!native_json.contains("google.com/url"), "{native_json}");
        assert!(!native_json.contains("cmnt"), "{native_json}");
        assert!(!native_json.contains(r#""c0""#), "{native_json}");

        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compat mode: 100% untouched Pandoc output even when native_features is set.
        let mut compat_ctx = Context::pure().with_compat(CompatMode::Pandoc3_14);
        let compat_doc = read_html(gdocs, "", &native_opts, &mut compat_ctx)
            .ok()
            .unwrap_or_default();
        let compat_json = json::value_to_json(&compat_doc.blocks);
        assert!(compat_json.contains("h.abc999"), "{compat_json}");
        assert!(compat_json.contains("google.com/url"), "{compat_json}");
        assert!(compat_json.contains(r#""c0""#), "{compat_json}");
        assert!(compat_json.contains("cmnt1"), "{compat_json}");
        assert!(!compat_json.contains(r#""t":"Strong""#), "{compat_json}");
    }

    #[test]
    fn google_docs_heading_links_rewrite_to_generated_slug_in_read_html() {
        let gdocs = concat!(
            r#"<html><head><style>.c0{font-style:italic}</style></head><body class="doc-content">"#,
            r#"<h1 id="h.abc999">Project Plan</h1>"#,
            r##"<p><a href="#h.abc999">Jump</a> <span class="c0" style="font-style:normal">Plain</span></p>"##,
            r#"</body></html>"#,
        );
        let mut opts = ReaderOptions::default();
        opts.extensions = Extensions::from_list(&[
            Extension::AutoIdentifiers,
            Extension::NativeDivs,
            Extension::NativeSpans,
        ]);
        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_html(gdocs, "", &opts, &mut ctx)
            .ok()
            .unwrap_or_default();
        let out = json::value_to_json(&doc.blocks);
        assert!(out.contains(r#""project-plan""#), "{out}");
        assert!(out.contains(r##""#project-plan""##), "{out}");
        assert!(!out.contains("h.abc999"), "{out}");
        assert!(!out.contains(r#""t":"Emph""#), "{out}");
    }

    #[test]
    fn google_docs_clipboard_guid_wrapper_is_unwrapped_in_native_mode() {
        let html = r#"<b id="docs-internal-guid-1234" style="font-weight:normal;"><p><span style="font-weight:700">Bold</span> and plain</p></b>"#;
        let mut opts = ReaderOptions::default();
        opts.native_features = true;
        opts.extensions = Extensions::from_list(&[Extension::NativeSpans]);
        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_html(html, "", &opts, &mut ctx)
            .ok()
            .unwrap_or_default();
        let out = json::value_to_json(&doc.blocks);
        assert!(
            out.contains(r#"{"t":"Strong","c":[{"t":"Str","c":"Bold"}]}"#),
            "{out}"
        );
        assert!(out.contains(r#"{"t":"Str","c":"plain"}"#), "{out}");
        assert!(!out.contains("docs-internal-guid"), "{out}");
    }

    #[test]
    fn google_docs_detector_ignores_marker_text_and_comments_in_native_mode() {
        let mut opts = ReaderOptions::default();
        opts.native_features = true;
        opts.extensions = Extensions::from_list(&[Extension::NativeSpans]);
        for html in [
            r#"<p><span class="c0" style="color:red">red</span> docs-internal-guid-example</p>"#,
            r#"<!-- lst-kix_example --><p><span class="c0" style="color:red">red</span></p>"#,
            r#"<!-- docs-internal-guid-123 --><p><span class="c0" style="color:red">red</span></p>"#,
            r#"<p><span class="c0" style="color:red">red</span> lst-kix_example</p>"#,
        ] {
            assert!(!is_google_docs_html(html), "false positive on {html}");
            let mut ctx = Context::pure().with_compat(CompatMode::Native);
            let doc = read_html(html, "", &opts, &mut ctx).unwrap();
            let out = json::value_to_json(&doc.blocks);
            assert!(
                out.contains(r#"["",["c0"],[["style","color:red"]]]"#),
                "styled span lost on {html}: {out}"
            );
        }
        assert!(is_google_docs_html(
            r#"<ul class="c1 lst-kix_abc-0 start"><li>Item</li></ul>"#
        ));
        assert!(is_google_docs_html(
            r#"<style>.lst-kix_abc-0>li:before{content:"x"}</style><p class="c0">Item</p>"#
        ));
    }

    #[test]
    fn ordinary_html_body_doc_content_preserves_span_ids_in_native_mode() {
        let html = concat!(
            r#"<html><head><meta content="text/html; charset=UTF-8" http-equiv="content-type">"#,
            r#"<style>.doc-content{margin:0 auto}</style></head>"#,
            r#"<body class="doc-content"><p><span id="keep-id">Text</span></p></body></html>"#,
        );
        let mut opts = ReaderOptions::default();
        opts.extensions = Extensions::from_list(&[Extension::NativeSpans]);
        let mut ctx = Context::pure().with_compat(CompatMode::Native);
        let doc = read_html(html, "", &opts, &mut ctx).unwrap();
        let out = json::value_to_json(&doc.blocks);
        assert!(
            out.contains(r#""keep-id""#),
            "ordinary HTML body.doc-content lost span id: {out}"
        );
    }

    #[test]
    fn html_dir_attribute_is_preserved_in_native_mode_and_omitted_in_compat_mode() {
        let html = concat!(
            r#"<!DOCTYPE html><html lang="ar" dir="rtl"><head><meta charset="utf-8">"#,
            r#"<title>اختبار</title></head><body><p>مرحبا</p></body></html>"#,
        );
        let opts = ReaderOptions::default();

        let mut native_ctx = Context::pure().with_compat(CompatMode::Native);
        let native_doc = read_html(html, "", &opts, &mut native_ctx).unwrap();
        assert_eq!(
            native_doc
                .meta
                .0
                .get("lang")
                .map(weavon_core::shared::stringify_meta)
                .as_deref(),
            Some("ar")
        );
        assert_eq!(
            native_doc
                .meta
                .0
                .get("dir")
                .map(weavon_core::shared::stringify_meta)
                .as_deref(),
            Some("rtl")
        );

        let ltr_html = r#"<html lang="en" dir="ltr"><body><p>Hello</p></body></html>"#;
        let ltr_doc = read_html(ltr_html, "", &opts, &mut native_ctx).unwrap();
        assert_eq!(
            ltr_doc
                .meta
                .0
                .get("dir")
                .map(weavon_core::shared::stringify_meta)
                .as_deref(),
            Some("ltr")
        );

        let mut compat_ctx = Context::pure().with_compat(CompatMode::Pandoc3_14);
        let compat_doc = read_html(html, "", &opts, &mut compat_ctx).unwrap();
        assert!(!compat_doc.meta.0.contains_key("dir"));
    }

    #[test]
    fn note_ref_with_null_byte_warns_and_preserves_later_valid_note() {
        let html = concat!(
            r##"<p><a href="#n&#0;x" role="doc-noteref">1</a> "##,
            r##"<a href="#n" role="doc-noteref">2</a></p>"##,
            r#"<section class="footnotes" role="doc-endnotes"><ol>"#,
            r#"<li id="n" role="doc-endnote"><p>Real note</p></li>"#,
            r#"</ol></section>"#,
        );
        let mut ctx = Context::pure();
        let doc = read_html(html, "", &ReaderOptions::default(), &mut ctx).unwrap();
        let out = json::value_to_json(&doc.blocks);
        assert_eq!(
            out,
            r#"[{"t":"Para","c":[{"t":"Note","c":[]},{"t":"Space"},{"t":"Note","c":[{"t":"Para","c":[{"t":"Str","c":"Real"},{"t":"Space"},{"t":"Str","c":"note"}]}]}]}]"#
        );
        let logs: String = ctx.log().iter().map(|m| m.render()).collect();
        assert!(
            logs.contains("Reference not found for 'n\0x'"),
            "expected ReferenceNotFound for 'n\\0x', got: {logs:?}"
        );
    }

    #[test]
    fn ragged_table_with_wide_row_and_empty_rows_stops_at_cell_budget() {
        let mut html = String::from("<table><tbody><tr>");
        for _ in 0..5_000 {
            html.push_str("<td></td>");
        }
        html.push_str("</tr>");
        for _ in 0..5_000 {
            html.push_str("<tr></tr>");
        }
        html.push_str("</tbody></table>");

        let mut context = Context::pure();
        context.limits.max_table_cells = 10_000;
        let options = ReaderOptions::default();
        let err = read_html(&html, "", &options, &mut context).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the tables need more than 10000 cells that the input does not write"
        );
    }

    #[test]
    fn unclosed_table_recovers_paragraphs_even_with_low_cell_budget() {
        let mut context = Context::pure();
        context.limits.max_table_cells = 8;
        let options = ReaderOptions::default();
        let doc = read_html(
            "<table><tbody><tr><td colspan=\"5\">Keep</td></tr></tbody><p>After</p>",
            "",
            &options,
            &mut context,
        )
        .expect("unclosed table should recover paragraphs");
        let json = weavon_ast::json::value_to_json(&doc.blocks);
        assert!(json.contains("\"Keep\""), "got: {json}");
        assert!(json.contains("\"After\""), "got: {json}");
    }
}
