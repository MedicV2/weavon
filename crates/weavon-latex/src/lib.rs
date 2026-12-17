//! The LaTeX and Beamer writers of Weavon.
//!
//! The writer streams layout events directly into [`weavon_layout::Sink`],
//! rendering at the line width of the options without building an intermediate
//! document rope, as Pandoc does. With a template in the options, the writer
//! records into a [`weavon_layout::Tape`] and renders the template with the
//! context of `standalone.rs`.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![forbid(unsafe_code)]

mod beamer;
mod blocks;
mod highlight;
mod inlines;
mod lang;
#[cfg(test)]
mod option_tests;
pub mod shared;
mod sink;
mod standalone;
mod table;
#[cfg(test)]
mod wave9_tests;

use std::collections::HashSet;
use std::sync::Arc;

use weavon_ast::{Block, Inline, Pandoc, Text};
use weavon_core::{
    CiteMethod, Context, Diagnostic, Error, Extension, FormatId, LogMessage, MediaBag, Result,
    TemplateWriter, TopLevelDivision, WrapOption, Writer, WriterOptions,
};
use weavon_layout::Tape;

use crate::sink::LatexSink;

use weavon_latex_core::escape;

pub use escape::{StringContext, escape_uri, string_to_latex, to_label};

/// Returns the writer for `latex` or `beamer`.
pub fn writer(format: &str) -> Option<Writer> {
    match FormatId::from_name(format) {
        Some(FormatId::Latex) => Some(Writer::Text(Arc::new(TemplateWriter(write_latex)))),
        Some(FormatId::Beamer) => Some(Writer::Text(Arc::new(TemplateWriter(write_beamer)))),
        _ => None,
    }
}

/// Renders a document as LaTeX: a fragment, or the template of the options.
pub fn write_latex(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<Text> {
    write(doc, options, context, false)
}

/// Returns the inline layout for `-t latex`.
///
/// BibTeX and BibLaTeX writers can indent continuation lines by four spaces
/// before they render the layout.
pub fn inlines_to_doc(
    inlines: &[Inline],
    options: &WriterOptions,
    context: &mut Context,
) -> Result<weavon_layout::Doc> {
    let mut writer = LatexWriter::new(options, context.limits.max_nesting_depth, false)?;
    writer.native = context.compat_mode().is_native();
    if writer.native {
        writer.media = Some(std::mem::take(&mut context.media));
    }
    let result = writer.write_inlines(inlines);
    if let Some(media) = writer.media.take() {
        context.media = media;
    }
    let doc = result.map(|()| {
        let out = std::mem::replace(&mut writer.out, LatexSink::recorder());
        weavon_layout::tape_to_doc(&out.into_tape())
    });
    for warning in writer.warnings {
        context.report(warning);
    }
    for diagnostic in writer.diagnostics {
        context.emit_diagnostic(diagnostic);
    }
    doc
}

/// Renders a document as Beamer slides: a fragment, or the template of the options.
pub fn write_beamer(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<Text> {
    write(doc, options, context, true)
}

fn write(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
    beamer: bool,
) -> Result<Text> {
    let max_depth = context.limits.max_nesting_depth;
    // The class lookup below reads the variables, also for a fragment.
    standalone::check_variable_depth(&options.variables, max_depth)?;
    let mut writer = LatexWriter::new(options, max_depth, beamer)?;
    if options.cite_method == CiteMethod::Biblatex
        && let Some(lang) = doc
            .meta
            .get("lang")
            .map(weavon_core::shared::stringify_meta)
    {
        if weavon_citeproc::parse_lang(&lang).is_err() {
            writer.warnings.push(LogMessage::InvalidLang(lang));
        } else {
            writer.citation_lang = Some(lang.into_string());
        }
    }
    if options.variables.get("csquotes").is_none() {
        writer.csquotes = doc.meta.get("csquotes").is_some();
    }
    writer.chapter_class = standalone::has_chapters(
        standalone::document_class(&doc.meta, &options.variables).as_deref(),
    );
    writer.native = context.compat_mode().is_native();
    if writer.native {
        writer.media = Some(std::mem::take(&mut context.media));
    }
    let width = match options.wrap_text {
        WrapOption::WrapAuto => usize::try_from(options.columns).ok(),
        WrapOption::WrapNone | WrapOption::WrapPreserve => None,
    };
    let body_result = (|| -> Result<Option<weavon_templates::Context>> {
        // Pandoc converts the metadata before the body.
        let fields = match options.template {
            Some(_) => Some(writer.meta_context(&doc.meta)?),
            None => None,
        };
        writer.out = if options.template.is_some() || cfg!(test) {
            LatexSink::recorder()
        } else {
            LatexSink::new(width, usize::MAX)
        };
        if beamer {
            let blocks = body_blocks(&doc.blocks, options.cite_method);
            writer.out.reserve(blocks.len().saturating_mul(192));
            writer.write_slides(&blocks)?;
        } else if options.cite_method == CiteMethod::Citeproc {
            writer.out.reserve(doc.blocks.len().saturating_mul(192));
            writer.write_blocks(&doc.blocks)?;
        } else {
            let blocks = body_blocks(&doc.blocks, options.cite_method);
            writer.out.reserve(blocks.len().saturating_mul(192));
            writer.write_blocks_iter(blocks)?;
        }
        Ok(fields)
    })();
    if let Some(media) = writer.media.take() {
        context.media = media;
    }
    let mut fields = body_result?;
    let out = std::mem::replace(&mut writer.out, LatexSink::recorder());
    let text = match (&options.template, fields.as_mut()) {
        (Some(template), Some(fields)) => {
            let body = out.into_tape();
            writer.add_writer_fields(fields, doc, &body, context)?;
            context.render_template_body(template, std::mem::take(fields), body, width)?
        }
        _ => finish_fragment(out, width),
    };
    for warning in writer.warnings {
        context.report(warning);
    }
    for diagnostic in writer.diagnostics {
        context.emit_diagnostic(diagnostic);
    }
    Ok(text.into())
}

fn finish_fragment(out: LatexSink, width: Option<usize>) -> String {
    if out.is_recorder() {
        let tape = out.into_tape();
        let text = tape.render(width);
        #[cfg(test)]
        check_layout(&tape, &text, width);
        text
    } else {
        out.finish().unwrap_or_default()
    }
}

/// The differential check of the test builds: the live sink, the replay of
/// the tape and the document of `weavon_layout` give the same text.
#[cfg(test)]
fn check_layout(tape: &Tape, text: &str, width: Option<usize>) {
    let mut live = weavon_layout::Sink::new(width, usize::MAX);
    live.append(tape);
    assert_eq!(
        live.finish().as_deref(),
        Some(text),
        "the live layout differs"
    );
    assert_eq!(
        weavon_layout::tape_to_doc(tape).render(width),
        text,
        "the streaming layout differs from the layout of the document"
    );
}

/// The top-level blocks that the writer renders. With `natbib` or
/// `biblatex` the template places the bibliography: a top-level `refs` div
/// goes away, and so does a last level 1 heading, which titles the
/// bibliography.
fn body_blocks(blocks: &[Block], cite_method: CiteMethod) -> Vec<&Block> {
    let mut kept: Vec<&Block> = blocks.iter().collect();
    if cite_method == CiteMethod::Citeproc {
        return kept;
    }
    kept.retain(|block| !matches!(block, Block::Div(b) if b.0.id == "refs"));
    if matches!(kept.last(), Some(Block::Header(b)) if b.0 == 1) {
        kept.pop();
    }
    kept
}

/// The error for a document that is nested deeper than the limit.
pub(crate) fn too_deep() -> Error {
    Error::Parse(Text::from(
        "the document is nested too deeply for the LaTeX writer",
    ))
}

/// The state of one run of the writer.
pub(crate) struct LatexWriter<'a> {
    pub(crate) options: &'a WriterOptions,
    pub(crate) beamer: bool,
    pub(crate) smart: bool,
    pub(crate) csquotes: bool,
    /// The output sink: a streaming layout engine, or a recorder for templates.
    pub(crate) out: LatexSink,
    /// Reusable scratch buffer for escaping text without per-word heap allocations.
    pub(crate) escape_buf: String,
    /// Reusable scratch buffer for highlighted code blocks and inline code.
    pub(crate) highlight_buf: String,
    /// Whether the current `highlight_buf` contains only printable ASCII and `'\n'`.
    pub(crate) highlight_ascii: bool,
    /// Single-class cache for embedded syntax lookups (`class -> syntax`).
    pub(crate) last_embedded_syntax: Option<(Text, Option<&'static weavon_highlight::Syntax>)>,
    /// The language of the BibLaTeX page labels.
    citation_lang: Option<String>,
    pub(crate) max_depth: usize,
    pub(crate) depth: usize,
    /// `true` when the writer skips notes, images and spans with an
    /// identifier, for the text of a PDF bookmark.
    pub(crate) skip_invalid: bool,
    /// `true` when the writer skips notes, for a short caption.
    pub(crate) skip_notes: bool,
    /// Set when the writer meets a note, an image or a span with an identifier.
    pub(crate) saw_invalid: bool,
    /// Set when the writer meets a note.
    pub(crate) saw_note: bool,
    /// Set when the writer meets code, which makes a Beamer frame fragile.
    pub(crate) saw_code: bool,
    /// The texts of notes in notes, which follow the enclosing block.
    pub(crate) block_notes: Vec<(usize, Tape)>,
    /// `true` inside a footnote.
    pub(crate) in_note: bool,
    /// `true` inside a table or a minipage, where footnotes become marks.
    pub(crate) in_minipage: bool,
    /// `true` in the blocks of a figure, where a figure has no float.
    pub(crate) in_figure_body: bool,
    /// `true` directly inside the div with the identifier `refs`.
    pub(crate) in_references: bool,
    /// `true` in a cell of a table with no widths, where a line break gives
    /// a box of lines.
    pub(crate) box_lines: bool,
    /// `true` in an entry of the table of contents, where a link is a group.
    pub(crate) links_as_groups: bool,
    /// `true` while the head of a table is written a second time.
    pub(crate) repeated_head: bool,
    /// `true` inside a `minipage` environment of a table cell.
    pub(crate) in_minipage_env: bool,
    /// `true` inside a table cell, where display math is inline math.
    pub(crate) in_cell: bool,
    /// `true` when the document class has chapters, which makes the
    /// default top-level division the chapter.
    pub(crate) chapter_class: bool,
    /// The slide level of a Beamer document.
    pub(crate) slide_level: i64,
    /// `true` in the first block of the first definition of a definition
    /// list, where each list follows `\\hfill`.
    pub(crate) in_definition: bool,
    /// `true` inside a command of the `soul` package.
    pub(crate) in_soul: bool,
    /// `true` inside a heading.
    pub(crate) in_heading: bool,
    /// `true` inside the term of a definition list.
    pub(crate) in_term: bool,
    /// `true` inside a caption, where `\texttt` needs `\protect`.
    pub(crate) in_caption: bool,
    /// `true` inside the text of a citation of the citation filter, where a
    /// link to a bibliography entry is `\citeproc`.
    pub(crate) in_cite: bool,
    /// `true` inside a block quote.
    pub(crate) in_quote: bool,
    /// `true` at the start of a line, for `\strut` before a line break.
    pub(crate) empty_line: bool,
    /// The nesting level of ordered lists.
    pub(crate) enum_level: usize,
    /// `true` when lists show one item at a time (Beamer).
    pub(crate) incremental: bool,
    /// The footnote texts that wait for the end of a table.
    pub(crate) table_notes: Vec<(usize, Tape)>,
    /// Counter for unique `\pandocfootnotemark{n}` / `\pandocfootnotetext{n}` IDs.
    pub(crate) next_note_id: usize,
    /// The addresses of the emphasis commands that the writer searched for
    /// notes that split them.
    pub(crate) emphasis_seen: HashSet<usize>,
    /// The addresses of the emphasis commands that such a note splits.
    pub(crate) emphasis_split: HashSet<usize>,
    /// The syntax definitions when the options add files to the embedded
    /// definitions.
    pub(crate) registry: Option<weavon_highlight::Registry>,
    /// Reusable tokenizer session for the embedded syntax registry.
    pub(crate) highlight_session: Option<weavon_highlight::SliceSession<'static>>,
    /// The features that the output uses, for the template variables.
    pub(crate) usage: standalone::Usage,
    /// The warnings of the conversion, in order.
    pub(crate) warnings: Vec<LogMessage>,
    /// `true` when running in native mode (enables SVG-to-PNG MediaBag rasterization).
    pub(crate) native: bool,
    /// Borrowed/swapped document media bag during native LaTeX emission.
    pub(crate) media: Option<MediaBag>,
    /// Native structured diagnostics collected during writing.
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl<'a> LatexWriter<'a> {
    fn new(options: &'a WriterOptions, max_depth: usize, beamer: bool) -> Result<Self> {
        Ok(LatexWriter {
            options,
            beamer,
            smart: options.extensions.contains(Extension::Smart),
            csquotes: options
                .variables
                .get("csquotes")
                .is_some_and(standalone::csquotes_enabled),
            out: LatexSink::recorder(),
            escape_buf: String::new(),
            highlight_buf: String::new(),
            highlight_ascii: false,
            last_embedded_syntax: None,
            citation_lang: None,
            max_depth,
            depth: 0,
            skip_invalid: false,
            skip_notes: false,
            saw_invalid: false,
            saw_note: false,
            saw_code: false,
            block_notes: Vec::new(),
            in_note: false,
            in_minipage: false,
            in_figure_body: false,
            in_references: false,
            box_lines: false,
            links_as_groups: false,
            repeated_head: false,
            in_minipage_env: false,
            in_cell: false,
            in_soul: false,
            in_definition: false,
            chapter_class: false,
            slide_level: 0,
            in_heading: false,
            in_term: false,
            in_caption: false,
            in_cite: false,
            in_quote: false,
            empty_line: true,
            enum_level: 0,
            incremental: options.incremental,
            table_notes: Vec::new(),
            next_note_id: 0,
            emphasis_seen: HashSet::new(),
            emphasis_split: HashSet::new(),
            registry: weavon_highlight::load_registry(options)?,
            highlight_session: None,
            usage: standalone::Usage::default(),
            warnings: Vec::new(),
            native: false,
            media: None,
            diagnostics: Vec::new(),
        })
    }

    /// Records the output of `render` into a [`Tape`].
    pub(crate) fn record(&mut self, render: impl FnOnce(&mut Self) -> Result<()>) -> Result<Tape> {
        self.out.begin();
        let result = render(self);
        let tape = self.out.end();
        match result {
            Ok(()) => Ok(tape),
            Err(err) => {
                self.out.recycle(tape);
                Err(err)
            }
        }
    }

    /// Replays `tape` into `self.out` and returns it to the sink pool.
    pub(crate) fn emit(&mut self, tape: Tape) {
        self.out.append(&tape);
        self.out.recycle(tape);
    }

    /// Writes `\pandocfootnotetext{id}{...}` commands for deferred notes.
    pub(crate) fn write_footnote_texts(&mut self, notes: Vec<(usize, Tape)>) {
        for (index, (id, note)) in notes.into_iter().enumerate() {
            if index > 0 {
                self.out.cr();
            }
            self.out.text(&format!("\\pandocfootnotetext{{{id}}}{{"));
            self.emit(note);
            self.out.text("}");
        }
    }

    /// Enters one nesting level. Fails when the document is too deep.
    pub(crate) fn enter(&mut self) -> Result<()> {
        self.enter_levels(1)
    }

    /// Enters `levels` nesting levels at one time, for an element that
    /// needs much stack space.
    pub(crate) fn enter_levels(&mut self, levels: usize) -> Result<()> {
        self.depth = self.depth.saturating_add(levels);
        if self.depth > self.max_depth {
            return Err(too_deep());
        }
        Ok(())
    }

    /// Leaves one nesting level.
    pub(crate) fn leave(&mut self) {
        self.leave_levels(1);
    }

    /// Leaves `levels` nesting levels.
    pub(crate) fn leave_levels(&mut self, levels: usize) {
        self.depth = self.depth.saturating_sub(levels);
    }

    pub(crate) fn escape(&self, context: StringContext, text: &str) -> String {
        escape::escape_string(context, text, self.smart, self.options.prefer_ascii)
    }

    /// Escapes `text` into the reusable scratch buffer and emits it to `self.out`.
    #[inline]
    pub(crate) fn write_escaped_text(&mut self, context: StringContext, text: &str) {
        self.escape_buf.clear();
        escape::escape_into(
            context,
            text,
            self.smart,
            self.options.prefer_ascii,
            &mut self.escape_buf,
        );
        if self.escape_buf.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            self.out.text_sized(&self.escape_buf, self.escape_buf.len());
        } else {
            self.out.text(&self.escape_buf);
        }
    }

    pub(crate) fn top_level_offset(&self) -> i64 {
        match self.options.top_level_division {
            TopLevelDivision::TopLevelPart => -1,
            TopLevelDivision::TopLevelChapter if self.beamer => -1,
            TopLevelDivision::TopLevelChapter => 0,
            TopLevelDivision::TopLevelDefault if self.chapter_class && self.beamer => -1,
            TopLevelDivision::TopLevelDefault if self.chapter_class => 0,
            TopLevelDivision::TopLevelSection | TopLevelDivision::TopLevelDefault => 1,
        }
    }

    /// Renders with footnotes as marks and returns the recorded footnote tapes.
    pub(crate) fn with_note_marks<T>(
        &mut self,
        render: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<(T, Vec<(usize, Tape)>)> {
        let was_in_minipage = self.in_minipage;
        let outer_notes = std::mem::take(&mut self.table_notes);
        self.in_minipage = true;
        let result = render(self);
        self.in_minipage = was_in_minipage;
        let notes = std::mem::replace(&mut self.table_notes, outer_notes);
        Ok((result?, notes))
    }
}

#[cfg(test)]
mod tests {
    use weavon_ast::{Block, Inline, Meta, Pandoc};
    use weavon_core::{Context, WriterOptions};

    #[test]
    fn deeply_nested_inline_commands_stream_linearly() {
        const DEPTH: usize = 64;
        const WORDS: usize = 256;

        let mut payload = Vec::with_capacity(WORDS * 2);
        for i in 0..WORDS {
            if i > 0 {
                payload.push(Inline::Space);
            }
            payload.push(Inline::Str(format!("w{i}").into()));
        }

        let mut nested = payload;
        let mut expected_open = String::new();
        for level in 0..DEPTH {
            if level % 2 == 0 {
                nested = vec![Inline::Emph(nested)];
                expected_open.insert_str(0, "\\emph{");
            } else {
                nested = vec![Inline::Strong(nested)];
                expected_open.insert_str(0, "\\textbf{");
            }
        }
        let expected_words: String = (0..WORDS)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let expected = format!("{expected_open}{expected_words}{}", "}".repeat(DEPTH));

        let doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::Para(nested)],
        };
        let mut options = WriterOptions::default();
        options.wrap_text = weavon_core::WrapOption::WrapNone;
        let mut ctx = Context::pure();

        let rendered = crate::write_latex(&doc, &options, &mut ctx).expect("write_latex");
        assert_eq!(rendered, expected);
    }

    #[test]
    fn native_mode_rasterizes_media_bag_svg_to_companion_png_and_compat_keeps_includesvg() {
        use weavon_ast::{Attr, Target};
        use weavon_core::{CompatMode, MediaItem};

        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 80 40">
<defs><filter id="shadow"/></defs>
<rect x="2" y="2" width="76" height="36" fill="#16a34a" filter="url(#shadow)"/>
</svg>"##;
        let doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::Para(vec![Inline::image(
                Attr::default(),
                vec![Inline::Str("Flowchart".into())],
                Target::new("media/diagram-1.svg", ""),
            )])],
        };
        let mut options = WriterOptions::default();
        options.wrap_text = weavon_core::WrapOption::WrapNone;

        // Native mode emits companion PNG in context.media and uses \includegraphics.
        let mut native_ctx = Context::pure();
        native_ctx.set_compat_mode(CompatMode::Native);
        native_ctx.media.insert(
            "media/diagram-1.svg",
            MediaItem {
                mime_type: "image/svg+xml".into(),
                contents: svg.to_vec(),
            },
        );
        let native_tex = crate::write_latex(&doc, &options, &mut native_ctx)
            .unwrap_or_default()
            .into_string();
        assert!(
            native_tex.contains(
                "\\includegraphics[keepaspectratio,alt={Flowchart}]{media/diagram-1.png}"
            ),
            "{native_tex}"
        );
        assert!(!native_tex.contains("\\includesvg"), "{native_tex}");
        let png = native_ctx
            .media
            .get("media/diagram-1.png")
            .unwrap_or_else(|| unreachable!("companion PNG missing from media bag"));
        assert_eq!(png.mime_type, "image/png");
        assert!(png.contents.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(
            native_ctx
                .diagnostics()
                .iter()
                .any(|d| d.code == "W_SVG_FEATURE_UNSUPPORTED"),
            "expected W_SVG_FEATURE_UNSUPPORTED diagnostic, got {:?}",
            native_ctx.diagnostics()
        );

        // Compat mode leaves MediaBag untouched and emits \includesvg as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does.
        let mut compat_ctx = Context::pure();
        compat_ctx.set_compat_mode(CompatMode::Pandoc3_14);
        compat_ctx.media.insert(
            "media/diagram-1.svg",
            MediaItem {
                mime_type: "image/svg+xml".into(),
                contents: svg.to_vec(),
            },
        );
        let compat_tex = crate::write_latex(&doc, &options, &mut compat_ctx)
            .unwrap_or_default()
            .into_string();
        assert!(
            compat_tex.contains("\\includesvg[keepaspectratio]{media/diagram-1.svg}"),
            "{compat_tex}"
        );
        assert!(compat_ctx.media.get("media/diagram-1.png").is_none());
        assert!(compat_ctx.diagnostics().is_empty());
    }

    #[test]
    fn simple_table_fast_path_respects_empty_paragraphs_and_empty_str() {
        use weavon_ast::{
            Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Inline, Meta, Pandoc, Row,
            Table, TableBody, TableFoot, TableHead,
        };
        use weavon_core::{Context, Extension, WriterOptions};

        let table = Table {
            attr: Attr::default(),
            caption: Caption {
                short: None,
                long: vec![],
            },
            col_specs: vec![
                ColSpec {
                    align: Alignment::AlignLeft,
                    width: ColWidth::ColWidthDefault,
                },
                ColSpec {
                    align: Alignment::AlignLeft,
                    width: ColWidth::ColWidthDefault,
                },
            ],
            head: TableHead {
                attr: Attr::default(),
                rows: vec![],
            },
            bodies: vec![TableBody {
                attr: Attr::default(),
                row_head_columns: 0,
                head: vec![],
                body: vec![Row {
                    attr: Attr::default(),
                    cells: vec![
                        Cell {
                            attr: Attr::default(),
                            align: Alignment::AlignDefault,
                            row_span: 1,
                            col_span: 1,
                            content: vec![Block::Para(vec![Inline::Str("A".into())])],
                        },
                        Cell {
                            attr: Attr::default(),
                            align: Alignment::AlignDefault,
                            row_span: 1,
                            col_span: 1,
                            content: vec![Block::Para(vec![Inline::Str("".into())])],
                        },
                    ],
                }],
            }],
            foot: TableFoot {
                attr: Attr::default(),
                rows: vec![],
            },
        };
        let doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::Table(Box::new(table))],
        };
        let mut ctx = Context::pure();
        let tex = crate::write_latex(&doc, &WriterOptions::default(), &mut ctx)
            .unwrap_or_default()
            .into_string();
        assert!(tex.contains("A & \\\\"), "unexpected stray space: {tex}");
        assert!(!tex.contains("A &  \\\\"), "stray space in row: {tex}");

        let empty_para_table = Table {
            attr: Attr::default(),
            caption: Caption {
                short: None,
                long: vec![],
            },
            col_specs: vec![ColSpec {
                align: Alignment::AlignLeft,
                width: ColWidth::ColWidthDefault,
            }],
            head: TableHead {
                attr: Attr::default(),
                rows: vec![],
            },
            bodies: vec![TableBody {
                attr: Attr::default(),
                row_head_columns: 0,
                head: vec![],
                body: vec![Row {
                    attr: Attr::default(),
                    cells: vec![Cell {
                        attr: Attr::default(),
                        align: Alignment::AlignDefault,
                        row_span: 1,
                        col_span: 1,
                        content: vec![Block::Para(vec![])],
                    }],
                }],
            }],
            foot: TableFoot {
                attr: Attr::default(),
                rows: vec![],
            },
        };
        let empty_doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::Table(Box::new(empty_para_table))],
        };
        let mut opts = WriterOptions::default();
        opts.extensions.enable(Extension::EmptyParagraphs);
        let mut ctx = Context::pure();
        let tex = crate::write_latex(&empty_doc, &opts, &mut ctx)
            .unwrap_or_default()
            .into_string();
        assert!(tex.contains("\\hfill\\par \\\\"), "{tex}");
    }
}
