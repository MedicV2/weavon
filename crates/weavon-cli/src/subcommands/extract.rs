//! Extracts document text and structure for downstream tools.

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};
use weavon::shared::IntoText;

use weavon::ast::json::{JsonWriter, value_to_json};
use weavon::ast::{Block, Inline, Pandoc, Row, Text, walk};
use weavon::rag::{ChunkOptions, chunk_document, chunks_to_jsonl, clean_ast_for_llm};
use weavon::revision::Sha256Digest;
use weavon::shared::{stringify, stringify_blocks};
use weavon::{
    CancelToken, CompatMode, ConfiguredNativeHost, Context, Error, FetchRequest, FetchResponse,
    FormatId, GuardedNativeHost, Host, Limits, NativeHost, NetworkPolicy, PdfPageFallback,
    PdfPageInfo, ProcessRequest, ReaderOptions, Result, Source, Sources, WriterOptions,
    copy_pdf_page, formats, read_pdf_with_fallback,
};

use crate::convert::clipper::{ClippedPage, clip_html_article, fetch_page};
use crate::convert::is_http_url;

use super::args::{Arg, Args};
use super::document::{LoadOptions, load_bytes, note, note_diagnostics, read_bytes, write_output};

const OPTIONS: &str = "from output to format max-tokens overlap clean main-content ocr ocr-max-pages allow-network timeout envelope password-env";

#[inline(never)]
pub(super) fn run(arguments: &[String], json: crate::JsonMode) -> Result<i32> {
    let mut args = Args::new("extract", OPTIONS, arguments);
    let mut load = LoadOptions::default();
    let mut chunks = ChunkOptions::default();
    let (mut input, mut output, mut ocr, mut ocr_max_pages) = (None, None, None, None);
    let (mut allow_network, mut envelope, mut timeout) = (false, false, 30);
    let mut format = "markdown".to_owned();
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) if input.is_none() => input = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "-f" | "--from" => load.from = Some(args.value(&name, value)?),
                "-o" | "--output" => output = Some(args.value(&name, value)?),
                "-t" | "--to" | "--format" => format = args.value(&name, value)?,
                "--password-env" => {
                    load.password = weavon::Password::new(crate::native::password_env(
                        &args.value(&name, value)?,
                    )?)
                },
                "--max-tokens" => chunks.max_tokens = args.number(&name, value)?,
                "--overlap" => chunks.overlap_tokens = args.number(&name, value)?,
                "--timeout" => timeout = args.number(&name, value)?,
                "--ocr" => ocr = Some(command_words(&args.value(&name, value)?)?),
                "--ocr-max-pages" => ocr_max_pages = Some(args.number(&name, value)?),
                "--clean" | "--main-content" | "--allow-network" | "--envelope" => {
                    args.flag(&name, value)?;
                    weavon::ast::match_name! { name.as_str(),
                        "--clean" => load.clean = true,
                        "--main-content" => load.main_content = true,
                        "--envelope" => envelope = true,
                        _ => allow_network = true,
                    }
                },
                _ => return Err(args.unknown(&name)),
            },
        }
    }
    if !matches!(
        FormatId::from_name(format.as_str()),
        Some(FormatId::Markdown | FormatId::LlmMarkdown | FormatId::Json)
    ) && format.as_str() != "chunks"
    {
        return Err(crate::opt_err(
            "Use markdown, llm-markdown, json or chunks with --format.",
        ));
    }
    let input = input.ok_or_else(|| crate::opt_err("Specify an input for extract."))?;
    let ocr = match (ocr, ocr_max_pages) {
        (Some(argv), max_pages) => Some((argv, max_pages.unwrap_or(usize::MAX))),
        (None, Some(_)) => return Err(crate::opt_err("Use --ocr-max-pages with --ocr.")),
        (None, None) => None,
    };
    if json.enabled()
        && let Some(program) = ocr.as_ref().and_then(|(argv, _)| argv.first())
    {
        require_tool(program)?;
    }
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(timeout as u64))
        .filter(|_| timeout != 0)
        .ok_or_else(|| crate::opt_err("Specify a positive timeout in seconds."))?;
    let host: Box<dyn Host> = if is_http_url(&input) {
        if !allow_network || crate::native::offline_from_env() {
            return Err(crate::opt_err(
                "Use --allow-network and disable offline mode for URL input.",
            ));
        }
        Box::new(RemoteHost::new(deadline, &input))
    } else {
        Box::new(ConfiguredNativeHost::new(NetworkPolicy::Disabled))
    };
    let mut context = Context::new(host);
    context.set_compat_mode(CompatMode::Native);
    context.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
    context.set_deadline(Some(deadline));
    let needs_ocr = json.enabled() && ocr.is_none();
    let ReadDocument {
        doc,
        format: source_format,
        input_digest,
    } = read_document(&input, &mut load, ocr, deadline, envelope, &mut context)?;
    if needs_ocr
        && context
            .diagnostics()
            .iter()
            .any(|d| d.code == weavon_pdf::SCANNED_PAGE_DIAGNOSTIC_CODE)
    {
        return Err(Error::ocr_pack_missing());
    }
    let mut result = match (FormatId::from_name(format.as_str()), format.as_str()) {
        (_, "chunks") => chunks_to_jsonl(&chunk_document(&doc, &chunks, &mut context)?),
        (Some(FormatId::Json), _) => {
            let markdown = markdown(&doc, "markdown", load.clean, &mut context)?;
            extraction_json(&doc, &source_format, &markdown, &context)
        }
        (Some(FormatId::LlmMarkdown), _) => {
            markdown(&doc, "llm-markdown", load.clean, &mut context)?
        }
        _ => markdown(&doc, "markdown", load.clean, &mut context)?,
    };
    context.check_deadline()?;
    if format != FormatId::Json && !json.enabled() {
        note_diagnostics(&context);
    }
    if let Some(digest) = input_digest {
        let source = (input != "-").then_some(input.as_str());
        result = crate::envelope::wrap(&result, digest, source)?;
    }
    write_output(output.as_deref(), result.as_bytes())?;
    Ok(0)
}

fn require_tool(program: &str) -> Result<()> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    if !std::path::Path::new(program).is_file()
        && super::doctor::find_program(program, &path).is_none()
    {
        return Err(Error::tool_missing(program));
    }
    Ok(())
}

struct ReadDocument {
    doc: Pandoc,
    format: String,
    input_digest: Option<Sha256Digest>,
}

fn read_document(
    input: &str,
    load: &mut LoadOptions,
    ocr: Option<(Vec<Text>, usize)>,
    deadline: Instant,
    envelope: bool,
    context: &mut Context,
) -> Result<ReadDocument> {
    let remote = is_http_url(input);
    let (bytes, name) = if remote {
        let page = fetch_page(input, context)?;
        if load.from.is_none() {
            load.from = Some(page.format.clone());
        }
        let spec = formats::format_spec_with_mode(
            load.from.as_deref().unwrap_or_default(),
            CompatMode::Native,
        );
        if page.is_html && spec.name == FormatId::Html && load.main_content {
            let input_digest = envelope.then(|| Sha256Digest::of(&page.bytes));
            let mut options = ReaderOptions::default();
            options.native_features = true;
            options.extensions = spec.extensions_with_mode(CompatMode::Native)?;
            let mut doc = clip_html_article(
                page,
                &crate::settings::Settings::default(),
                &options,
                context,
            )?;
            if load.clean {
                clean_ast_for_llm(&mut doc, None);
            }
            return Ok(ReadDocument {
                doc,
                format: "html".to_owned(),
                input_digest,
            });
        }
        let ClippedPage {
            bytes, final_url, ..
        } = page;
        if formats::text_reader_with_mode(&spec.name, CompatMode::Native).is_some() {
            load.base_url = Some(final_url.clone());
        }
        (bytes, final_url)
    } else {
        (
            read_bytes(Some(input), context)?,
            if input == "-" {
                String::new()
            } else {
                input.to_owned()
            },
        )
    };
    if load.from.is_none()
        && (bytes.starts_with(b"7z\xbc\xaf\x27\x1c") || bytes.starts_with(b"Rar!\x1a\x07"))
    {
        require_tool("7z")?;
        return Err(crate::opt_err("Extract the archive with 7z first."));
    }
    let input_digest = envelope.then(|| Sha256Digest::of(&bytes));
    if let Some((argv, max_pages)) = ocr {
        let format = match load.from.as_deref() {
            Some(format) => format,
            None => formats::native_input_format(&name, &bytes)?,
        };
        let spec = formats::format_spec_with_mode(format, CompatMode::Native);
        if spec.name != FormatId::Pdf {
            return Err(crate::opt_err("Use --ocr with PDF input."));
        }
        let mut options = ReaderOptions::default();
        options.extensions = spec.extensions_with_mode(CompatMode::Native)?;
        options.password = load.password.clone();
        let mut ocr = Ocr {
            argv,
            pages_left: max_pages,
            skipped: 0,
            bytes: &bytes,
            deadline,
            limits: context.limits,
            cancel: context.cancel_token().cloned(),
            host: Context::new(Box::new(NativeHost)),
            batch: Vec::new(),
        };
        if max_pages > 1
            && let Some(program) = ocr.argv.first()
            && matches!(
                std::path::Path::new(program.as_str())
                    .file_name()
                    .and_then(|n| n.to_str()),
                Some("weavon-ocr" | "weavon-ocr.exe")
            )
        {
            let mut pages = Scans(Vec::new());
            let mut preview = ocr.context();
            read_pdf_with_fallback(&bytes, &options, &mut preview, Some(&mut pages))?;
            pages.0.truncate(max_pages);
            if pages.0.len() > 1 {
                ocr.batch = ocr.batch_pages(&pages.0, &preview).unwrap_or_default();
            }
        }
        let mut doc = read_pdf_with_fallback(&bytes, &options, context, Some(&mut ocr))?;
        if ocr.skipped > 0 {
            let plural = if ocr.skipped == 1 { "" } else { "s" };
            note(&format!(
                "Warning: --ocr-max-pages={max_pages} skipped OCR on {} scanned page{plural}.",
                ocr.skipped
            ));
        }
        if load.clean {
            clean_ast_for_llm(&mut doc, None);
        }
        return Ok(ReadDocument {
            doc,
            format: "pdf".to_owned(),
            input_digest,
        });
    }
    let loaded = load_bytes(&bytes, &name, load, context)?;
    Ok(ReadDocument {
        doc: loaded.doc,
        format: loaded.format,
        input_digest,
    })
}

struct RemoteHost {
    deadline: Instant,
    host: GuardedNativeHost,
}

impl RemoteHost {
    fn new(deadline: Instant, input: &str) -> Self {
        RemoteHost {
            deadline,
            host: GuardedNativeHost::for_mode(CompatMode::Native, false, &[input.to_owned()]),
        }
    }
}

impl Host for RemoteHost {
    fn supports_single_hop_fetch(&self) -> bool {
        true
    }

    fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<FetchResponse> {
        self.fetch_with_idle(request, Some(FetchRequest::DEFAULT_IDLE_TIMEOUT))
    }

    fn fetch_with_idle(
        &mut self,
        request: &FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<FetchResponse> {
        Context::check_deadline_at(Some(self.deadline))?;
        let left = self.deadline.saturating_duration_since(Instant::now());
        self.host.fetch_with_idle(
            &FetchRequest {
                timeout: Some(request.timeout.map_or(left, |limit| limit.min(left))),
                ..*request
            },
            idle_timeout,
        )
    }
}

struct Scans(Vec<usize>);

impl PdfPageFallback for Scans {
    fn extract_page(&mut self, page: &PdfPageInfo) -> Option<Vec<Block>> {
        self.0.push(page.page_number);
        None
    }
}

struct Ocr<'a> {
    argv: Vec<Text>,
    pages_left: usize,
    skipped: usize,
    bytes: &'a [u8],
    deadline: Instant,
    limits: Limits,
    cancel: Option<CancelToken>,
    host: Context,
    batch: Vec<String>,
}

impl Ocr<'_> {
    fn context(&self) -> Context {
        let mut context = Context::pure();
        context.limits = self.limits;
        context.set_compat_mode(CompatMode::Native);
        context.set_deadline(Some(self.deadline));
        context.set_cancel_token(self.cancel.clone());
        context
    }

    fn batch_pages(&mut self, pages: &[usize], context: &Context) -> Option<Vec<String>> {
        let mut input = Vec::new();
        for &number in pages {
            let page = copy_pdf_page(self.bytes, number, context).ok()?;
            if input.len() + 4 + page.len() > 256 << 20 {
                return None;
            }
            input.extend_from_slice(&(page.len() as u32).to_le_bytes());
            input.extend_from_slice(&page);
        }
        self.argv.push("--batch".into());
        let output = self.host.host().run_process_until(
            &ProcessRequest {
                program: &self.argv[0],
                arguments: &self.argv[1..],
                environment: &[],
                input: &input,
                working_directory: None,
                max_stdout_bytes: Some((pages.len().min(64) as u64) << 20),
                max_stderr_bytes: Some(64 << 10),
            },
            Some(self.deadline),
            self.cancel.as_ref(),
        );
        self.argv.pop();
        let output = output.ok().filter(|out| out.exit_code == 0)?;
        let text = std::str::from_utf8(&output.stdout).ok()?;
        let mut lines = Vec::new();
        for line in text.lines() {
            if lines.len() == pages.len() || line.len() > 1 << 20 || !line.starts_with('{') {
                return None;
            }
            lines.push(line.to_owned());
        }
        lines.reverse();
        (lines.len() == pages.len()).then_some(lines)
    }

    fn single_page(&mut self, page: &PdfPageInfo, context: &Context) -> Option<String> {
        let (program, arguments) = self.argv.split_first()?;
        let number = page.page_number;
        let input = match copy_pdf_page(self.bytes, number, context) {
            Ok(input) => input,
            Err(error) => {
                note(&weavon::ast::join_text!(
                    "Warning: OCR skipped page ",
                    number,
                    ". ",
                    error
                ));
                return None;
            }
        };
        self.pages_left -= 1;
        let environment = [
            (
                "WEAVON_OCR_PAGE".into_text(),
                Some(number.to_string().into_text()),
            ),
            (
                "WEAVON_OCR_WIDTH_PT".into_text(),
                Some(page.width_pt.to_string().into_text()),
            ),
            (
                "WEAVON_OCR_HEIGHT_PT".into_text(),
                Some(page.height_pt.to_string().into_text()),
            ),
            (
                "WEAVON_OCR_IMAGE_COUNT".into_text(),
                Some(page.image_count.to_string().into_text()),
            ),
        ];
        let request = ProcessRequest {
            program,
            arguments,
            environment: &environment,
            input: &input,
            working_directory: None,
            max_stdout_bytes: Some(1 << 20),
            max_stderr_bytes: Some(64 << 10),
        };
        let result = match self.host.host().run_process_until(
            &request,
            Some(self.deadline),
            self.cancel.as_ref(),
        ) {
            Ok(result) => result,
            Err(error) => {
                note(&weavon::ast::join_text!(
                    "Warning: OCR failed on page ",
                    number,
                    ". ",
                    error
                ));
                return None;
            }
        };
        if result.exit_code != 0 {
            note(&format!(
                "Warning: OCR failed on page {number} with exit code {}.",
                result.exit_code
            ));
            return None;
        }
        let Ok(text) = String::from_utf8(result.stdout) else {
            note(&weavon::ast::join_text!(
                "Warning: OCR returned invalid UTF-8 on page ",
                number,
                "."
            ));
            return None;
        };
        Some(text)
    }
}

impl PdfPageFallback for Ocr<'_> {
    fn extract_page(&mut self, page: &PdfPageInfo) -> Option<Vec<Block>> {
        if self.pages_left == 0 {
            self.skipped += 1;
            return None;
        }
        let mut context = self.context();
        let text = if let Some(line) = self.batch.pop() {
            self.pages_left -= 1;
            line
        } else {
            self.single_page(page, &context)?
        };
        let number = page.page_number;
        match ocr_blocks(&text, &mut context) {
            Ok(blocks) => (!blocks.is_empty()).then_some(blocks),
            Err(error) => {
                note(&weavon::ast::join_text!(
                    "Warning: Weavon cannot read the OCR output of page ",
                    number,
                    ". ",
                    error
                ));
                None
            }
        }
    }
}

fn ocr_blocks(text: &str, context: &mut Context) -> Result<Vec<Block>> {
    let text = text.replace('\x0c', "\n").replace('\r', "");
    let mode = CompatMode::Native;
    let mut read = |format: &str| {
        let reader = formats::text_reader_with_mode(format, mode)
            .ok_or_else(|| Error::UnknownReader(format.into_text()))?;
        let mut options = ReaderOptions::default();
        options.extensions =
            formats::format_spec_with_mode(format, mode).extensions_with_mode(mode)?;
        let sources = Sources(vec![Source {
            name: Text::default(),
            text: text.as_str().into_text(),
        }]);
        reader.read(&sources, &options, context)
    };
    let doc = match text.trim_start().as_bytes().first() {
        Some(b'{') => read("json").or_else(|_| read("markdown")),
        Some(b'<') => read("html"),
        _ => read("markdown"),
    }?;
    Ok(doc.blocks)
}

fn command_words(command: &str) -> Result<Vec<Text>> {
    if std::path::Path::new(command).is_file() {
        return Ok(vec![command.into_text()]);
    }
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = command.chars();
    let invalid = || crate::opt_err("Specify an OCR executable and correctly quoted arguments.");
    while let Some(ch) = chars.next() {
        match (ch, quote) {
            ('\\', None | Some('"')) => word.push(chars.next().ok_or_else(invalid)?),
            ('\'' | '"', None) => quote = Some(ch),
            (_, Some(end)) if ch == end => quote = None,
            (_, None) if ch.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word).into_text());
                    started = false;
                }
                continue;
            }
            _ => word.push(ch),
        }
        started = true;
    }
    if started {
        words.push(word.into_text());
    }
    if quote.is_some() || words.first().is_none_or(Text::is_empty) {
        return Err(invalid());
    }
    Ok(words)
}

fn markdown(doc: &Pandoc, writer_name: &str, clean: bool, context: &mut Context) -> Result<String> {
    let mut copy;
    let doc = if clean {
        doc
    } else {
        copy = doc.clone();
        clean_ast_for_llm(&mut copy, None);
        &copy
    };
    let mode = CompatMode::Native;
    let writer = formats::writer_with_mode(writer_name, mode)
        .ok_or_else(|| Error::UnknownWriter(writer_name.into_text()))?;
    let mut options = WriterOptions::default();
    options.extensions =
        formats::format_spec_with_mode(writer_name, mode).extensions_with_mode(mode)?;
    options.wrap_text = weavon::WrapOption::WrapNone;
    let bytes = writer.write(doc, &options, context)?.into_bytes();
    String::from_utf8(bytes)
        .map_err(|_| crate::app_err("The Markdown writer returned invalid UTF-8."))
}

fn extraction_json(doc: &Pandoc, format: &str, markdown: &str, context: &Context) -> String {
    let mut json = JsonWriter::new();
    json.object(|w| {
        w.field_str("format", format);
        w.field_raw("metadata", &value_to_json(&doc.meta));
        w.field_str("markdown", markdown);
        w.field("headings", |w| {
            w.array(|w| {
                walk::query_blocks(&doc.blocks, |b| {
                    if let Block::Header(b) = b {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_i64("level", b.0);
                                w.field_str("id", &b.1.id);
                                w.field_str("text", &stringify(&b.2));
                            });
                        });
                    }
                })
            });
        });
        w.field("tables", |w| {
            w.array(|w| {
                walk::query_blocks(&doc.blocks, |b| {
                    if let Block::Table(table) = b {
                        w.item(|w| {
                            w.object(|w| {
                                w.field("headers", |w| rows(w, table.head.rows.iter()));
                                w.field("rows", |w| {
                                    rows(
                                        w,
                                        table
                                            .bodies
                                            .iter()
                                            .flat_map(|body| body.head.iter().chain(&body.body))
                                            .chain(&table.foot.rows),
                                    )
                                });
                            });
                        });
                    }
                })
            });
        });
        w.field("links", |w| {
            w.array(|w| {
                walk::query_inlines(&doc.blocks, |i| {
                    if let Inline::Link(link) = i {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_str("text", &stringify(&link.1));
                                w.field_str("url", &link.2.url);
                            });
                        });
                    }
                })
            });
        });
        w.field("code_blocks", |w| {
            w.array(|w| {
                walk::query_blocks(&doc.blocks, |b| {
                    if let Block::CodeBlock(b) = b {
                        w.item(|w| {
                            w.object(|w| {
                                let language =
                                    b.0.classes.iter().find(|c| c.as_str() != "sourceCode");
                                w.field_opt_str("language", language.map(Text::as_str));
                                w.field_str("code", &b.1);
                            });
                        });
                    }
                })
            });
        });
        w.field("citations", |w| {
            w.array(|w| {
                walk::query_inlines(&doc.blocks, |i| {
                    if let Inline::Cite(cite) = i {
                        for citation in &cite.0 {
                            w.item_str(&citation.id);
                        }
                    }
                })
            });
        });
        w.field("media", |w| {
            w.array(|w| {
                for (path, item) in context.media.iter() {
                    w.item(|w| {
                        w.object(|w| {
                            w.field_str("path", path);
                            w.field_str("mime_type", &item.mime_type);
                            w.field_usize("bytes", item.contents.len());
                        });
                    });
                }
            });
        });
        w.field_raw(
            "diagnostics",
            &weavon::render_json(context.diagnostics(), context.source_map()),
        );
    });
    let mut result = json.into_string();
    result.push('\n');
    result
}

fn rows<'a>(w: &mut JsonWriter, mut rows: impl Iterator<Item = &'a Row>) {
    rows_dyn(w, &mut rows);
}

#[inline(never)]
fn rows_dyn(w: &mut JsonWriter, rows: &mut dyn Iterator<Item = &Row>) {
    w.array(|w| {
        for row in rows {
            w.item(|w| {
                w.array(|w| {
                    for cell in &row.cells {
                        w.item_str(&stringify_blocks(&cell.content));
                    }
                });
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_extract_refuses_private_and_metadata_addresses() {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut host = RemoteHost::new(deadline, "https://example.org/page");
        for url in [
            "http://169.254.169.254/latest/meta-data/",
            "http://127.0.0.1:9/",
        ] {
            let error = host.fetch(&FetchRequest::new(url, &[])).unwrap_err();
            assert!(
                error.to_string().contains("not a public address"),
                "{error}"
            );
        }
    }

    #[test]
    fn llm_markdown_writer_produces_clean_markdown() {
        let mut context = Context::pure();
        context.set_compat_mode(CompatMode::Native);
        let doc = Pandoc {
            meta: weavon::ast::Meta::default(),
            blocks: vec![
                Block::header(
                    1,
                    weavon::ast::Attr::new("sec", vec!["cls".into()], vec![]),
                    vec![Inline::Str("Title".into())],
                ),
                Block::Para(vec![Inline::Str("Body".into())]),
            ],
        };
        let out = markdown(&doc, "llm-markdown", false, &mut context);
        assert!(out.is_ok(), "{out:?}");
        if let Ok(rendered) = out {
            assert!(rendered.contains("# Title"));
            assert!(!rendered.contains("#sec"));
            assert!(rendered.contains("Body"));
        }
    }

    #[test]
    fn llm_markdown_figure_with_empty_alt_prints_caption_once() {
        let mut context = Context::pure();
        context.set_compat_mode(CompatMode::Native);
        let caption_text = "Figure 1: Layout segmentation pipeline.";
        let doc = Pandoc {
            meta: weavon::ast::Meta::default(),
            blocks: vec![Block::figure(
                weavon::ast::Attr::default(),
                weavon::ast::Caption {
                    short: None,
                    long: vec![Block::Plain(vec![Inline::Str(caption_text.into())])],
                },
                vec![Block::Plain(vec![Inline::image(
                    weavon::ast::Attr::default(),
                    Vec::new(),
                    weavon::ast::Target::new("", ""),
                )])],
            )],
        };
        let rendered = markdown(&doc, "llm-markdown", false, &mut context).expect("render");
        assert_eq!(
            rendered.matches(caption_text).count(),
            1,
            "caption must appear once in llm-markdown output:\n{rendered}"
        );
    }
}
