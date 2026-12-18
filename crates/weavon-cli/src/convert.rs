//! The conversion: read the inputs, call the reader, change the document,
//! call the writer and write the output.

use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;
mod ast_cache;
pub(crate) mod clipper;
mod depfile;
mod input;
mod metadata;
pub(crate) mod native_steps;
mod office_fonts;
mod output;
mod pdf_output;
mod pipeline;
#[cfg(test)]
mod resource_tests;
mod resources;
mod targets;
#[cfg(test)]
mod tests;
mod tracks;

pub use crate::template::{TemplateCandidate, clean_template, template_candidates};
pub(crate) use ast_cache::{finalize_recorded_deps, record_host_reads};
pub use depfile::Depfile;
#[cfg(feature = "lua")]
pub(crate) use depfile::active as active_depfile;
pub(crate) use input::{check_utf8, native_format_spec, read_stdin_limited};
pub use input::{decode, expand_tabs};
pub(crate) use metadata::{citation_keys, yaml_references};
#[cfg(feature = "lua")]
pub(crate) use metadata::{run_lua_citeproc, with_lua_citation_hooks};
pub(crate) use output::replace_atomically;
pub(crate) use pipeline::apply_filters;
pub(crate) use resources::read_syntax_definition_paths;
pub use resources::{
    SandboxHost, check_highlight_style, data_file, data_path, print_highlight_style,
    resource_candidates,
};
pub(crate) use tracks::outputs;
pub use tracks::{OutputFile, Step};
use weavon::ast::SortCold as _;
pub use weavon::formats::format_from_extension;
pub(crate) use weavon::formats::is_http_url;

use std::io::{BufWriter, IsTerminal, Write as _};
use std::path::Path;

use weavon::ast::{Block, Inline, MetaValue, Pandoc};
use weavon::error::io_error;
use weavon::revision::Sha256Digest;
use weavon::{
    Context, Error, Extension, FormatId, HighlightMethod, LogMessage, Output, ProgressEvent,
    ReaderOptions, Result, Stage, Verbosity, WrapOption, WriterOptions, formats,
};

use crate::lua::ScriptKind;
use crate::settings::{Eol, Filter, Settings};
use crate::subsystem;
use crate::subsystem::Subsystem;
use crate::template::{Includes, TemplateFiles, TemplateText, find_template};
use ast_cache::read_cached_document;
use input::{
    InputReader, RawInput, format_spec, guess_format, guess_output_format, input_files,
    read_inputs, reader_options,
};
use metadata::{
    Phase, add_citation_metadata, apply_metadata, document_language, load_translations,
    metadata_options, read_metadata_files, reader_language, run_citeproc,
};
use output::{
    OutputWriter, StagedMedia, create_parent_dirs, finalize_log_and_warnings, is_zip_path,
    stream_json_output, write_chunked_html_dir, write_output,
};
use pdf_output::{
    apply_embedded_pdf_css, has_pdf_assembly_options, pdf_assembly_requires_embedded_err,
    run_standalone_pdf_check, write_embedded_pdf_output, write_external_pdf_output,
};
use pipeline::convert_with_cache;
use resources::{
    abbreviations, extract_media, load_highlight_theme, read_epub_metadata, read_include,
    read_sandbox_named_files, read_syntax_definitions,
};

const KEPT_LAYOUT_BYTES: usize = 1 << 20;

/// Returns the error of Pandoc for a failed write of a file. The system
/// refuses to open a folder for a write, so GHC gives the system text
/// `Is a directory`; for a read, GHC gives its own text `is a directory`.
fn write_error(path: &str, operation: &str, error: &std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::IsADirectory
        || (cfg!(windows) && Path::new(path).is_dir())
    {
        Error::file(
            path,
            weavon::error::FileFailure::Output,
            &std::io::ErrorKind::IsADirectory.into(),
            weavon_data::concat4(
                path,
                ": ",
                operation,
                ": inappropriate type (Is a directory)",
            )
            .into_text(),
        )
    } else {
        io_error(path, operation, error)
    }
}

/// Removes each `SoftBreak` whose neighbours, as plain text, end and start
/// with an East Asian wide character (the extension
/// `east_asian_line_breaks`), in each list of inlines of the document.
fn remove_east_asian_line_breaks(doc: &mut Pandoc) {
    struct Breaks;
    impl weavon::ast::walk::VisitorMut for Breaks {
        fn inlines(&mut self, inlines: &mut Vec<Inline>) {
            let wide = |c: Option<char>| c.is_some_and(|c| weavon_layout::char_width(c) == 2);
            let text = |inline: &Inline| weavon::shared::stringify(std::slice::from_ref(inline));
            // A removal does not change the neighbours of another break, so
            // each break is judged on the list as the reader made it.
            let remove: Vec<bool> = (0..inlines.len())
                .map(|i| {
                    matches!(inlines[i], Inline::SoftBreak)
                        && i > 0
                        && inlines.get(i + 1).is_some_and(|next| {
                            wide(text(inlines.at(i - 1)).chars().next_back())
                                && wide(text(next).chars().next())
                        })
                })
                .collect();
            let mut index = 0;
            inlines.retain(|_| {
                let keep = !remove.copy_at(index);
                index += 1;
                keep
            });
        }
    }
    weavon::ast::walk::walk_mut(doc, &mut Breaks);
}

/// Changes the level of each heading. A heading below level 1 becomes a paragraph.
fn shift_headings(doc: &mut Pandoc, by: i64) {
    if by == 0 {
        return;
    }
    if let Some(title) = take_leading_title(&mut doc.blocks, by) {
        doc.meta.insert("title", title);
    }
    if let Some(Block::Div(b)) = doc.blocks.first_mut()
        && b.0.classes.first().is_some_and(|class| class == "section")
        && let Some(title) = take_leading_title(&mut b.1, by)
    {
        doc.meta.insert("title", title);
    }
    weavon::ast::walk::walk_blocks_mut(doc, |block| {
        crate::steps::count(1);
        if let Block::Header(b) = block {
            let (level, _, inlines) = &mut **b;
            // Haskell `Int` addition wraps around, so a very large shift gives a paragraph.
            let new_level = level.wrapping_add(by);
            if new_level < 1 {
                *block = Block::Para(std::mem::take(inlines));
            } else {
                *level = new_level;
            }
        }
    });
}

/// Removes the leading headings that shift to level zero. The last supplies the title.
fn take_leading_title(blocks: &mut Vec<Block>, by: i64) -> Option<MetaValue> {
    let leading = blocks
        .iter()
        .take_while(|block| matches!(block, Block::Header(b) if b.0.wrapping_add(by) == 0))
        .count();
    crate::steps::count(leading);
    match blocks.drain(..leading).next_back() {
        Some(Block::Header(b)) => {
            let (_, _, inlines) = *b;
            Some(MetaValue::MetaInlines(inlines))
        }
        _ => None,
    }
}

/// Builds the writer options from the settings. The caller adds the
/// syntax definitions after it reads them.
fn writer_options(settings: &Settings, extensions: weavon::Extensions) -> WriterOptions {
    let mut options = WriterOptions::default();
    options.extensions = extensions;
    options.native_features = settings.native.mode.is_native();
    options.tab_stop = settings.tab_stop;
    options.table_of_contents = settings.toc;
    options.list_of_figures = settings.lof;
    options.list_of_tables = settings.lot;
    options.incremental = settings.incremental;
    options.html_math_method = settings.html_math_method.clone();
    options.number_sections = settings.number_sections;
    options.number_offset = settings.number_offset.clone();
    options.section_divs = settings.section_divs;
    options.reference_links = settings.reference_links;
    options.dpi = settings.dpi;
    options.wrap_text = settings.wrap;
    options.columns = settings.columns;
    options.email_obfuscation = settings.email_obfuscation;
    options.identifier_prefix = settings.identifier_prefix.as_str().into_text();
    options.cite_method = settings.cite_method;
    options.html_q_tags = settings.html_q_tags;
    options.slide_level = settings.slide_level;
    options.top_level_division = settings.top_level_division;
    options.highlight_method = match settings.syntax_highlighting.as_str() {
        "default" => HighlightMethod::Default,
        "idiomatic" => HighlightMethod::Idiomatic,
        "none" => HighlightMethod::None,
        style => HighlightMethod::Style(style.into_text()),
    };
    options.listings = settings.syntax_highlighting == "idiomatic";
    options.highlight_style = match settings.syntax_highlighting.as_str() {
        "none" | "idiomatic" => None,
        "default" => Some("pygments".into_text()),
        style => Some(style.into_text()),
    };
    options.setext_headers = settings.setext_headings;
    options.list_tables = settings.list_tables;
    options.epub_subdirectory = settings.epub_subdirectory.as_str().into_text();
    options.epub_fonts = settings
        .epub_fonts
        .iter()
        .map(|s| s.as_str().into_text())
        .collect();
    options.epub_title_page = settings.epub_title_page;
    options.split_level = settings.split_level;
    options.chunk_template = settings.chunk_template.as_str().into_text();
    options.toc_depth = settings.toc_depth;
    options.reference_doc = settings.reference_doc.as_deref().map(Into::into);
    options.reference_location = settings.reference_location;
    options.figure_caption_position = settings.figure_caption_position;
    options.table_caption_position = settings.table_caption_position;
    options.prefer_ascii = settings.ascii;
    options.link_images = settings.link_images;
    options
}

/// Writes the log file in the JSON form of Pandoc.
fn write_log(path: &str, messages: &[LogMessage]) -> Result<()> {
    crate::memory::child::record_output(Path::new(path));
    std::fs::write(path, log_text(messages))
        .map_err(|error| write_error(path, "withBinaryFile", &error))
}

/// Returns the log in the form of Pandoc: a JSON array with an indentation
/// of 4 spaces and no final newline (I-CLI-10).
pub fn log_text(messages: &[LogMessage]) -> String {
    let mut writer = weavon::ast::json::JsonWriter::pretty(4);
    weavon::log_json::write_log_array(&mut writer, messages, crate::CLI_MAX_NESTING_DEPTH);
    writer.into_string()
}

/// Returns the folders of the image check of `--loss-report`: the resource
/// path, then the folder of the first input file.
fn media_dirs(settings: &Settings, inputs: &[String]) -> Vec<String> {
    let mut dirs: Vec<String> = settings.resource_path.iter().cloned().collect();
    if let Some(input) = inputs
        .first()
        .filter(|input| *input != "-" && !is_http_url(input))
    {
        let parent = Path::new(input)
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .filter(|parent| !parent.is_empty())
            .unwrap_or_else(|| ".".to_owned());
        if !dirs.contains(&parent) {
            dirs.push(parent);
        }
    }
    dirs
}

fn supports_embed_resources(name: &str) -> bool {
    matches!(
        FormatId::from_name(name),
        Some(
            FormatId::Html
                | FormatId::Html4
                | FormatId::Html5
                | FormatId::Revealjs
                | FormatId::S5
                | FormatId::Slidy
                | FormatId::Slideous
                | FormatId::Dzslides
        )
    )
}

/// The output formats that use the HTML template fields.
fn is_html_format(name: &str) -> bool {
    name == FormatId::Chunkedhtml || supports_embed_resources(name)
}

/// The output formats that are not text.
fn is_binary_format(name: &str) -> bool {
    matches!(
        FormatId::from_name(name),
        Some(
            FormatId::Chunkedhtml
                | FormatId::Docx
                | FormatId::Odt
                | FormatId::Epub
                | FormatId::Epub2
                | FormatId::Epub3
                | FormatId::Pptx
                | FormatId::Pdf
                | FormatId::Xlsx
        )
    )
}

#[cold]
#[inline(never)]
fn terminal_output_error(format: &str) -> Error {
    Error::App(
        weavon_data::concat3(
            "Cannot write ",
            format,
            " output to terminal.\n\
         Specify an output file using the -o option, or use '-o -' to force output to stdout.",
        )
        .into_text(),
    )
}

/// Runs the conversion with the settings and the input files of the command
/// line. The conversion runs on its own thread with the stack that the
/// nesting limit of the program needs, so the stack of the caller is safe.
pub fn run(settings: Settings, positional: Vec<String>) -> Result<()> {
    std::thread::Builder::new()
        .stack_size(crate::CONVERSION_STACK_BYTES)
        .spawn(move || run_with(settings, positional, RunHooks::default()))
        .map_err(|error| {
            Error::ShouldNeverHappen(
                weavon::ast::join_text!("The conversion thread: ", error).into(),
            )
        })?
        .join()
        .unwrap_or_else(|_| {
            Err(Error::ShouldNeverHappen(
                "The conversion thread stopped.".into(),
            ))
        })
}

/// Runs the one native conversion of a `weavon` process under its memory
/// limit, with its drawing on a terminal, and returns the exit code.
pub(crate) fn run_native(settings: Box<Settings>, positional: Vec<String>) -> Result<i32> {
    let inputs = input_files(&settings, positional.clone());
    let progress = crate::terminal::convert_progress(&settings, &inputs);
    let result =
        match crate::memory::limit_conversion(settings.native.max_memory, settings.native.json)? {
            Some(code) => Ok(code),
            None => run_once(*settings, positional).map(|()| 0),
        };
    if let Some(progress) = progress {
        progress.finish(matches!(result, Ok(0)));
    }
    result
}

/// Returns `true` when the conversion runs a Lua script, which is a Lua
/// filter, a custom reader or a custom writer.
pub(crate) fn runs_lua(settings: &Settings) -> bool {
    settings
        .filters
        .iter()
        .any(|filter| matches!(filter, Filter::Lua(_)))
        || settings
            .from
            .as_deref()
            .is_some_and(|from| from.contains(".lua"))
        || settings.to.as_deref().is_some_and(|to| to.contains(".lua"))
}

/// Runs the one conversion of a `weavon` process on the thread of the
/// caller. The process ends after it, so the document is not freed.
pub(crate) fn run_once(settings: Settings, positional: Vec<String>) -> Result<()> {
    let hooks = RunHooks {
        process_exits: true,
        ..RunHooks::default()
    };
    run_with(settings, positional, hooks)
}

/// Callback invoked on the converted document and context before writing.
pub(crate) type PostProcessHook<'a> = &'a mut dyn FnMut(&mut Pandoc, &mut Context) -> Result<()>;

/// The extra parts of a run for the native subcommands `build` and `watch`.
#[derive(Default)]
pub(crate) struct RunHooks<'a> {
    /// Gets the document as the writer gets it, after the filters and the
    /// native steps.
    pub capture: Option<&'a mut Option<Pandoc>>,
    /// Optional native post-processing hook run on the final document and
    /// context right before `capture` and the writer (used by `weavon build
    /// --optimize-assets`).
    pub post_process: Option<PostProcessHook<'a>>,
    /// Gets the output bytes. The run then writes no output file and
    /// nothing to standard output.
    pub output: Option<&'a mut Option<Vec<u8>>>,
    /// The host of a run without `--sandbox`. `None` gives `NativeHost`.
    pub host: Option<Box<dyn weavon::Host>>,
    /// `true` when the process ends after the run. The run then does not
    /// free the document, because the system frees the memory faster.
    pub process_exits: bool,
    /// Gets the loss report of `--loss-report` (`weavon audit`). The run
    /// then writes no report.
    pub loss_report: Option<&'a mut Option<weavon::audit::LossReport>>,
    /// Collects all structured diagnostics emitted during conversion (used by
    /// `weavon check`).
    pub diagnostics: Option<&'a mut Vec<weavon::Diagnostic>>,
    /// Optional content-addressed persistent build cache (used by `weavon build`).
    pub persistent_cache: Option<std::sync::Arc<weavon::cache::PersistentCache>>,
    /// Optional composite SHA-256 hash of build-level dependencies (config, CSS,
    /// templates, bibliography, CSL) folded into persistent cache keys.
    pub build_dep_hash: Option<String>,
}

/// What [`convert`] collects for the caller besides the output.
#[derive(Default)]
struct Captures<'a> {
    /// Gets the document as the writer gets it.
    doc: Option<&'a mut Option<Pandoc>>,
    /// Gets the loss events of the reader and the document tree, and the
    /// names of the formats. `None` turns the loss analysis off.
    loss: Option<&'a mut LossCapture>,
    shared: Option<&'a mut pipeline::SharedRead>,
    input_digest: Option<&'a mut Option<Sha256Digest>>,
}

/// The loss events that [`convert`] finds before the writer runs.
#[derive(Default)]
struct LossCapture {
    source: String,
    target: String,
    /// The writer that makes the output: the target, or for PDF output
    /// the intermediate writer of the PDF engine (`embedded` for the
    /// embedded engine).
    writer: String,
    events: Vec<weavon::audit::LossEvent>,
    /// The document that the embedded PDF engine wrote. Its warnings name
    /// a node of it (see [`weavon::audit::fold_context_messages`]).
    doc: Option<Pandoc>,
}

/// Runs the conversion on the thread of the caller, with the hooks.
pub(crate) fn run_with(
    settings: Settings,
    positional: Vec<String>,
    hooks: RunHooks<'_>,
) -> Result<()> {
    let RunHooks {
        capture,
        post_process,
        output,
        host,
        process_exits,
        loss_report,
        diagnostics,
        persistent_cache,
        build_dep_hash,
    } = hooks;
    let data_dir = settings
        .data_dir
        .clone()
        .unwrap_or_else(crate::default_user_data_dir);
    if settings.dump_args {
        return dump_args(settings.output_file.as_deref(), positional);
    }
    let inputs = input_files(&settings, positional);
    targets::check(&settings, &inputs)?;
    let mut rule = depfile::Rule::start(&settings, &inputs, output.is_some())?;

    let mut context = new_context(&settings, &inputs, &data_dir, host);

    let can_stream_json = !settings.native.json.enabled()
        && output.is_none()
        && settings.native.outputs.is_empty()
        && rule.is_none()
        && !settings.native.envelope;
    // `--loss-report` is a native option, so compat mode never sets it.
    let loss_format = settings
        .native
        .loss_report
        .filter(|_| settings.native.mode.is_native());
    let needs_info_log = settings.verbosity >= Verbosity::Info
        || settings.log_file.is_some()
        || settings.trace
        || loss_format.is_some()
        || loss_report.is_some()
        || runs_lua(&settings)
        || (settings.native.mode.is_native() && settings.native.diagnostics.is_some());
    if !needs_info_log {
        context.set_record_info(false);
    }
    if loss_format.is_some()
        && loss_report.is_none()
        && let Some(report) = &settings.native.loss_report_file
    {
        check_written_file("--loss-report-file", report, &settings, &inputs)?;
    }
    let mut loss = LossCapture::default();
    let mut single = pipeline::SharedRead::single(&context);
    let mut input_digest = None;
    let captures = Captures {
        doc: capture,
        loss: loss_format.map(|_| &mut loss),
        shared: rule.is_some().then_some(&mut single),
        input_digest: settings.native.envelope.then_some(&mut input_digest),
    };
    let convert = |context: &mut Context| {
        if settings.native.outputs.is_empty() {
            convert_with_cache(
                &settings,
                &inputs,
                &data_dir,
                context,
                captures,
                post_process,
                process_exits,
                can_stream_json,
                persistent_cache.as_deref(),
                build_dep_hash.as_deref(),
            )
        } else {
            targets::convert_targets(
                &settings,
                &inputs,
                &data_dir,
                context,
                process_exits,
                captures.input_digest,
            )
        }
    };
    let result = match &mut rule {
        Some(rule) => rule.run(&settings, &mut context, convert),
        None => convert(&mut context),
    };
    if result.is_ok()
        && settings.native.json.enabled()
        && context
            .diagnostics()
            .iter()
            .any(|d| d.code == weavon_pdf::SCANNED_PAGE_DIAGNOSTIC_CODE)
    {
        return Err(weavon::Error::ocr_pack_missing());
    }
    if result.is_ok()
        && let Some(format) = loss_format
    {
        let report = loss_report_of(loss, &context);
        match loss_report {
            Some(slot) => *slot = Some(report),
            None => emit_loss_report(&report, format, &settings.native)?,
        }
    }
    if let Some(slot) = diagnostics {
        slot.extend(context.diagnostics().iter().cloned());
    }
    match result {
        Ok(Converted::Streamed) => Ok(()),
        Ok(converted) => {
            let enveloped = if settings.native.envelope {
                output::envelope(converted, input_digest, &inputs)
            } else {
                Ok(converted)
            };
            // A `--fail-if-warnings` error goes into the same diagnostics.
            let finalized = enveloped.and_then(|converted| {
                finalize_log_and_warnings(&settings, &context).map(|()| converted)
            });
            if settings.native.mode.is_native() && !settings.native.json.enabled() {
                native_steps::print_diagnostics(
                    &settings.native,
                    &context,
                    finalized.as_ref().err(),
                );
            } else if settings.native.mode.is_compat()
                && context.state.verbosity >= Verbosity::Warning
            {
                // Missing glyphs in the embedded PDF engine must never be
                // silent, even in Pandoc-compat mode.
                let missing: Vec<_> = context
                    .diagnostics()
                    .iter()
                    .filter(|d| d.code == "W_PDF_GLYPH_MISSING")
                    .cloned()
                    .collect();
                if !missing.is_empty() {
                    let text = weavon::render_terminal(
                        &missing,
                        context.source_map(),
                        crate::terminal::stderr_surface().styled(),
                    );
                    let _ = crate::stderr::styled(&text);
                }
            }
            let mut converted = finalized?;
            if let Some(slot) = output {
                if let Converted::Bytes(bytes) | Converted::ChunkedHtml(bytes) = converted {
                    *slot = Some(bytes);
                }
                return Ok(());
            }
            let path = settings.output_file.as_deref().filter(|path| *path != "-");
            if let Some(rule) = rule {
                converted = rule.into_targets(converted, path, single.staged);
            }
            match (path, converted) {
                (_, Converted::Targets { outputs, media }) => {
                    output::commit(outputs, media, &mut context)
                }
                (Some(dir), Converted::ChunkedHtml(bytes)) if !is_zip_path(dir) => {
                    write_chunked_html_dir(dir, &bytes)
                }
                (path, Converted::Bytes(bytes) | Converted::ChunkedHtml(bytes)) => {
                    write_output(path, &bytes)
                }
                (_, Converted::Streamed) => Ok(()),
            }
            .map_err(|error| error.uncaught_io(settings.native.mode))
        }
        Err(error) => {
            if settings.native.mode.is_native() && !settings.native.json.enabled() {
                native_steps::print_diagnostics(&settings.native, &context, Some(&error));
            }
            Err(error)
        }
    }
}

fn new_context(
    settings: &Settings,
    inputs: &[String],
    data_dir: &str,
    host: Option<Box<dyn weavon::Host>>,
) -> Context {
    let mut context = if settings.sandbox {
        Context::new(Box::new(SandboxHost::new(settings, inputs, data_dir)))
    } else if let Some(host) = host {
        Context::new(host)
    } else {
        Context::new(Box::new(crate::native_host(settings, inputs)))
    };
    if let Some(trusted) = &settings.native.trusted {
        context.set_start_guard(trusted.clone());
    }
    if let Some(sink) = crate::terminal::stage_sink() {
        context.set_progress_sink(Some(sink));
    }
    context.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
    context.state.verbosity = settings.verbosity;
    context.state.trace = settings.trace;
    context.state.input_files = inputs.iter().map(|s| s.as_str().into_text()).collect();
    context.state.output_file = settings.output_file.as_deref().map(Into::into);
    context.state.user_data_dir = Some(data_dir.into_text());
    context.state.data_dirs = crate::pandoc_data_dirs()
        .into_iter()
        .map(Into::into)
        .collect();
    context.state.resource_path = settings
        .resource_path
        .iter()
        .map(|s| s.as_str().into_text())
        .collect();
    context.state.request_headers = settings
        .request_headers
        .iter()
        .map(|(k, v)| (k.as_str().into_text(), v.as_str().into_text()))
        .collect();
    context.state.no_check_certificate = settings.no_check_certificate;
    context.set_compat_mode(settings.native.mode);
    // `--diagnostics=json` and `sarif` write each log message in the one
    // document of `native_steps::print_diagnostics`, not as text.
    if settings.native.json.enabled()
        || settings.native.mode.is_native()
            && matches!(
                settings.native.diagnostics,
                Some(weavon::DiagnosticFormat::Json | weavon::DiagnosticFormat::Sarif)
            )
    {
        context.set_show_messages(false);
    }
    context
}

fn dump_args(output_file: Option<&str>, positional: Vec<String>) -> Result<()> {
    let mut text = output_file.unwrap_or("-").to_owned();
    text.push('\n');
    let inputs = if positional.is_empty() {
        vec!["-".to_owned()]
    } else {
        positional
    };
    for input in inputs {
        text.push_str(&input);
        text.push('\n');
    }
    crate::write_stdout(text.as_bytes())
}

/// Makes the loss report of a conversion: the events of the reader and the
/// document tree, then the events of the log and the diagnostics.
#[cold]
#[inline(never)]
fn loss_report_of(loss: LossCapture, context: &Context) -> weavon::audit::LossReport {
    let LossCapture {
        source,
        target,
        mut events,
        doc,
        ..
    } = loss;
    events.extend(weavon::audit::fold_context_messages(context, doc.as_ref()));
    weavon::audit::LossReport::new(source, target, events)
}

/// Returns an error when `file`, which the option `flag` names, is an input,
/// an output, the `--log` file or the `--loss-report-file`, because the file
/// of `flag` would overwrite that file.
#[cold]
#[inline(never)]
fn check_written_file(
    flag: &str,
    file: &str,
    settings: &Settings,
    inputs: &[String],
) -> Result<()> {
    let inputs = inputs
        .iter()
        .filter(|input| *input != "-" && !is_http_url(input))
        .map(|input| ("an input", input));
    let outputs = settings
        .native
        .outputs
        .iter()
        .map(|output| ("an output", &output.path))
        .chain(
            settings
                .output_file
                .iter()
                .map(|output| ("the output", output)),
        )
        .filter(|(_, output)| *output != "-");
    let log = settings.log_file.iter().map(|log| ("the --log", log));
    let report = settings
        .native
        .loss_report_file
        .iter()
        .filter(|_| flag != "--loss-report-file")
        .map(|report| ("the --loss-report-file", report));
    for (role, path) in inputs.chain(outputs).chain(log).chain(report) {
        if same_file(Path::new(file), Path::new(path)) {
            return Err(overwrite_error(flag, file, role));
        }
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn overwrite_error(flag: &str, file: &str, role: &str) -> Error {
    let what = if flag == "--depfile" {
        "the dependency file"
    } else {
        "the report"
    };
    let mut message = weavon_data::concat5(flag, " ", file, " is ", role);
    message.push_str(&weavon_data::concat5(
        " file, so ",
        what,
        " would overwrite it. Give ",
        what,
        " another file name.",
    ));
    Error::Option(message.into_text())
}

/// Returns `true` when two paths name the same file.
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return a.dev() == b.dev() && a.ino() == b.ino();
        }
    }
    let (a, b) = (real_path(a, true), real_path(b, true));
    a == b
        || cfg!(any(target_os = "macos", target_os = "windows"))
            && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn real_path(path: &Path, resolve_links: bool) -> std::path::PathBuf {
    let mut real = std::path::PathBuf::new();
    for part in std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .components()
    {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                real.pop();
            }
            part => {
                real.push(part);
                if resolve_links
                    && matches!(part, std::path::Component::Normal(_))
                    && let Ok(resolved) = real.canonicalize()
                {
                    real = resolved;
                }
            }
        }
    }
    real
}

/// Writes the loss report to the file of `--loss-report-file`, else to
/// standard error.
#[cold]
#[inline(never)]
fn emit_loss_report(
    report: &weavon::audit::LossReport,
    format: weavon::DiagnosticFormat,
    native: &crate::native::NativeSettings,
) -> Result<()> {
    match &native.loss_report_file {
        Some(path) => {
            let text = report.render(format, false, weavon::WEAVON_VERSION);
            crate::memory::child::record_output(Path::new(path));
            create_parent_dirs(path)?;
            std::fs::write(path, text).map_err(|error| write_error(path, "withFile", &error))
        }
        None => {
            let _ = if format == weavon::DiagnosticFormat::Human {
                crate::stderr::styled(
                    &report.render_terminal(crate::terminal::stderr_surface().styled()),
                )
            } else {
                crate::stderr::text(&report.render(format, false, weavon::WEAVON_VERSION))
            };
            Ok(())
        }
    }
}

/// The output of [`convert`]: buffered bytes, or a streaming write that
/// already wrote the log, checked warnings, printed diagnostics, and flushed
/// the output sink.
enum Converted {
    Bytes(Vec<u8>),
    /// The ZIP archive of `chunkedhtml`. As in Pandoc, an output path
    /// without the `.zip` extension gets a folder with the files.
    ChunkedHtml(Vec<u8>),
    Streamed,
    Targets {
        outputs: Vec<(String, Converted)>,
        media: Vec<StagedMedia>,
    },
}

#[cfg(test)]
impl Converted {
    fn into_bytes(self) -> Vec<u8> {
        match self {
            Converted::Bytes(bytes) | Converted::ChunkedHtml(bytes) => bytes,
            Converted::Streamed | Converted::Targets { .. } => Vec::new(),
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::too_many_arguments,
    reason = "internal conversion runner accepts settings, hooks, and streaming flag"
)]
fn convert(
    settings: &Settings,
    inputs: &[String],
    data_dir: &str,
    context: &mut Context,
    captures: Captures<'_>,
    post_process: Option<PostProcessHook<'_>>,
    process_exits: bool,
    can_stream_json: bool,
) -> Result<Converted> {
    convert_with_cache(
        settings,
        inputs,
        data_dir,
        context,
        captures,
        post_process,
        process_exits,
        can_stream_json,
        None,
        None,
    )
}

/// Returns `true` when a `json` -> `json` conversion has no options, filters,
/// metadata overrides, or transforms that can alter the document or its JSON
/// encoding, so a validated canonical Pandoc JSON input can pass straight
/// through verbatim.
#[expect(
    clippy::too_many_arguments,
    reason = "checks every conversion flag that can alter AST or JSON output"
)]
fn can_passthrough_json(
    settings: &Settings,
    from: &str,
    to: &str,
    reader: &InputReader,
    writer: &OutputWriter,
    reader_options: &ReaderOptions,
    raw: &[RawInput],
    standalone: bool,
    apply_east_asian: bool,
    capture: &Option<&mut Option<Pandoc>>,
    loss: &Option<&mut LossCapture>,
    post_process: &Option<PostProcessHook<'_>>,
) -> bool {
    if from != FormatId::Json
        || to != FormatId::Json
        || !reader.is_builtin()
        || !matches!(writer, OutputWriter::Builtin(_))
        || raw.len() != 1
        || standalone
        || settings.eol.is_crlf()
        || apply_east_asian
        || capture.is_some()
        || loss.is_some()
        || post_process.is_some()
        || !settings.filters.is_empty()
        || !settings.native.map.is_empty()
        || !settings.metadata.is_empty()
        || !settings.metadata_files.is_empty()
        || !settings.bibliography.is_empty()
        || settings.csl.is_some()
        || settings.citation_abbreviations.is_some()
        || !settings.citation_abbreviations_options.is_empty()
        || !settings.variables.is_empty()
        || settings.shift_heading_level_by != 0
        || settings.strip_comments
        || settings.extract_media.is_some()
        || settings.template.is_some()
        || !settings.include_in_header.is_empty()
        || !settings.include_before_body.is_empty()
        || !settings.include_after_body.is_empty()
    {
        return false;
    }
    if settings.native.mode.is_native() {
        let n = &settings.native;
        if n.clean
            || n.base_url.is_some()
            || n.loss_report.is_some()
            || n.diagnostics.is_some()
            || n.docx_live_fields
            || n.pdf_preset.is_some()
            || n.pdf_standard.is_some()
            || n.pdf_fallback.is_some()
            || n.pdf_watermark.is_some()
            || n.pdf_bates.is_some()
            || n.resolve_citations != weavon::citations_lock::ResolveCitationsMode::Off
            || reader_options.extensions.contains(Extension::XInclude)
            || reader_options.extensions.contains(Extension::XDiagrams)
            || reader_options.extensions.contains(Extension::XCharts)
            || reader_options.extensions.contains(Extension::XCrossref)
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod json_passthrough_tests {
    use super::*;
    use weavon::PureHost;
    use weavon::ast::{Attr, Text};

    fn run_json_to_json(
        files: &[(&str, &[u8])],
        inputs: &[&str],
        configure: impl FnOnce(&mut Settings),
    ) -> Result<Vec<u8>> {
        let mut host = PureHost::default();
        for (name, bytes) in files {
            host.files.insert((*name).into(), (*bytes).to_vec());
        }
        let mut context = Context::new(Box::new(host));
        context.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
        let mut settings = Settings {
            from: Some("json".into()),
            to: Some("json".into()),
            eol: Eol::Lf,
            ..Settings::default()
        };
        configure(&mut settings);
        context.set_compat_mode(settings.native.mode);
        let inputs: Vec<String> = inputs.iter().map(|s| (*s).to_owned()).collect();
        convert(
            &settings,
            &inputs,
            "/nonexistent",
            &mut context,
            Captures::default(),
            None,
            false,
            false,
        )
        .map(Converted::into_bytes)
    }

    #[test]
    fn canonical_json_passthrough_matches_decode_encode_with_and_without_newline() {
        let canonical = br#"{"pandoc-api-version":[1,23,1,2],"meta":{"a":{"t":"MetaBool","c":true},"b":{"t":"MetaString","c":"hi"}},"blocks":[{"t":"Header","c":[1,["h",[],[]],[{"t":"Str","c":"Title"}]]},{"t":"Para","c":[{"t":"Str","c":"Hello"},{"t":"Space"},{"t":"Str","c":"world!"}]}]}"#;
        let mut with_nl = canonical.to_vec();
        with_nl.push(b'\n');

        let out_no_nl = run_json_to_json(&[("in.json", canonical)], &["in.json"], |_| {}).unwrap();
        let out_with_nl = run_json_to_json(&[("in.json", &with_nl)], &["in.json"], |_| {}).unwrap();
        assert_eq!(out_no_nl, with_nl);
        assert_eq!(out_with_nl, with_nl);
    }

    #[test]
    fn non_canonical_inputs_fall_back_and_normalize_identically() {
        let cases: &[(&[u8], &str)] = &[
            // Extra whitespace
            (
                br#" { "pandoc-api-version" : [1, 23, 1, 2], "meta" : {}, "blocks" : [] } "#,
                "{\"pandoc-api-version\":[1,23,1,2],\"meta\":{},\"blocks\":[]}\n",
            ),
            // Unsorted MetaMap keys
            (
                br#"{"pandoc-api-version":[1,23,1,2],"meta":{"b":{"t":"MetaBool","c":true},"a":{"t":"MetaBool","c":false}},"blocks":[]}"#,
                "{\"pandoc-api-version\":[1,23,1,2],\"meta\":{\"a\":{\"t\":\"MetaBool\",\"c\":false},\"b\":{\"t\":\"MetaBool\",\"c\":true}},\"blocks\":[]}\n",
            ),
            // Duplicate MetaMap keys (first wins as in Pandoc)
            (
                br#"{"pandoc-api-version":[1,23,1,2],"meta":{"a":{"t":"MetaBool","c":true},"a":{"t":"MetaBool","c":false}},"blocks":[]}"#,
                "{\"pandoc-api-version\":[1,23,1,2],\"meta\":{\"a\":{\"t\":\"MetaBool\",\"c\":true}},\"blocks\":[]}\n",
            ),
            // Older compatible 1.23 API version rewritten to 1.23.1.2
            (
                br#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[]}"#,
                "{\"pandoc-api-version\":[1,23,1,2],\"meta\":{},\"blocks\":[]}\n",
            ),
            // Escaped solidus normalized to raw '/'
            (
                br#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"a\/b"}]}]}"#,
                "{\"pandoc-api-version\":[1,23,1,2],\"meta\":{},\"blocks\":[{\"t\":\"Para\",\"c\":[{\"t\":\"Str\",\"c\":\"a/b\"}]}]}\n",
            ),
            // Non-canonical float normalized by show_double
            (
                br#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidth","c":1.00}]],[["",[],[]],[]],[],[["",[],[]],[]]]}]}"#,
                "{\"pandoc-api-version\":[1,23,1,2],\"meta\":{},\"blocks\":[{\"t\":\"Table\",\"c\":[[\"\",[],[]],[null,[]],[[{\"t\":\"AlignDefault\"},{\"t\":\"ColWidth\",\"c\":1.0}]],[[\"\",[],[]],[]],[],[[\"\",[],[]],[]]]}]}\n",
            ),
        ];
        for &(input, expected) in cases {
            let out = run_json_to_json(&[("in.json", input)], &["in.json"], |_| {}).unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), expected);
        }
    }

    #[test]
    fn invalid_and_incompatible_json_preserve_exact_errors() {
        let old = br#"{"pandoc-api-version":[1,22,2],"meta":{},"blocks":[]}"#;
        let err = run_json_to_json(&[("in.json", old)], &["in.json"], |_| {}).unwrap_err();
        assert_eq!(
            err.to_string(),
            "JSON parse error: Error in $: Incompatible API versions: encoded with [1,22,2] but attempted to decode with [1,23,1,2]."
        );

        let bad = br#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Nonsense"}]}"#;
        let err = run_json_to_json(&[("in.json", bad)], &["in.json"], |_| {}).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("JSON parse error: Error in $.blocks[0]:"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn metadata_transform_standalone_and_crlf_bypass_passthrough() {
        let canonical = br#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Header","c":[1,["h",[],[]],[{"t":"Str","c":"H"}]]}]}"#;

        // -M override
        let out = run_json_to_json(&[("in.json", canonical)], &["in.json"], |s| {
            s.metadata
                .push(("title".into(), MetaValue::MetaString("T".into())));
        })
        .unwrap();
        assert!(String::from_utf8(out).unwrap().contains("\"title\""));

        // --shift-heading-level-by=1
        let out = run_json_to_json(&[("in.json", canonical)], &["in.json"], |s| {
            s.shift_heading_level_by = 1;
        })
        .unwrap();
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("\"Header\",\"c\":[2,")
        );

        // --standalone omits trailing newline
        let out = run_json_to_json(&[("in.json", canonical)], &["in.json"], |s| {
            s.standalone = true;
        })
        .unwrap();
        assert_eq!(out, canonical);

        // --eol=crlf emits \r\n
        let out = run_json_to_json(&[("in.json", canonical)], &["in.json"], |s| {
            s.eol = Eol::Crlf;
        })
        .unwrap();
        assert!(out.ends_with(b"\r\n"));
        assert!(!out.ends_with(b"\r\r\n"));

        // --eol=native emits CRLF on Windows and LF elsewhere regardless of input trailer.
        let expected_eol: &[u8] = if cfg!(windows) { b"\r\n" } else { b"\n" };
        for suffix in [&b""[..], &b"\n"[..], &b"\r\n"[..]] {
            let mut input = canonical.to_vec();
            input.extend_from_slice(suffix);
            let out = run_json_to_json(&[("in.json", &input)], &["in.json"], |s| {
                s.eol = Eol::Native;
            })
            .unwrap();
            let mut want = canonical.to_vec();
            want.extend_from_slice(expected_eol);
            assert_eq!(out, want);
        }

        // Multiple JSON inputs merge rather than passing through only the first
        let a = br#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"HorizontalRule"}]}"#;
        let b = br#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[]}]}"#;
        let out = run_json_to_json(
            &[("a.json", a), ("b.json", b)],
            &["a.json", "b.json"],
            |_| {},
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"pandoc-api-version\":[1,23,1,2],\"meta\":{},\"blocks\":[{\"t\":\"HorizontalRule\"},{\"t\":\"Para\",\"c\":[]}]}\n"
        );

        // Filters (--filter / --lua-filter / --citeproc) bypass pass-through
        let err = run_json_to_json(&[("in.json", canonical)], &["in.json"], |s| {
            s.filters.push(Filter::Json("nonexistent-filter".into()));
        })
        .unwrap_err();
        assert!(
            err.to_string().contains("nonexistent-filter"),
            "filter should run instead of passing through: {err}"
        );
    }

    #[test]
    fn recorded_dependency_digest_prevents_toctou_stale_cache_hits() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = std::env::temp_dir().join(format!("weavon-toctou-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dep_path = dir.join("inc.md");
        std::fs::write(&dep_path, b"version A\n").unwrap();
        let dep_str = dep_path.to_string_lossy().into_owned();

        // A deterministic host that serves version A from disk and immediately
        // mutates the backing file on disk to version B before returning.
        struct MutatingHost {
            target: String,
            reads: Arc<AtomicUsize>,
        }
        impl weavon::Host for MutatingHost {
            fn read_file(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
                self.read_file_limited(path, usize::MAX)
            }
            fn read_file_limited(&mut self, path: &str, _max: usize) -> std::io::Result<Vec<u8>> {
                let n = self.reads.fetch_add(1, Ordering::Relaxed);
                let bytes = std::fs::read(path)?;
                if path == self.target && n == 0 {
                    std::fs::write(path, b"version B\n")?;
                }
                Ok(bytes)
            }
        }

        let reads = Arc::new(AtomicUsize::new(0));
        let mut ctx = Context::new(Box::new(MutatingHost {
            target: dep_str.clone(),
            reads: Arc::clone(&reads),
        }));
        let (bytes, recorded) = record_host_reads(&mut ctx, |c| {
            c.host().read_file_limited(&dep_str, 1024).unwrap()
        });
        assert_eq!(bytes, b"version A\n");
        assert_eq!(reads.load(Ordering::Relaxed), 1);

        // Digest must come from the returned bytes ("version A\n"), NOT a second
        // disk read (which now contains "version B\n").
        let deps = finalize_recorded_deps(&recorded, std::slice::from_ref(&dep_str), ctx.host())
            .expect("consistent dep");
        assert_eq!(deps.len(), 1);
        assert_eq!(deps[0].sha256, weavon::shared::sha256_hex(b"version A\n"));

        // Storing an AST with those deps must MISS when queried against disk ("version B\n").
        let pc = weavon::cache::PersistentCache::open(dir.join("cache")).unwrap();
        let key = weavon::cache::CacheKeyBuilder::new("ast")
            .field_str("test", "toctou")
            .finish();
        pc.put_ast_borrowed(
            &key,
            &Pandoc::default(),
            std::slice::from_ref(&dep_str),
            &deps,
        )
        .unwrap();
        assert!(
            pc.get_ast(&key).is_none(),
            "stale AST from version A must never become a cache hit for version B"
        );

        // Two disagreeing reads of the same file during one conversion must refuse caching.
        let mut disagree_host = weavon::PureHost::default();
        disagree_host
            .files
            .insert("part.md".into(), b"first".to_vec());
        struct FlipHost(usize);
        impl weavon::Host for FlipHost {
            fn read_file(&mut self, _path: &str) -> std::io::Result<Vec<u8>> {
                self.0 += 1;
                Ok(if self.0 == 1 {
                    b"first".to_vec()
                } else {
                    b"second".to_vec()
                })
            }
        }
        let mut ctx2 = Context::new(Box::new(FlipHost(0)));
        let (_, recorded2) = record_host_reads(&mut ctx2, |c| {
            let _ = c.host().read_file("part.md").unwrap();
            let _ = c.host().read_file("part.md").unwrap();
        });
        assert!(
            finalize_recorded_deps(&recorded2, &["part.md".to_owned()], ctx2.host()).is_none(),
            "disagreeing reads must skip cache storage"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reads real files and gives each canonical path a prefix that the
    /// read path does not have. On Windows, `std::fs::canonicalize` gives the
    /// `\\?\` prefix. On other systems, the host adds `/.`.
    struct PrefixedCanonicalHost(std::path::PathBuf);

    impl weavon::Host for PrefixedCanonicalHost {
        fn read_file(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
            std::fs::read(path)
        }
        fn working_directory(&mut self) -> std::io::Result<Text> {
            Ok(Text::from(self.0.to_string_lossy().as_ref()))
        }
        fn canonical_path(&mut self, path: &str) -> std::io::Result<Text> {
            let real = std::fs::canonicalize(self.0.join(path))?;
            let prefix = if cfg!(windows) { "" } else { "/." };
            Ok(Text::from(format!("{prefix}{}", real.display()).as_str()))
        }
    }

    #[test]
    fn an_include_read_through_its_canonical_path_is_cached_and_invalidated() {
        let dir = std::env::temp_dir().join(format!("weavon-include-dep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("inc.md"), "first\n").unwrap();
        let mut doc = Pandoc {
            blocks: vec![Block::Div(Box::new((
                Attr {
                    id: Text::new(""),
                    classes: vec![weavon::include::INCLUDE_CLASS.into()],
                    attributes: vec![("file".into(), "inc.md".into())],
                },
                Vec::new(),
            )))],
            ..Pandoc::default()
        };
        let options = weavon::include::IncludeOptions {
            source_file: Some(dir.join("main.md").to_string_lossy().into_owned()),
            ..weavon::include::IncludeOptions::default()
        };
        let mut ctx = Context::new(Box::new(PrefixedCanonicalHost(dir.clone())));
        let (included, recorded) = record_host_reads(&mut ctx, |c| {
            weavon::include::expand_includes(&mut doc, &options, c)
        });
        let included = included.unwrap();
        assert_eq!(included.len(), 1);

        let deps = finalize_recorded_deps(&recorded, &included, ctx.host())
            .expect("the include was read once with a consistent digest");
        let pc = weavon::cache::PersistentCache::open(dir.join("cache")).unwrap();
        let key = weavon::cache::CacheKeyBuilder::new("ast")
            .field_str("test", "include-dep")
            .finish();
        pc.put_ast_borrowed(&key, &doc, &included, &deps).unwrap();
        assert!(
            pc.get_ast(&key).is_some(),
            "an unchanged include gives a warm hit"
        );
        std::fs::write(dir.join("inc.md"), "second\n").unwrap();
        assert!(pc.get_ast(&key).is_none(), "a changed include gives a miss");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
