//! The Markdown writer family of Weavon.
//!
//! One writer gives the output of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for the formats `markdown`,
//! `markdown_strict`, `markdown_phpextra`, `markdown_mmd`, `markdown_github`,
//! `gfm`, `commonmark`, `commonmark_x`, `plain` and `markua`. The extensions
//! in [`WriterOptions::extensions`] select most of the syntax. The variant of
//! the format selects the rest.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::SliceExt as _;

use weavon_core::shared::{IntoText, text_from};
mod blocks;
mod caption;
#[cfg(test)]
mod conformance_tests;
mod entities;
mod escape;
mod html;
mod inlines;
mod llm;
mod mdx;
#[cfg(test)]
mod native_tests;
mod ssg;
mod standalone;
mod tables;
mod uri;

pub use llm::{llm_markdown_extensions, write_llm_markdown};
pub use ssg::{SsgDialect, write_ssg_markdown};
pub use tables::render_grid_table;
#[doc(hidden)]
pub use uri::{autolink_label, escape_uri};

use std::sync::Arc;
use std::time::Instant;

use weavon_ast::{Attr, Block, Inline, Pandoc, Target, Text};
use weavon_core::{
    CancelToken, Context, Error, Extension, Extensions, FormatId, LogMessage, ReferenceLocation,
    WrapOption, Writer, WriterOptions,
};
use weavon_layout::{Doc, Parts, Stream, blankline, cr, empty, hang, literal, nest, space};

type Result<T> = std::result::Result<T, weavon_core::error::BoxError>;

/// The syntax family of an output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Variant {
    /// Pandoc Markdown and its variants such as `markdown_strict`.
    Markdown,
    /// `commonmark`, `commonmark_x` and `gfm`.
    Commonmark,
    /// `plain`.
    Plain,
    /// `markua`.
    Markua,
}

/// The output dialect: the standard writers, or a native writer that
/// renders callouts in its own syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialect {
    /// The writers of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
    Standard,
    /// Clean Markdown for language models ([`write_llm_markdown`]).
    Llm,
    /// The Markdown of a static site generator ([`write_ssg_markdown`]).
    Ssg(SsgDialect),
}

/// Returns the writer for a format name of this crate.
pub fn writer(format: &str) -> Option<Writer> {
    let variant = match FormatId::from_name(format) {
        Some(
            FormatId::Markdown
            | FormatId::MarkdownStrict
            | FormatId::MarkdownPhpextra
            | FormatId::MarkdownMmd
            | FormatId::MarkdownGithub,
        ) => Variant::Markdown,
        Some(FormatId::Gfm | FormatId::Commonmark | FormatId::CommonmarkX) => Variant::Commonmark,
        Some(FormatId::Plain) => Variant::Plain,
        Some(FormatId::Markua) => Variant::Markua,
        _ => return None,
    };
    Some(Writer::Text(Arc::new(weavon_core::TemplateWriter(
        move |doc: &Pandoc, options: &WriterOptions, context: &mut Context| {
            write(doc, options, context, variant)
        },
    ))))
}

/// Renders a document as a Pandoc Markdown fragment in the forms that the
/// Markdown reader reads back to the same document tree (for `weavon fmt`).
///
/// The output differs from the `markdown` writer of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> in four
/// places. An identifier that cannot follow `#` uses the quoted `id` form.
/// Curly quotes in text stay curly, so that they do not become
/// quoted text. Two ordered lists with different number styles have no
/// separator comment. Two `Plain` blocks in a list item have a blank line
/// between them.
///
/// # Errors
///
/// The errors of the `markdown` writer.
pub fn write_round_trip_markdown(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> weavon_core::Result<Text> {
    let mut w = W::for_context(options, Variant::Markdown, context);
    w.round_trip = true;
    let mut out = Stream::new(line_width_for(options, Variant::Markdown));
    w.document(&doc.blocks, &mut out)?;
    let body = out.finish().into_text();
    for message in std::mem::take(&mut w.messages) {
        context.report(message);
    }
    Ok(body)
}

/// Renders a document as a fragment.
fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    variant: Variant,
) -> weavon_core::Result<Text> {
    write_dialect(doc, options, context, variant, Dialect::Standard)
}

/// Renders a document in a dialect. Without a template, an SSG dialect
/// writes the metadata as YAML front matter before the body.
pub(crate) fn write_dialect(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    variant: Variant,
    dialect: Dialect,
) -> weavon_core::Result<Text> {
    let mut w = W::for_context(options, variant, context);
    w.dialect = dialect;
    let blocks = match doc.blocks.split_last() {
        Some((Block::Div(b), rest)) if b.0.id == "refs" && w.has(Extension::Citations) => rest,
        _ => &doc.blocks,
    };
    let output = match &options.template {
        Some(template) => w.standalone(doc, blocks, template, context)?,
        None => {
            // Pandoc converts the metadata before the body, also for a
            // fragment, so the notes of the metadata take the first numbers.
            let mut meta = w.meta_context(&doc.meta)?;
            meta.0.remove("meta-json");
            let front_matter = match dialect {
                Dialect::Ssg(_) if !doc.meta.0.is_empty() => w.title_block(&meta),
                _ => None,
            };
            if options.table_of_contents {
                let _ = w.toc(blocks)?;
            }
            let mut out = Stream::new(line_width_for(options, variant));
            if let Some(front_matter) = front_matter {
                out.push(front_matter + blankline());
            }
            w.document(blocks, &mut out)?;
            out.finish().into_text()
        }
    };
    for message in std::mem::take(&mut w.messages) {
        context.report(message);
    }
    Ok(output)
}

#[cfg(test)]
fn without_final_line(mut text: Text) -> Text {
    if text.ends_with('\n') && !text.ends_with("\n\n") {
        text.pop();
    }
    text
}

/// The line width of the output, or `None` for lines without a limit.
/// `hard_line_breaks` disables wrapping in non-plain formats because any
/// inserted wrap would become a hard line break.
pub(crate) fn line_width_for(options: &WriterOptions, variant: Variant) -> Option<usize> {
    if variant != Variant::Plain && options.extensions.contains(Extension::HardLineBreaks) {
        return None;
    }
    match options.wrap_text {
        WrapOption::WrapAuto => usize::try_from(options.columns).ok(),
        WrapOption::WrapNone | WrapOption::WrapPreserve => None,
    }
}

/// A link reference: the label, the target and the prefixed attributes.
pub(crate) struct LinkRef {
    pub label: Text,
    pub target: Target,
    pub attr: Attr,
}

/// The target of a link reference: the URL, the title and the attributes
/// text of the element.
pub(crate) type RefKey = (Text, Text, Text);

/// The content of a note that waits for output.
pub(crate) enum NoteBody {
    /// A copy of a note outside the notes that are being written.
    Owned(Vec<Block>),
    /// A note inside a note that is being written, by its [`note_key`].
    /// The writer takes the content from the outer note without a copy.
    Inner(usize),
}

/// A note that waits for output.
pub(crate) struct PendingNote {
    pub body: NoteBody,
    pub state: NoteState,
}

/// The number of a waiting note, its nesting depth and the changes of its
/// position: the text of a heading or of upper-case text changes the text
/// of its notes too.
pub(crate) struct NoteState {
    pub number: usize,
    pub depth: usize,
    pub upper: bool,
    pub breaks_as_spaces: bool,
}

/// Non-generic collision-safe hash bucket index over a parallel `Vec` of entries.
/// Preserves O(1) expected lookup, insert, and LIFO truncate without
/// monomorphizing `HashMap` for each key/value type.
pub(crate) struct HashIndex {
    heads: Vec<usize>,
    next: Vec<usize>,
    hashes: Vec<u64>,
    #[cfg(test)]
    pub(crate) probes: std::cell::Cell<usize>,
}

const EMPTY_SLOT: usize = usize::MAX;

impl HashIndex {
    pub(crate) const fn new() -> Self {
        Self {
            heads: Vec::new(),
            next: Vec::new(),
            hashes: Vec::new(),
            #[cfg(test)]
            probes: std::cell::Cell::new(0),
        }
    }

    pub(crate) fn find(&self, hash: u64, mut matches: impl FnMut(usize) -> bool) -> Option<usize> {
        let len = self.heads.len();
        if len == 0 {
            return None;
        }
        let mut idx = self.heads.copy_at((hash as usize) & (len - 1));
        while idx != EMPTY_SLOT {
            #[cfg(test)]
            self.probes.set(self.probes.get() + 1);
            if self.hashes.copy_at(idx) == hash && matches(idx) {
                return Some(idx);
            }
            idx = self.next.copy_at(idx);
        }
        None
    }

    pub(crate) fn push(&mut self, hash: u64) {
        let id = self.next.len();
        if (id + 1) * 2 > self.heads.len() {
            let new_cap = (self.heads.len() * 2).max(16);
            self.rehash(new_cap);
        }
        let bucket = (hash as usize) & (self.heads.len() - 1);
        let prev_head = self.heads.copy_at(bucket);
        self.next.push(prev_head);
        self.hashes.push(hash);
        *self.heads.at_mut(bucket) = id;
    }

    fn rehash(&mut self, new_cap: usize) {
        self.heads.clear();
        self.heads.resize(new_cap, EMPTY_SLOT);
        let mask = new_cap - 1;
        for (id, &hash) in self.hashes.iter().enumerate() {
            let bucket = (hash as usize) & mask;
            *self.next.at_mut(id) = self.heads.copy_at(bucket);
            *self.heads.at_mut(bucket) = id;
        }
    }

    pub(crate) fn clear(&mut self) {
        self.heads.clear();
        self.next.clear();
        self.hashes.clear();
    }
}

/// The state of one run of the writer.
pub(crate) struct W<'a> {
    pub opts: &'a WriterOptions,
    pub variant: Variant,
    pub dialect: Dialect,
    /// The longest callout fence in the content written last, for the
    /// callout forms that need a longer fence around a nested callout.
    pub callout_fence: usize,
    pub ext: Extensions,
    /// The notes that wait for output. They are rendered with the other
    /// notes of their section, so that a note inside a note takes the
    /// number after the last waiting note, as in Pandoc.
    pub notes: Vec<PendingNote>,
    /// The number of note numbers given so far.
    pub note_count: usize,
    /// The [`note_key`] of each note directly inside the notes that are
    /// being written.
    pub note_keys: Vec<usize>,
    /// The link references that wait for output.
    pub refs: Vec<LinkRef>,
    pub depth: usize,
    pub max_depth: usize,
    /// The largest number of grid positions (rows times columns) of one table.
    pub max_table_cells: usize,
    pub deadline: Option<Instant>,
    pub cancel: Option<CancelToken>,
    pub messages: Vec<LogMessage>,
    /// `true` inside a table cell.
    pub in_table: bool,
    /// `true` inside a heading.
    pub in_heading: bool,
    /// `true` inside a CommonMark heading that contains a `LineBreak`.
    pub heading_has_breaks: bool,
    /// `true` inside `math_fallback` (suppresses `plain+gutenberg` `_` on `Emph`).
    pub in_math: bool,
    /// The number of images written so far.
    pub images: usize,
    /// The number of Markdown `[...]` links written so far.
    pub links: usize,
    /// `true` while rendering children of a collapsed reference link (`[...][]`),
    /// disabling shortcut reference links inside it.
    pub no_shortcut: bool,
    /// `true` while flushing notes and references before a heading under
    /// `--reference-location=section`, preventing nested headings in those
    /// notes from triggering another section flush.
    pub in_section_flush: bool,
    pub image_label_depth: usize,
    pub image_label_repeats: usize,
    /// `true` inside an entry of the table of contents, which drops notes
    /// and writes links as their content.
    pub in_toc: bool,
    /// The number of fenced divs in the content written last, counted
    /// through divs only: a list or a quote between two divs stops the count.
    pub div_count: usize,
    /// `true` inside small caps that use upper-case text.
    pub upper: bool,
    /// `true` inside a superscript or subscript, where spaces need a backslash.
    pub in_script: bool,
    /// `true` in a note of a heading, whose line breaks are spaces.
    pub breaks_as_spaces: bool,
    /// Lazy per-document random hash state shared by all [`HashIndex`] tables.
    pub hash_state: Option<std::collections::hash_map::RandomState>,
    /// The text labels of the link references, as [`reference_key`] gives them.
    pub ref_labels: Vec<Text>,
    /// Hash index over [`Self::ref_labels`].
    pub ref_label_index: HashIndex,
    /// Each `(normalized_label, target_key)` pair and its number: 0 for the
    /// target of the text label, else the number of its numbered label.
    pub ref_targets: Vec<(Text, RefKey, u64)>,
    /// Hash index over [`Self::ref_targets`].
    pub ref_target_index: HashIndex,
    /// The label of each target in `refs`.
    pub pending_targets: Vec<(RefKey, Text)>,
    /// Hash index over [`Self::pending_targets`].
    pub pending_target_index: HashIndex,
    /// The first number that can be free for a numbered reference label.
    pub next_ref_number: u64,
    /// Exact integer text labels already claimed by earlier references (for
    /// example `"1"`, but not `"1 "` with trailing whitespace).
    pub used_ref_numbers: std::collections::BTreeSet<u64>,
    /// The number of enclosing list items.
    pub list_level: usize,
    /// The automatic identifiers of the headings written so far.
    pub heading_ids: weavon_core::shared::IdentifierSet,
    /// True while rendering the body of a CriticMarkup `{==…==}` comment
    /// highlight, so an inner partial `.mark` span stays `[…]{.mark}` instead
    /// of emitting nested `{==…==}` delimiters.
    pub in_critic_highlight: bool,
    /// `true` for [`write_round_trip_markdown`].
    pub round_trip: bool,
    /// The number of note contents that the writer copied.
    #[cfg(test)]
    pub note_copies: usize,
}

impl<'a> W<'a> {
    pub(crate) fn new(opts: &'a WriterOptions, variant: Variant, max_depth: usize) -> Self {
        W {
            opts,
            variant,
            dialect: Dialect::Standard,
            callout_fence: 0,
            ext: opts.extensions,
            notes: Vec::new(),
            note_count: 0,
            note_keys: Vec::new(),
            refs: Vec::new(),
            depth: 0,
            max_depth,
            max_table_cells: weavon_core::Limits::default().max_table_cells,
            deadline: None,
            cancel: None,
            messages: Vec::new(),
            in_table: false,
            in_heading: false,
            heading_has_breaks: false,
            in_math: false,
            in_toc: false,
            images: 0,
            links: 0,
            no_shortcut: false,
            in_section_flush: false,
            image_label_depth: 0,
            image_label_repeats: 0,
            list_level: 0,
            div_count: 0,
            upper: false,
            in_script: false,
            breaks_as_spaces: false,
            hash_state: None,
            ref_labels: Vec::new(),
            ref_label_index: HashIndex::new(),
            ref_targets: Vec::new(),
            ref_target_index: HashIndex::new(),
            pending_targets: Vec::new(),
            pending_target_index: HashIndex::new(),
            next_ref_number: 1,
            used_ref_numbers: std::collections::BTreeSet::new(),
            heading_ids: weavon_core::shared::IdentifierSet::new(),
            in_critic_highlight: false,
            round_trip: false,
            #[cfg(test)]
            note_copies: 0,
        }
    }

    fn for_context(opts: &'a WriterOptions, variant: Variant, context: &Context) -> Self {
        let mut w = W::new(opts, variant, context.limits.max_nesting_depth);
        w.max_table_cells = context.limits.max_table_cells;
        w.deadline = context.deadline();
        w.cancel = context.cancel_token().cloned();
        w
    }

    pub(crate) fn check_deadline(&self) -> Result<()> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(Error::Cancelled.into());
        }
        Context::check_deadline_at(self.deadline).map_err(Into::into)
    }

    pub(crate) fn has(&self, extension: Extension) -> bool {
        self.ext.contains(extension)
    }

    pub(crate) fn hash_value(&mut self, value: impl std::hash::Hash) -> u64 {
        use std::hash::BuildHasher;
        self.hash_state
            .get_or_insert_with(std::collections::hash_map::RandomState::new)
            .hash_one(value)
    }

    /// The empty comment that separates two elements. MDX has no HTML
    /// comments, so `x_mdx_safe` gives an empty MDX comment.
    pub(crate) fn separator_comment(&self) -> &'static str {
        if self.has(Extension::XMdxSafe) {
            "{/* */}"
        } else {
            "<!-- -->"
        }
    }

    /// Returns `true` when a reference whose label is its text can take the
    /// shortcut form `[text]`. The CommonMark variants have no extension for it.
    pub(crate) fn shortcut_references(&self) -> bool {
        !self.no_shortcut
            && (self.variant == Variant::Commonmark || self.has(Extension::ShortcutReferenceLinks))
    }

    pub(crate) fn plain(&self) -> bool {
        self.variant == Variant::Plain
    }

    /// Counts one nesting level and fails when the document is too deep.
    pub(crate) fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err(depth_error().into());
        }
        Ok(())
    }

    pub(crate) fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Converts the metadata with this writer, without the variables.
    fn meta_context(
        &mut self,
        meta: &weavon_ast::Meta,
    ) -> weavon_core::Result<weavon_templates::Context> {
        let max_depth = self.max_depth;
        let writer = std::cell::RefCell::new(&mut *self);
        weavon_core::shared::meta_context::meta_to_context(
            meta,
            &weavon_templates::Context::new(),
            max_depth,
            &mut |blocks| {
                let mut w = writer.write_ref();
                match w.opts.reference_location {
                    ReferenceLocation::EndOfBlock => w.meta_blocks_end_of_block(blocks),
                    ReferenceLocation::EndOfSection => w.meta_blocks_end_of_section(blocks),
                    ReferenceLocation::EndOfDocument => w.block_list(blocks),
                }
                .map_err(Into::into)
            },
            &mut |inlines| {
                writer
                    .write_ref()
                    .inline_list(inlines, false)
                    .map_err(Into::into)
            },
        )
    }

    /// Renders `MetaBlocks` under `--reference-location=block`, flushing
    /// waiting notes after each block in `blocks` without draining notes from
    /// earlier metadata entries when `blocks` is empty.
    fn meta_blocks_end_of_block(&mut self, blocks: &[Block]) -> Result<Doc> {
        self.enter()?;
        let mut out = empty();
        let mut result = Ok(());
        for (index, block) in blocks.iter().enumerate() {
            let previous = index.checked_sub(1).and_then(|i| blocks.get(i));
            let next = blocks.get(index + 1);
            match self.block_with_spacing(previous, block, next) {
                Ok(rendered) => out += rendered,
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
            match self.pending_notes_and_refs() {
                Ok(pending) if !pending.is_empty() => {
                    out = out.above_blank(pending) + blankline();
                }
                Ok(_) => {}
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        self.leave();
        result.map(|()| out)
    }

    /// Renders `MetaBlocks` under `--reference-location=section`, flushing
    /// waiting notes and references before any top-level heading in `blocks`.
    fn meta_blocks_end_of_section(&mut self, blocks: &[Block]) -> Result<Doc> {
        self.enter()?;
        let mut out = empty();
        let mut result = Ok(());
        for (index, block) in blocks.iter().enumerate() {
            if !self.in_section_flush && matches!(block, Block::Header(..)) {
                let saved = std::mem::replace(&mut self.in_section_flush, true);
                let flushed = self.pending_notes_and_refs();
                self.in_section_flush = saved;
                match flushed {
                    Ok(pending) if !pending.is_empty() => {
                        let pending = if out.is_empty() {
                            blankline() + pending
                        } else {
                            pending
                        };
                        out = out.above_blank(pending) + blankline();
                    }
                    Ok(_) => {}
                    Err(error) => {
                        result = Err(error);
                        break;
                    }
                }
            }
            let previous = index.checked_sub(1).and_then(|i| blocks.get(i));
            let next = blocks.get(index + 1);
            match self.block_with_spacing(previous, block, next) {
                Ok(rendered) => out += rendered,
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        self.leave();
        result.map(|()| out)
    }

    fn document(&mut self, blocks: &[Block], out: &mut impl Parts) -> Result<()> {
        let location = self.opts.reference_location;
        if location == ReferenceLocation::EndOfDocument {
            self.block_list_into(blocks, out)?;
        } else {
            self.enter()?;
            for (index, block) in blocks.iter().enumerate() {
                if index.is_multiple_of(128) {
                    self.check_deadline()?;
                }
                if location == ReferenceLocation::EndOfSection
                    && !self.in_section_flush
                    && matches!(block, Block::Header(..))
                {
                    let saved = std::mem::replace(&mut self.in_section_flush, true);
                    let pending = self.pending_notes_and_refs();
                    self.in_section_flush = saved;
                    let pending = pending?;
                    if !pending.is_empty() {
                        // With a table of contents, Pandoc starts the body with
                        // a blank line before the notes of the first section.
                        let lead = out.is_empty()
                            && self.opts.table_of_contents
                            && self.opts.template.is_some();
                        out.push_below_blank(if lead { blankline() + pending } else { pending });
                        out.push(blankline());
                    }
                }
                let previous = index.checked_sub(1).and_then(|i| blocks.get(i));
                let next = blocks.get(index + 1);
                out.push(self.block_with_spacing(previous, block, next)?);
                if location == ReferenceLocation::EndOfBlock {
                    let pending = self.pending_notes_and_refs()?;
                    if !pending.is_empty() {
                        out.push_below_blank(pending);
                        out.push(blankline());
                    }
                }
            }
            self.leave();
        }
        out.push_below_blank(self.pending_notes_and_refs()?);
        Ok(())
    }

    fn document_doc(&mut self, blocks: &[Block]) -> Result<Doc> {
        let mut out = empty();
        self.document(blocks, &mut out)?;
        Ok(out)
    }

    /// Renders the notes and references that wait for output.
    fn pending_notes_and_refs(&mut self) -> Result<Doc> {
        self.pending_notes_and_refs_with_outer(&[])
    }

    /// Renders waiting notes (resolving inner notes against `outer`) and
    /// waiting link references.
    fn pending_notes_and_refs_with_outer(&mut self, outer: &[(usize, &[Block])]) -> Result<Doc> {
        let mut notes_doc = empty();
        let first: Vec<PendingNote> = std::mem::take(&mut self.notes);
        self.note_generation(outer, first, &mut notes_doc)?;
        let refs = std::mem::take(&mut self.refs);
        self.pending_targets.clear();
        self.pending_target_index.clear();
        let mut refs_doc = empty();
        for reference in refs {
            refs_doc = refs_doc.above(self.reference_line(&reference));
        }
        if !refs_doc.is_empty() {
            refs_doc = nest(2, refs_doc);
            if self.opts.template.is_some() {
                refs_doc += blankline();
            }
        }
        Ok(notes_doc.above_blank(refs_doc))
    }

    /// Renders one generation of waiting notes, then the notes that they
    /// add. A note adds its inner notes to the end of the queue, so each
    /// generation follows the previous one, and the numbers stay in the
    /// order of Pandoc. An inner note takes its content from `outer`, the
    /// notes of the previous generation, without a copy, so the work is
    /// linear in the size of the notes. There is one recursion for each
    /// generation, and each generation is at least one level deeper.
    fn note_generation(
        &mut self,
        outer: &[(usize, &[Block])],
        notes: Vec<PendingNote>,
        out: &mut Doc,
    ) -> Result<()> {
        if notes.is_empty() {
            return Ok(());
        }
        let mut copies = Vec::new();
        let mut sources = Vec::with_capacity(notes.len());
        for PendingNote { body, state } in notes {
            sources.push(match body {
                NoteBody::Owned(blocks) => {
                    copies.push(blocks);
                    (None, state)
                }
                NoteBody::Inner(key) => (Some(key), state),
            });
        }
        let mut copy = copies.iter();
        let mut items = Vec::with_capacity(sources.len());
        for (key, state) in sources {
            let blocks = match key {
                None => copy.next().map(Vec::as_slice),
                Some(key) => outer.iter().rev().find(|(k, _)| *k == key).map(|(_, b)| *b),
            };
            let blocks = blocks.ok_or_else(|| Error::App(text_from("A waiting note is lost")))?;
            items.push((blocks, state));
        }
        let mut inner: Vec<(usize, &[Block])> = Vec::new();
        let mut next_keys = Vec::new();
        for (blocks, _) in &items {
            for (k, b) in outer_notes(blocks) {
                if !next_keys.contains(&k) {
                    next_keys.push(k);
                }
                inner.push((k, b));
            }
        }
        let saved_keys = std::mem::replace(&mut self.note_keys, next_keys);
        let mut result = Ok(());
        for (blocks, state) in &items {
            match self.note_item(&inner, blocks, state) {
                Ok(item) => *out = std::mem::take(out).above_blank(item),
                Err(error) => {
                    result = Err(error);
                    break;
                }
            }
        }
        self.note_keys = saved_keys;
        result?;
        let next = std::mem::take(&mut self.notes);
        self.note_generation(&inner, next, out)
    }

    /// Renders one note at the nesting depth and in the state of its position.
    fn note_item(
        &mut self,
        inner: &[(usize, &[Block])],
        blocks: &[Block],
        note: &NoteState,
    ) -> Result<Doc> {
        let depth = std::mem::replace(&mut self.depth, note.depth);
        let upper = std::mem::replace(&mut self.upper, note.upper);
        let breaks = std::mem::replace(&mut self.breaks_as_spaces, note.breaks_as_spaces);
        let rendered = if self.opts.reference_location == ReferenceLocation::EndOfSection
            && !self.in_section_flush
        {
            self.note_blocks_end_of_section(inner, blocks)
        } else {
            self.block_list(blocks)
        };
        self.depth = depth;
        self.upper = upper;
        self.breaks_as_spaces = breaks;
        let rendered = rendered?;
        Ok(self.wrap_note_item(blocks, note.number, rendered))
    }

    #[inline(never)]
    fn note_blocks_end_of_section(
        &mut self,
        inner: &[(usize, &[Block])],
        blocks: &[Block],
    ) -> Result<Doc> {
        self.enter()?;
        let mut out = empty();
        let mut res = Ok(());
        for (index, block) in blocks.iter().enumerate() {
            if !self.in_section_flush && matches!(block, Block::Header(..)) {
                let saved = std::mem::replace(&mut self.in_section_flush, true);
                let flushed = self.pending_notes_and_refs_with_outer(inner);
                self.in_section_flush = saved;
                match flushed {
                    Ok(pending) if !pending.is_empty() => {
                        let flushed = if out.is_empty() {
                            blankline() + pending
                        } else {
                            pending
                        };
                        out = out.above_blank(flushed) + blankline();
                    }
                    Ok(_) => {}
                    Err(e) => {
                        res = Err(e);
                        break;
                    }
                }
            }
            let previous = index.checked_sub(1).and_then(|i| blocks.get(i));
            let next = blocks.get(index + 1);
            match self.block_with_spacing(previous, block, next) {
                Ok(doc) => out += doc,
                Err(e) => {
                    res = Err(e);
                    break;
                }
            }
        }
        self.leave();
        res.map(|()| out)
    }

    #[inline(never)]
    fn wrap_note_item(&self, blocks: &[Block], number: usize, rendered: Doc) -> Doc {
        let starts_inline = matches!(blocks.first(), Some(Block::Para(_) | Block::Plain(_)));
        if self.has(Extension::Footnotes) || self.variant == Variant::Markua {
            let marker = format!("[^{}{number}]:", self.opts.identifier_prefix);
            let tab = crate::run_length(self.opts.tab_stop);
            if rendered.is_empty() {
                literal(marker) + cr()
            } else if starts_inline {
                let pad = tab.saturating_sub(marker.chars().count()).max(1);
                hang(tab, literal(marker) + literal(" ".repeat(pad)), rendered)
            } else {
                literal(marker) + cr() + nest(tab, rendered)
            }
        } else {
            let marker = format!("[{}{number}]", self.opts.identifier_prefix);
            let tab = crate::run_length(self.opts.tab_stop);
            let pad = tab.saturating_sub(marker.chars().count() + 2).max(1);
            if starts_inline {
                literal(marker) + literal(" ".repeat(pad)) + rendered
            } else {
                literal(marker) + cr() + rendered
            }
        }
    }

    fn reference_line(&self, reference: &LinkRef) -> Doc {
        let label = weavon_ast::join_text!("[", reference.label, "]:");
        // The destination goes to the next line only when the last line of the
        // label fills the line (the references have an indent of 2).
        let last_line = label.rsplit('\n').next().unwrap_or("");
        let full = line_width_for(self.opts, self.variant)
            .is_some_and(|width| 2 + weavon_layout::real_length(last_line) >= width);
        let url_str = url_text(&reference.target.url);
        let mut body = literal(url_str.clone());
        if !reference.target.title.is_empty() {
            body += space() + literal(weavon_ast::join_text!("\"", reference.target.title, "\""));
        }
        let mut line = if full {
            literal(label) + cr() + nest(2, body)
        } else if url_str.is_empty() && reference.target.title.is_empty() {
            literal(label)
        } else {
            literal(label) + literal(" ") + nest(2, body)
        };
        if !reference.attr.is_empty() {
            line += space() + self.attr_doc(&reference.attr);
        }
        line
    }
}

/// The longest run of one character that a size from the input or the
/// options can make (heading level, column width, tab stop). Larger values
/// are cut to this length, so that an absurd number cannot exhaust memory.
pub(crate) const MAX_RUN: usize = 100_000;

/// Converts a size from the input or the options to a run length.
pub(crate) fn run_length(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0).min(MAX_RUN)
}

/// A list of blocks or of inlines in a document tree.
#[derive(Clone, Copy)]
enum Level<'t> {
    Blocks(&'t [Block]),
    Inlines(&'t [Inline]),
}

/// A part directly below a list: a list, or a note with its content.
enum Child<'t> {
    Level(Level<'t>),
    Note(&'t Inline, &'t [Block]),
}

#[cfg(test)]
thread_local! {
    /// The number of lists that the walks of the notes visited on this thread.
    pub(crate) static NOTE_WALK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Gives each part directly below a list to `child`.
fn for_each_child<'t>(level: Level<'t>, mut child: impl FnMut(Child<'t>)) {
    #[cfg(test)]
    NOTE_WALK.with(|count| count.set(count.get() + 1));
    match level {
        Level::Blocks(list) => {
            for block in list {
                match block {
                    Block::Plain(inlines) | Block::Para(inlines) => {
                        child(Child::Level(Level::Inlines(inlines)));
                    }
                    Block::Header(b) => {
                        let (_, _, inlines) = &**b;
                        child(Child::Level(Level::Inlines(inlines)));
                    }
                    Block::LineBlock(lines) => {
                        for line in lines {
                            child(Child::Level(Level::Inlines(line)));
                        }
                    }
                    Block::BlockQuote(inner) => {
                        child(Child::Level(Level::Blocks(inner)));
                    }
                    Block::Div(b) => {
                        let (_, inner) = &**b;
                        child(Child::Level(Level::Blocks(inner)));
                    }
                    Block::BulletList(items) => {
                        for item in items {
                            child(Child::Level(Level::Blocks(item)));
                        }
                    }
                    Block::OrderedList(b) => {
                        let (_, items) = &**b;
                        for item in items {
                            child(Child::Level(Level::Blocks(item)));
                        }
                    }
                    Block::DefinitionList(items) => {
                        for (term, definitions) in items {
                            child(Child::Level(Level::Inlines(term)));
                            for definition in definitions {
                                child(Child::Level(Level::Blocks(definition)));
                            }
                        }
                    }
                    Block::Figure(b) => {
                        let (_, caption, inner) = &**b;
                        child(Child::Level(Level::Blocks(&caption.long)));
                        if let Some(short) = &caption.short {
                            child(Child::Level(Level::Inlines(short)));
                        }
                        child(Child::Level(Level::Blocks(inner)));
                    }
                    Block::Table(table) => {
                        child(Child::Level(Level::Blocks(&table.caption.long)));
                        if let Some(short) = &table.caption.short {
                            child(Child::Level(Level::Inlines(short)));
                        }
                        let rows = table
                            .head
                            .rows
                            .iter()
                            .chain(
                                table
                                    .bodies
                                    .iter()
                                    .flat_map(|b| b.head.iter().chain(&b.body)),
                            )
                            .chain(&table.foot.rows);
                        for cell in rows.flat_map(|row| &row.cells) {
                            child(Child::Level(Level::Blocks(&cell.content)));
                        }
                    }
                    Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
                }
            }
        }
        Level::Inlines(list) => {
            for inline in list {
                match inline {
                    Inline::Emph(inner)
                    | Inline::Underline(inner)
                    | Inline::Strong(inner)
                    | Inline::Strikeout(inner)
                    | Inline::Superscript(inner)
                    | Inline::Subscript(inner)
                    | Inline::SmallCaps(inner)
                    | Inline::Quoted(_, inner) => child(Child::Level(Level::Inlines(inner))),
                    Inline::Span(b) => {
                        let (_, inner) = &**b;
                        child(Child::Level(Level::Inlines(inner)))
                    }
                    Inline::Link(b) | Inline::Image(b) => {
                        let (_, inner, _) = &**b;
                        child(Child::Level(Level::Inlines(inner)))
                    }
                    Inline::Cite(b) => {
                        let (citations, inner) = &**b;
                        child(Child::Level(Level::Inlines(inner)));
                        for citation in citations {
                            child(Child::Level(Level::Inlines(&citation.prefix)));
                            child(Child::Level(Level::Inlines(&citation.suffix)));
                        }
                    }
                    Inline::Note(inner) => child(Child::Note(inline, inner)),
                    Inline::Str(_)
                    | Inline::Space
                    | Inline::SoftBreak
                    | Inline::LineBreak
                    | Inline::Code(..)
                    | Inline::Math(..)
                    | Inline::RawInline(..) => {}
                }
            }
        }
    }
}

/// Returns `true` when the blocks hold more than `limit` levels of nested
/// lists. The walk uses no recursion, so that a deep tree cannot overflow
/// the stack before the writer copies it.
pub(crate) fn deeper_than(blocks: &[Block], limit: usize) -> bool {
    let mut stack = vec![(Level::Blocks(blocks), 1)];
    while let Some((level, depth)) = stack.pop() {
        if depth > limit {
            return true;
        }
        for_each_child(level, |child| {
            let list = match child {
                Child::Level(list) => list,
                Child::Note(_, inner) => Level::Blocks(inner),
            };
            stack.push((list, depth + 1));
        });
    }
    false
}

/// Returns the notes in the blocks that no other note holds, by the
/// address of the note element, with their content. The walk uses no
/// recursion and does not go into the notes.
fn outer_notes(blocks: &[Block]) -> impl Iterator<Item = (usize, &[Block])> {
    let mut stack = vec![Level::Blocks(blocks)];
    let mut notes = Vec::new();
    while let Some(level) = stack.pop() {
        for_each_child(level, |child| match child {
            Child::Level(list) => stack.push(list),
            Child::Note(note, inner) => notes.push((note_key(note), inner)),
        });
    }
    notes.into_iter()
}

/// The key of a note element in [`W::note_keys`]: its address.
pub(crate) fn note_key(note: &Inline) -> usize {
    std::ptr::from_ref(note).addr()
}

/// The error for a document that is deeper than the nesting limit.
pub(crate) fn depth_error() -> Error {
    Error::App(text_from(
        "The document is nested too deeply for the Markdown writer",
    ))
}

/// The error for a table with more grid positions than the table-cell limit.
pub(crate) fn table_size_error() -> Error {
    Error::App(text_from(
        "A table has more cells than the Markdown writer allows",
    ))
}

/// Writes a URL for a link destination.
pub(crate) fn url_text(url: &str) -> Text {
    if url.contains(crate::inlines::is_haskell_space) {
        weavon_ast::join_text!("<", url, ">").into_text()
    } else {
        text_from(url)
    }
}
