//! The conversion of a document tree to HTML.

use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{
    Attr, Block, Caption, Format, Inline, ListAttributes, ListNumberStyle, MathType, Pandoc,
    QuoteType, Target,
};
use weavon_core::shared::IntoText as _;
use weavon_core::{
    Context, Error, Extension, HighlightMethod, HtmlMathMethod, LogMessage, ObfuscationMethod,
    ReferenceLocation, Result, Text, WrapOption, WriterOptions,
};

use std::borrow::{Borrow, Cow};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::attributes::{html4_keeps_heading_attribute, moves_to_section};
use crate::shared::is_html5_attribute;
use crate::slides::{self, SlideFormat, Slides};
use crate::standalone::{TocEntry, without_links_and_notes};
use crate::{EpubChapter, Version};
use weavon_html_core::with_text_presentation;
use weavon_layout::{Doc, Sink, Tape};

use crate::shared::{Dimension, escape_attribute, escape_text_borrowed};
use weavon_core::shared::{stringify, stringify_blocks};
use weavon_html_core::{escape_attribute_borrowed, write_attr_name, write_words};

mod blocks;
mod inlines;
mod notes;
mod sections;
mod slide_render;

use blocks::{
    csl_styles, is_csl_block_class, is_csl_style_class, min_heading_level, never_a_section,
};
#[cfg(test)]
pub(crate) use inlines::MATH_ENVIRONMENTS;
use inlines::{obfuscate, starts_math_environment};
use sections::{
    DivPart, LooseSection, SectionCounters, SectionNumber, div_part, holds_a_section_div,
};

/// Renders a document: through the template of the options, or as an HTML
/// fragment without a final newline when the options have no template.
#[cfg(test)]
pub(crate) fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    version: Version,
) -> Result<Text> {
    write_with_slides(doc, options, context, version, None)
}

pub(crate) fn write_with_slides(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    version: Version,
    format: Option<SlideFormat>,
) -> Result<Text> {
    let min_level = if options.number_sections {
        min_heading_level(&doc.blocks)
    } else {
        None
    };
    let mut writer = Html::new(options, version, context, min_level.unwrap_or(1));
    if writer.native {
        writer.taken_note_ids = Some(footnote_like_ids(&doc.blocks));
    }
    let slides = format.map(|format| Slides {
        format,
        level: options
            .slide_level
            .unwrap_or_else(|| weavon_core::shared::sections::slide_level(&doc.blocks)),
    });
    writer.slides = slides;
    writer.registry = weavon_highlight::load_registry(options)?;
    let mut template_context = match options.template {
        Some(_) => Some(writer.meta_context(&doc.meta)?),
        None => None,
    };
    let width = match options.wrap_text {
        WrapOption::WrapAuto => usize::try_from(options.columns).ok(),
        WrapOption::WrapNone | WrapOption::WrapPreserve => None,
    };
    writer.out = if options.template.is_some() {
        Sink::recorder()
    } else {
        output_sink(width, context)
    };
    writer.out.reserve(doc.blocks.len().saturating_mul(256));
    if let Some(slides) = slides {
        let untitled = Block::header(
            slides.level,
            Attr::default(),
            vec![Inline::Str("\0".into_text())],
        );
        let blocks = slides.prepare(&doc.blocks, &untitled, writer.max_depth)?;
        if options.number_sections && blocks.iter().any(|block| std::ptr::eq(*block, &untitled)) {
            writer.min_level = min_level.map_or(slides.level, |level| level.min(slides.level));
        }
        writer.section_units(&blocks, None, 0, "\n", &[])?;
    } else {
        writer.section_blocks(&doc.blocks, 0)?;
    }
    // The notes that no section has taken go at the end of the document. A
    // section that does not write its notes drops them (`flush_leaf_section_notes`).
    writer.end_notes(ReferenceLocation::EndOfDocument, &[])?;
    let out = std::mem::replace(&mut writer.out, Sink::recorder());
    let mut out = match (&options.template, template_context.as_mut()) {
        (Some(template), Some(fields)) => {
            writer.add_writer_fields(fields, doc, context)?;
            writer.add_slide_fields(fields, context)?;
            if writer.wrote_highlighting
                && let Some(style) = &options.highlight_style
            {
                let css = weavon_highlight::style_css(&crate::highlight::load_style(
                    style,
                    options.highlight_theme.as_ref(),
                    context,
                )?);
                fields
                    .0
                    .entry("highlighting-css".to_owned())
                    .or_insert(weavon_templates::Val::text(css));
            }
            context.render_template_body(
                template,
                std::mem::take(fields),
                out.into_tape(),
                width,
            )?
        }
        _ => {
            let mut out = finish_output(out, width, context)?;
            if slides.is_none() {
                out.truncate(out.trim_end_matches('\n').len());
            }
            out.into_string()
        }
    };
    for warning in writer.warnings.take() {
        context.report(warning);
    }
    if options.prefer_ascii {
        // Pandoc measures line widths before it writes character references.
        out = ascii_references(&out);
    }
    #[cfg(test)]
    if options.template.is_none() && context.deadline().is_none() && !is_forcing_live_sink() {
        let mut live_ctx = Context::pure().with_compat(context.compat_mode());
        live_ctx.set_conversion_limits(context.conversion_limits());
        let live = with_forced_live_sink(|| {
            write_with_slides(doc, options, &mut live_ctx, version, format)
        })?;
        assert_eq!(
            live.as_str(),
            out.as_str(),
            "live HTML emission differed from recorded layout"
        );
    }
    Ok(out.into())
}

/// Renders blocks as an HTML fragment without a final newline, as `write`
/// does for a document of these blocks with no template.
pub(crate) fn write_blocks(
    blocks: &[Block],
    options: &WriterOptions,
    context: &mut Context,
    version: Version,
) -> Result<Text> {
    render_fragment(blocks, options, context, version).map(|(body, _)| body)
}

pub(crate) fn write_epub_chapter(
    blocks: &[Block],
    options: &WriterOptions,
    context: &mut Context,
    version: Version,
) -> Result<EpubChapter> {
    let (body, highlighted) = render_fragment(blocks, options, context, version)?;
    let highlighting_css = match &options.highlight_style {
        Some(style) if highlighted => Some(Text::from(weavon_highlight::style_css(
            &crate::highlight::load_style(style, options.highlight_theme.as_ref(), context)?,
        ))),
        _ => None,
    };
    let mut chapter = EpubChapter {
        highlighting_css,
        ..EpubChapter::default()
    };
    let mut rest = body.as_str();
    while let Some((_, after_open)) = rest.split_once('<') {
        if let Some(comment) = after_open.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, tail)| tail);
            continue;
        }
        let end = after_open.find(|c: char| c == '>' || c.is_ascii_whitespace() || c == '/');
        let Some(end) = end else { break };
        weavon_ast::match_name! { &after_open[..end],
            "math" => chapter.has_math = true,
            "svg" => chapter.has_svg = true,
            "script" => chapter.has_script = true,
            _ => {}
        }
        let Some((_, tail)) = after_open.split_once('>') else {
            break;
        };
        rest = tail;
    }
    chapter.body = body;
    Ok(chapter)
}

/// Returns the identifiers in `blocks` that a notes section can take:
/// `footnotes` and the identifiers that start with it. A heading with the
/// text "Footnotes" has the identifier `footnotes`.
fn footnote_like_ids(blocks: &[Block]) -> Vec<Text> {
    struct Taken(Vec<Text>);
    impl Taken {
        fn take(&mut self, attr: &Attr) {
            if attr.id.starts_with("footnotes") {
                self.0.push(attr.id.clone());
            }
        }
    }
    impl weavon_ast::walk::Visitor for Taken {
        fn block(&mut self, block: &Block) {
            match block {
                Block::CodeBlock(b) => self.take(&b.0),
                Block::Header(b) => self.take(&b.1),
                Block::Table(table) => self.take(&table.attr),
                Block::Figure(b) => self.take(&b.0),
                Block::Div(b) => self.take(&b.0),
                _ => {}
            }
        }
        fn inline(&mut self, inline: &Inline) {
            match inline {
                Inline::Code(b) => self.take(&b.0),
                Inline::Link(b) | Inline::Image(b) => self.take(&b.0),
                Inline::Span(b) => self.take(&b.0),
                _ => {}
            }
        }
    }
    let mut taken = Taken(Vec::new());
    for block in blocks {
        weavon_ast::walk::query(block, &mut taken);
    }
    taken.0
}

fn render_fragment(
    blocks: &[Block],
    options: &WriterOptions,
    context: &mut Context,
    version: Version,
) -> Result<(Text, bool)> {
    let mut writer = Html::new(
        options,
        version,
        context,
        if options.number_sections {
            min_heading_level(blocks).unwrap_or(1)
        } else {
            1
        },
    );
    writer.registry = weavon_highlight::load_registry(options)?;
    if writer.native {
        writer.taken_note_ids = Some(footnote_like_ids(blocks));
    }
    let width = match options.wrap_text {
        WrapOption::WrapAuto if !writer.epub() => usize::try_from(options.columns).ok(),
        _ => None,
    };
    writer.out = output_sink(width, context);
    writer.out.reserve(blocks.len().saturating_mul(64));
    writer.section_blocks(blocks, 0)?;
    writer.end_notes(ReferenceLocation::EndOfDocument, &[])?;
    let out = std::mem::replace(&mut writer.out, Sink::recorder());
    let mut out = finish_output(out, width, context)?;
    out.truncate(out.trim_end_matches('\n').len());
    for warning in writer.warnings.take() {
        context.report(warning);
    }
    if options.prefer_ascii {
        out = weavon_ast::Text::from(ascii_references(&out));
    }
    #[cfg(test)]
    if context.deadline().is_none() && !is_forcing_live_sink() {
        let mut live_ctx = Context::pure().with_compat(context.compat_mode());
        live_ctx.set_conversion_limits(context.conversion_limits());
        let (live, live_hl) =
            with_forced_live_sink(|| render_fragment(blocks, options, &mut live_ctx, version))?;
        assert_eq!(
            live.as_str(),
            out.as_str(),
            "live HTML fragment emission differed from recorded layout"
        );
        assert_eq!(live_hl, writer.wrote_highlighting);
    }
    Ok((out, writer.wrote_highlighting))
}

#[cfg(test)]
thread_local! {
    static FORCE_LIVE_SINK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn is_forcing_live_sink() -> bool {
    FORCE_LIVE_SINK.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn with_forced_live_sink<T>(f: impl FnOnce() -> T) -> T {
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            FORCE_LIVE_SINK.with(|flag| flag.set(self.0));
        }
    }
    let prev = FORCE_LIVE_SINK.with(|flag| flag.replace(true));
    let _guard = Guard(prev);
    f()
}

/// Returns the sink of a fragment. The sink lays the text out at `width` as
/// the writer writes it, and stops at the output limit, at a cancel, or at
/// the deadline of the context. A test build records the text unless `FORCE_LIVE_SINK` is active,
/// so that `finish_output` compares recorded layout against `Doc` while the
/// caller also checks live `try_fast_line` emission byte-for-byte.
fn output_sink(width: Option<usize>, context: &Context) -> Sink {
    #[cfg(test)]
    if !is_forcing_live_sink() {
        return Sink::recorder();
    }
    let limit = usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX);
    Sink::with_stop(width, limit, context.layout_stop())
}

/// Ends the layout of a fragment from `output_sink`.
fn finish_output(out: Sink, width: Option<usize>, context: &Context) -> Result<Text> {
    let limit = usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX);
    let text = if out.is_recorder() {
        let tape = out.into_tape();
        let text = tape.render_limited_with_stop(width, limit, context.layout_stop());
        #[cfg(test)]
        check_layout(&tape, &text, width, limit, context);
        text
    } else {
        out.finish()
    };
    context.check_deadline()?;
    text.map(Text::from)
        .ok_or_else(|| Error::App("The HTML output exceeds the output limit.".into_text()))
}

/// The differential check of the test builds: the streaming sink and the
/// layout of the document give the same bytes.
#[cfg(test)]
fn check_layout(
    tape: &Tape,
    text: &Option<String>,
    width: Option<usize>,
    limit: usize,
    context: &Context,
) {
    let mut live = Sink::with_stop(width, limit, context.layout_stop());
    live.append(tape);
    assert_eq!(&live.finish(), text, "the streaming layout differs");
    let doc = weavon_layout::tape_to_doc(tape);
    assert_eq!(
        &doc.render_limited_with_stop(width, limit, context.layout_stop()),
        text,
        "the streaming layout differs from the layout of the document"
    );
}

/// An attribute list in output order.
pub(crate) type Attrs = Vec<(String, String)>;

/// The state of one conversion.
pub(crate) struct Html<'a> {
    pub(crate) options: &'a WriterOptions,
    pub(crate) version: Version,
    pub(crate) max_depth: usize,
    /// The largest number of grid positions that one table can have.
    pub(crate) max_table_cells: usize,
    pub(crate) deadline: Option<Instant>,
    cancel: Option<weavon_core::CancelToken>,
    pub(crate) slides: Option<Slides>,
    /// Number of title sections that enclose the current Reveal.js section.
    slide_group_depth: usize,
    /// Incremental flags of enclosing divisions and list-only quotes.
    incremental_flags: Vec<bool>,
    /// The output: a layout sink, or a recorder for a template.
    pub(crate) out: Sink,
    /// The number and the recorded content of each note, in order. The notes
    /// from `pending_from` on are not yet in the output.
    notes: Vec<(usize, Tape)>,
    pending_from: usize,
    /// The counters of the numbered section levels. They start at the offsets.
    section_numbers: SectionCounters,
    /// The number of notes that are in the output already or dropped.
    flushed: usize,
    /// The number of notes sections in the output.
    note_groups: usize,
    /// The number of blocks around the blocks that the writer renders now.
    /// A section, a div with the class `section`, and the block of a wrapper
    /// div do not count. Pandoc writes the notes for
    /// `--reference-location=block` after each block at level 0, and after a
    /// section at level 1.
    block_level: usize,
    /// `true` inside a div with the class `csl-entry`: Pandoc writes each
    /// paragraph in it, also in a note, as plain text.
    plain_paragraphs: bool,
    trailing: Attrs,
    /// `true` when lists get the class `incremental`: with `--incremental`,
    /// or inside a div with the class `incremental`. A div with the class
    /// `nonincremental` and not `incremental` turns it off.
    incremental: bool,
    /// `true` inside a link: Pandoc writes an inner link as a span.
    in_link: bool,
    /// `true` inside a citation: HTML5 gives a link to a bibliography entry
    /// (`#ref-...`) the role `doc-biblioref`.
    in_cite: bool,
    /// `true` while text is written as character references for e-mail obfuscation.
    pub(crate) obfuscating: bool,
    /// The smallest heading level of the document. Section numbers count from it.
    min_level: i64,
    /// The warnings of the conversion, in order.
    pub(crate) warnings: RefCell<Vec<LogMessage>>,
    /// The leading heading level of each div that `leading_heading_level` has
    /// walked, by address. The key is valid because the writer reads only the
    /// blocks of the input document, which lives for the whole conversion.
    /// Without it, a chain of divs with a div first takes time that grows with
    /// the square of the depth.
    leading_levels: RefCell<HashMap<*const Block, Option<i64>>>,
    /// The headings of the section path, for the table of contents. The
    /// writer collects them only for a template with `--toc`.
    pub(crate) toc_entries: Vec<TocEntry>,
    pub(crate) writing_toc: bool,
    /// The indexes in `toc_entries` of the sections that the writer renders now.
    toc_open: Vec<usize>,
    /// `true` inside a div that is not a section and holds more than one
    /// block: Pandoc lists no heading of its content in the table of contents.
    toc_hidden: bool,
    /// `true` when the output has a `q` element (the template variable `quotes`).
    pub(crate) wrote_q_tags: bool,
    /// `true` when the document has math (the template variable `math`).
    pub(crate) wrote_math: bool,
    pub(crate) wrote_bibliography: bool,
    /// The syntax definitions when the options add files to the embedded
    /// definitions.
    pub(crate) registry: Option<weavon_highlight::Registry>,
    /// The number of code blocks without an identifier so far. A
    /// highlighted block without an identifier gets the identifier `cbN`.
    code_blocks: usize,
    /// `true` when the output has highlighted code (the template variable
    /// `highlighting-css`).
    pub(crate) wrote_highlighting: bool,
    /// `true` in native mode: the writer renders callouts and tracked
    /// changes with their own elements. Compat mode keeps the Pandoc output.
    pub(crate) native: bool,
    /// In native mode, the identifiers that a notes section must not take:
    /// those of the document and those of the notes sections so far. Compat
    /// mode has `None` and keeps the Pandoc identifiers.
    taken_note_ids: Option<Vec<Text>>,
    /// Reusable buffer for MathML serialization across formulas.
    pub(crate) math_buf: String,
    /// Reusable buffer for highlighted code HTML across code blocks.
    pub(crate) code_buf: String,
    /// Reusable tokenizer session for the embedded syntax registry.
    pub(crate) highlight_session: Option<weavon_highlight::SliceSession<'static>>,
    /// One-entry cache for single-class embedded syntax lookups.
    pub(crate) last_highlight_syntax: Option<(Text, Option<&'static weavon_highlight::Syntax>)>,
}

impl<'a> Html<'a> {
    pub(crate) fn new(
        options: &'a WriterOptions,
        version: Version,
        context: &Context,
        min_level: i64,
    ) -> Html<'a> {
        Html {
            options,
            version,
            max_depth: context.limits.max_nesting_depth,
            max_table_cells: context.limits.max_table_cells,
            deadline: context.deadline(),
            cancel: context.cancel_token().cloned(),
            slides: None,
            slide_group_depth: 0,
            incremental_flags: Vec::new(),
            out: Sink::recorder(),
            notes: Vec::new(),
            pending_from: 0,
            section_numbers: SectionCounters::new(
                if matches!(version, Version::Epub2 | Version::Epub3) {
                    &[]
                } else {
                    &options.number_offset
                },
                usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX),
            ),
            flushed: 0,
            note_groups: 0,
            block_level: 0,
            plain_paragraphs: false,
            trailing: Attrs::new(),
            incremental: options.incremental,
            in_link: false,
            in_cite: false,
            obfuscating: false,
            min_level,
            warnings: RefCell::new(Vec::new()),
            leading_levels: RefCell::new(HashMap::new()),
            toc_entries: Vec::new(),
            writing_toc: false,
            toc_hidden: false,
            toc_open: Vec::new(),
            wrote_q_tags: false,
            wrote_math: false,
            wrote_bibliography: false,
            registry: None,
            code_blocks: 0,
            wrote_highlighting: false,
            native: options.native_features,
            taken_note_ids: None,
            math_buf: String::new(),
            code_buf: String::new(),
            highlight_session: None,
            last_highlight_syntax: None,
        }
    }
}

impl Html<'_> {
    pub(crate) fn epub(&self) -> bool {
        matches!(self.version, Version::Epub2 | Version::Epub3)
    }

    fn section_divs(&self) -> bool {
        self.epub() || self.options.section_divs
    }

    fn reference_location(&self) -> ReferenceLocation {
        if self.epub() {
            ReferenceLocation::EndOfDocument
        } else {
            self.options.reference_location
        }
    }

    pub(crate) fn html5(&self) -> bool {
        matches!(self.version, Version::Html5 | Version::Epub3)
    }

    pub(crate) fn check_deadline(&self) -> Result<()> {
        if self
            .cancel
            .as_ref()
            .is_some_and(weavon_core::CancelToken::is_cancelled)
        {
            return Err(Error::Cancelled);
        }
        Context::check_deadline_at(self.deadline)
    }

    /// Returns the next depth, or an error when the document is too deep.
    pub(crate) fn enter(&self, depth: usize) -> Result<usize> {
        if depth >= self.max_depth {
            return Err(Error::App(weavon_core::shared::text_from(
                "The document is nested too deeply for the HTML writer.",
            )));
        }
        Ok(depth + 1)
    }

    /// Returns the attributes of an element: the identifier, the classes and
    /// the key-value pairs.
    pub(crate) fn attrs(&self, attr: &Attr) -> Attrs {
        if attr.is_empty() {
            return Attrs::new();
        }
        let mut out = Attrs::new();
        if !attr.id.is_empty() {
            out.push(("id".into(), self.prefixed(&attr.id)));
        }
        match attr.classes.as_slice() {
            [] => {}
            [single] => {
                if !single.is_empty() {
                    out.push(("class".into(), single.to_string()));
                }
            }
            many => {
                let classes = unique_classes(many);
                if !classes.is_empty() {
                    out.push(("class".into(), classes.join(" ")));
                }
            }
        }
        match attr.attributes.as_slice() {
            [] => {}
            [(key, value)] => {
                if !key.is_empty()
                    && !(self.version == Version::Epub2
                        && matches!(key.as_str(), "number" | "epub:type"))
                {
                    out.push((self.attribute_name(key), value.to_string()));
                }
            }
            many => out.extend(self.key_values(many)),
        }
        out
    }

    /// Returns the key-value pairs as attributes. Pandoc leaves out a pair
    /// with an empty key, and keeps the first pair of each key with a warning
    /// for each later pair.
    pub(crate) fn key_values(&self, pairs: &[(Text, Text)]) -> Attrs {
        if pairs.is_empty() {
            return Attrs::new();
        }
        let mut seen = Seen::default();
        let mut out = Attrs::with_capacity(pairs.len());
        for (key, value) in pairs {
            if key.is_empty()
                || (self.version == Version::Epub2
                    && matches!(key.as_str(), "number" | "epub:type"))
            {
                continue;
            }
            if !seen.insert(key.as_str()) {
                self.warnings
                    .write_ref()
                    .push(LogMessage::DuplicateAttribute(key.clone(), value.clone()));
                continue;
            }
            out.push((self.attribute_name(key), value.to_string()));
        }
        out
    }

    fn attribute_name(&self, key: &str) -> String {
        if self.html5()
            && !is_html5_attribute(key)
            && !(self.version == Version::Epub3 && key == "epub:type")
        {
            weavon_ast::join_text!("data-", key)
        } else {
            key.to_owned()
        }
    }

    /// Returns the prefixed identifier for this format.
    pub(crate) fn prefixed(&self, id: &str) -> String {
        crate::prefixed_id(
            &self.options.identifier_prefix,
            id,
            !self.html5() || self.epub(),
        )
    }

    /// Returns the `href` of a link to an identifier in this document.
    pub(crate) fn fragment_href(&self, id: &str) -> String {
        if self.revealjs() {
            weavon_ast::join_text!("#/", id)
        } else {
            self.url(&weavon_ast::join_text!("#", self.prefixed(id)))
        }
    }

    /// Records what `write` writes and returns the recording.
    pub(crate) fn record(&mut self, write: impl FnOnce(&mut Self) -> Result<()>) -> Result<Tape> {
        #[cfg(test)]
        RECORD_CALLS.with(|c| c.set(c.get() + 1));
        let trailing = std::mem::take(&mut self.trailing);
        self.out.begin();
        let result = write(self);
        let tape = self.out.end();
        self.trailing = trailing;
        result.map(|()| tape)
    }

    /// Records what `write` writes into a pre-sized tape when no pooled tape is available.
    pub(crate) fn record_sized(
        &mut self,
        events: usize,
        text: usize,
        write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<Tape> {
        #[cfg(test)]
        RECORD_CALLS.with(|c| c.set(c.get() + 1));
        let trailing = std::mem::take(&mut self.trailing);
        self.out.begin_with_capacity(events, text);
        let result = write(self);
        let tape = self.out.end();
        self.trailing = trailing;
        result.map(|()| tape)
    }

    /// Records what `write` writes as a document, for a template.
    pub(crate) fn record_doc(
        &mut self,
        write: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<Doc> {
        let tape = self.record(write)?;
        let doc = weavon_layout::tape_to_doc(&tape);
        self.out.recycle(tape);
        Ok(doc)
    }

    /// Writes a recording and keeps its memory for a later recording.
    pub(crate) fn emit(&mut self, tape: Tape) {
        self.out.append(&tape);
        self.out.recycle(tape);
    }

    /// Computes a value with the warnings of the computation kept back, so
    /// that the caller can report them later with `report_later`.
    pub(crate) fn warn_later<T>(&self, compute: impl FnOnce(&Self) -> T) -> (T, Vec<LogMessage>) {
        let mark = self.warnings.read_ref().len();
        let value = compute(self);
        let later = self.warnings.write_ref().split_from(mark);
        (value, later)
    }

    /// Reports the warnings that `warn_later` kept back.
    pub(crate) fn report_later(&self, later: Vec<LogMessage>) {
        if !later.is_empty() {
            self.warnings.write_ref().extend(later);
        }
    }

    /// Writes the start tag of an element with no attributes.
    pub(crate) fn open_empty(&mut self, name: &str) {
        if self.trailing.is_empty() {
            weavon_html_core::write_open_empty(&mut self.out, name);
        } else {
            self.tag_owned(name, &[], "\">");
        }
    }

    /// Writes the start tag of an element with borrowed `(key, value)` pairs.
    pub(crate) fn open_str(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.tag_str(name, attrs, "\">");
    }

    /// Writes the start tag of an element: `<name attr="value">`.
    pub(crate) fn open(&mut self, name: &str, attrs: &[(String, String)]) {
        self.tag_owned(name, attrs, "\">");
    }

    /// Writes an empty element with borrowed `(key, value)` pairs: `<name attr="value" />`.
    pub(crate) fn void_str(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.tag_str(name, attrs, "\" />");
    }

    /// Writes an empty element: `<name attr="value" />`.
    pub(crate) fn void(&mut self, name: &str, attrs: &[(String, String)]) {
        self.tag_owned(name, attrs, "\" />");
    }

    fn tag_owned(&mut self, name: &str, attrs: &[(String, String)], suffix: &str) {
        if self.trailing.is_empty() {
            weavon_html_core::write_tag_attrs_owned(&mut self.out, name, attrs, suffix);
        } else {
            let mut all = attrs.to_vec();
            all.append(&mut self.trailing);
            weavon_html_core::write_tag_attrs_owned(&mut self.out, name, &all, suffix);
        }
    }

    fn tag_str(&mut self, name: &str, attrs: &[(&str, &str)], suffix: &str) {
        if self.trailing.is_empty() {
            weavon_html_core::write_tag_attrs_str(&mut self.out, name, attrs, suffix);
        } else {
            let attrs: Attrs = attrs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();
            self.tag_owned(name, &attrs, suffix);
        }
    }

    /// Writes inline content whose top-level elements take `attrs` after their
    /// own attributes, as Pandoc writes the plain content of a wrapper div.
    pub(crate) fn inlines_with(
        &mut self,
        inlines: &[Inline],
        depth: usize,
        attrs: &Attrs,
    ) -> Result<()> {
        if attrs.is_empty() {
            return self.inlines(inlines, depth);
        }
        for inline in inlines {
            self.trailing.clone_from(attrs);
            let result = self.inline(inline, depth);
            self.trailing.clear();
            result?;
        }
        Ok(())
    }

    fn tag_start(&mut self, name: &str, attrs: &[(String, String)]) {
        self.out.text_parts(&["<", name]);
        for (key, value) in attrs {
            self.out.space();
            let key = write_attr_name(&mut self.out, key);
            self.out
                .text_parts(&[key, "=\"", &escape_attribute_borrowed(value), "\""]);
        }
    }

    /// Writes the end tag of an element.
    pub(crate) fn close(&mut self, name: &str) {
        weavon_html_core::write_close(&mut self.out, name);
    }

    /// Writes an element with inline content.
    pub(crate) fn inline_element(
        &mut self,
        name: &str,
        attrs: &[(String, String)],
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.open(name, attrs);
        body(self)?;
        self.close(name);
        Ok(())
    }

    /// Writes an element with text content.
    pub(crate) fn text_element(&mut self, name: &str, attrs: &[(String, String)], text: &str) {
        self.open(name, attrs);
        self.out.text(text);
        self.close(name);
    }

    /// Writes an element with block content on its own lines.
    fn block_element(
        &mut self,
        name: &str,
        attrs: &[(String, String)],
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.open(name, attrs);
        self.out.newline();
        body(self)?;
        self.out.newline();
        self.close(name);
        Ok(())
    }

    /// Writes an element around a recording, on its own lines.
    fn block_element_of(&mut self, name: &str, attrs: &[(String, String)], body: Tape) {
        self.open(name, attrs);
        self.out.newline();
        self.emit(body);
        self.out.newline();
        self.close(name);
    }

    fn text(&mut self, text: &str) {
        if self.obfuscating {
            let text = obfuscate(&with_text_presentation(Cow::Borrowed(text)));
            self.out.text(&text);
            return;
        }
        let wraps = self.wraps();
        if weavon_html_core::write_text_fast(&mut self.out, text, wraps) {
            return;
        }
        let escaped = self.escape_borrowed(text);
        if wraps {
            write_words(&mut self.out, &escaped);
        } else {
            self.out.text(&escaped);
        }
    }

    /// Escapes text for inline code or titles without allocating when clean.
    pub(crate) fn escape_borrowed<'b>(&self, text: &'b str) -> Cow<'b, str> {
        with_text_presentation(escape_text_borrowed(text))
    }

    /// The TeX source for MathJax and KaTeX: escaped as an attribute value
    /// (also `"` and `'`), without arrow presentation selectors, and
    /// obfuscated in an e-mail link.
    fn quoted_text(&mut self, text: &str) {
        if self.obfuscating {
            self.out.text(&obfuscate(text));
            return;
        }
        let escaped = escape_attribute(text, false);
        if self.wraps() {
            write_words(&mut self.out, &escaped);
        } else {
            self.out.text(&escaped);
        }
    }

    /// Returns `true` for `--wrap=auto`, the mode with breakable spaces.
    pub(crate) fn wraps(&self) -> bool {
        self.options.wrap_text == WrapOption::WrapAuto
    }

    fn escape(&self, text: &str) -> String {
        self.escape_borrowed(text).into_owned()
    }
}

/// A set of names seen before. Each check is one hash set operation, so a
/// list of names takes linear time.
#[derive(Default)]
struct Seen<'a>(HashSet<&'a str>);

impl<'a> Seen<'a> {
    /// Adds a name and returns `true` when the set did not have it.
    fn insert(&mut self, name: &'a str) -> bool {
        #[cfg(test)]
        crate::table::steps::add(1);
        self.0.insert(name)
    }
}

/// Returns the classes without empty and repeated names, in order.
fn unique_classes(classes: &[Text]) -> Vec<Text> {
    let mut seen = Seen::default();
    classes
        .iter()
        .filter(|class| !class.is_empty() && seen.insert(class.as_str()))
        .cloned()
        .collect()
}

#[cfg(test)]
thread_local! {
    static RECORD_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_record_calls() -> usize {
    RECORD_CALLS.with(|c| c.replace(0))
}

/// Writes `next` on a new line, when `next` is not empty.
fn then_lines(out: &mut Sink, next: Tape) {
    if !next.is_empty() {
        out.cr();
        out.append(&next);
    }
    out.recycle(next);
}

/// Replaces each character outside ASCII with a hexadecimal character reference.
fn ascii_references(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    use std::fmt::Write as _;
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] < 0x80 {
            i += 1;
        } else {
            out.push_str(text.at(start..i));
            let ch = text.at(i..).chars().next().unwrap_or('\0');
            let _ = write!(out, "&#x{:X};", u32::from(ch));
            i += ch.len_utf8();
            start = i;
        }
    }
    out.push_str(text.at(start..));
    out
}

/// Writes the start of a tag whose attribute values are escaped already.
fn tag_start_escaped(out: &mut Sink, name: &str, attrs: &[(String, String)]) {
    out.text_parts(&["<", name]);
    for (key, value) in attrs {
        out.space();
        let key = write_attr_name(out, key);
        out.text_parts(&[key, "=\"", value, "\""]);
    }
}

#[cfg(test)]
mod media_element_tests;
#[cfg(test)]
mod note_id_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "option_tests.rs"]
mod option_tests;
