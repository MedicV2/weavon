//! `weavon merge`: data-driven batch document generation and mail merge.
//!
//! Renders one document per dataset row (CSV, TSV, JSON, YAML, or XLSX) from a
//! Mustache-style template, converts each rendered document in parallel using
//! `std::thread::scope`, and writes outputs atomically inside `--output-dir`.

#![forbid(unsafe_code)]

use crate::CliResult;
use weavon::shared::IntoText;
mod data;
mod paths;
mod render;
mod rows;
mod template;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use weavon::ast::json::JsonWriter;
use weavon::ast::{MetaValue, Pandoc};
use weavon::cache::{BatchCache, CachedHost};
use weavon::crossref::{CrossrefOptions, chapters_from_meta, resolve_crossrefs};
use weavon::diagrams::{DiagramOptions, DiagramOutput, expand_diagrams};
use weavon::include::{IncludeOptions, expand_includes};
use weavon::{
    CompatMode, ConfiguredNativeHost, Context, Error, Extension, FormatId, FormatSpec,
    GuardedNativeHost, NetworkPolicy, PureHost, Reader, ReaderOptions, Result, Source, SourceMap,
    Sources, WriterOptions, default_extensions, formats,
};
use weavon_templates::Val;

use super::args::{Arg, Args};
use super::batch::{output_extension, resolve_real_path, write_bytes_atomic};
use super::document::{note, note_diagnostics, write_output};
use crate::convert::{decode, format_from_extension, native_format_spec};
use data::{DataLoadOptions, MAX_DATA_FILE_BYTES, MergeRow, MergeValue, load_dataset};
use paths::{
    MAX_FILENAME_BYTES, approved_output_root, check_path_conflicts, commit_path_reservation,
    is_protected_input, join_display_path, protected_inputs, validate_relative_filename,
    verify_output_confinement,
};
use render::{RenderShared, compile_layout_template, render_rows};
use rows::{dry_run_results, emit_summary, plan_rows};
use template::{CompiledTemplate, Escape, MAX_RENDERED_BYTES, RowContext};

/// Default maximum number of worker threads when `--jobs` is omitted.
const MAX_DEFAULT_JOBS: usize = 8;

const OPTIONS: &str = "data data-format sheet range output-dir filename from to pdf-engine pdf-preset pdf-standard template css standalone strict jobs keep-going dry-run sandbox json";

/// Parsed CLI options for `weavon merge`.
#[derive(Debug, Default)]
struct MergeCli {
    template_path: Option<String>,
    data_path: Option<String>,
    data_format: Option<String>,
    sheet: Option<String>,
    range: Option<String>,
    output_dir: Option<String>,
    filename: Option<String>,
    from: Option<String>,
    to: Option<String>,
    pdf_engine: Option<String>,
    pdf_preset: Option<String>,
    pdf_standard: Option<String>,
    layout_template: Option<String>,
    css: Vec<String>,
    standalone: bool,
    strict: bool,
    jobs: Option<usize>,
    keep_going: bool,
    dry_run: bool,
    sandbox: bool,
    json: bool,
}

#[inline(never)]
pub(super) fn run(arguments: &[String], mut json: crate::JsonMode) -> Result<i32> {
    let started = Instant::now();
    let mut cli = parse_args(arguments)?;
    if cli.json {
        json = crate::JsonMode::Output;
    }
    cli.keep_going |= json.enabled();

    let template_path = cli.template_path.as_deref().ok_or_else(|| {
        crate::opt_err("weavon merge: specify a TEMPLATE input file.\nTry weavon merge --help for more information.")
    })?;
    let data_path = cli.data_path.as_deref().ok_or_else(|| {
        crate::opt_err("weavon merge: specify a dataset with --data FILE.\nTry weavon merge --help for more information.")
    })?;
    let output_dir = cli.output_dir.as_deref().ok_or_else(|| {
        crate::opt_err("weavon merge: specify an output directory with --output-dir DIR.\nTry weavon merge --help for more information.")
    })?;

    let pdf_engine = cli
        .pdf_engine
        .as_deref()
        .unwrap_or(weavon_pdf::EMBEDDED_ENGINE);
    for css in &cli.css {
        if !css.starts_with("http://") && !css.starts_with("https://") && !Path::new(css).is_file()
        {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon merge: --css file '{css}' does not exist."
            )));
        }
    }

    // Load template and data upfront using bounded local reads.
    let mut load_ctx = Context::new(Box::new(ConfiguredNativeHost::new(NetworkPolicy::Disabled)));
    load_ctx.set_compat_mode(CompatMode::Native);
    load_ctx.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;

    let template_bytes = read_local_file(
        template_path,
        usize::try_from(load_ctx.limits.max_input_size).unwrap_or(usize::MAX),
        &mut load_ctx,
    )?;
    if template_bytes.contains(&0) {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: template '{template_path}' appears to be binary (contains NUL bytes)."
        )));
    }
    let template_source = decode(template_path, &template_bytes, &mut load_ctx)?;
    let template_format = template_format(&cli, template_path, &template_source)?;
    let compiled_doc = CompiledTemplate::compile(&template_source, template_path)?
        .with_escape(Escape::for_format(&template_format));

    let data_bytes = read_local_file(data_path, MAX_DATA_FILE_BYTES, &mut load_ctx)?;
    let data_opts = DataLoadOptions {
        format: cli.data_format.as_deref(),
        sheet: cli.sheet.as_deref(),
        range: cli.range.as_deref(),
    };
    let dataset = load_dataset(&data_bytes, data_path, &data_opts, &mut load_ctx)?;
    note_diagnostics(&load_ctx);
    let rows = &dataset.rows;
    let defaults = dataset.defaults.as_ref();

    let approved_output_root = approved_output_root(output_dir)?;
    let protected_inputs = protected_inputs(&cli, template_path, data_path);
    let explicit_to = explicit_target(&cli, pdf_engine)?;
    let filename_pattern = filename_pattern(&cli, explicit_to.as_deref())?;
    let compiled_filename = CompiledTemplate::compile(&filename_pattern, "--filename")?;

    // Plan and strictly validate EVERY output path BEFORE writing anything.
    let planned_rows = plan_rows(
        rows,
        defaults,
        &compiled_filename,
        output_dir,
        &approved_output_root,
        &protected_inputs,
        explicit_to.as_deref(),
        pdf_engine,
        cli.sandbox,
        cli.strict,
        cli.keep_going,
    )?;

    // In dry-run mode, also verify template rendering for every row without
    // creating any directories or writing any files.
    if cli.dry_run {
        let dry_results = dry_run_results(&planned_rows, rows, defaults, &compiled_doc, &cli)?;
        return emit_summary(
            &dry_results,
            planned_rows.len(),
            output_dir,
            true,
            json,
            started,
        )
        .map_err(Into::into);
    }

    let custom_layout_template = cli
        .layout_template
        .as_deref()
        .map(|path| compile_layout_template(path, &mut load_ctx))
        .transpose()?;

    std::fs::create_dir_all(&approved_output_root).map_err(|err| {
        weavon::error::io_error(
            &approved_output_root.to_string_lossy(),
            "createDirectory",
            &err,
        )
    })?;

    let offline = crate::native::offline_from_env();
    let cache = BatchCache::new();
    let shared = RenderShared {
        template_name: template_path,
        compiled_doc: &compiled_doc,
        defaults,
        approved_output_root: &approved_output_root,
        from: cli.from.as_deref(),
        pdf_engine,
        pdf_preset: cli.pdf_preset.as_deref(),
        pdf_standard: cli.pdf_standard.as_deref(),
        custom_layout_template: custom_layout_template.as_ref(),
        css: &cli.css,
        standalone: cli.standalone,
        strict: cli.strict,
        sandbox: cli.sandbox,
        offline,
        cache: &cache,
    };

    let results = render_rows(&planned_rows, rows, &shared, cli.jobs, cli.keep_going);
    emit_summary(
        &results,
        planned_rows.len(),
        output_dir,
        false,
        json,
        started,
    )
    .map_err(Into::into)
}

/// `{{field}}` escapes the data for the format of the template, as the
/// reader of each row finds it. An explicit `--from` is checked first, so
/// `--dry-run` also finds an unknown reader or an invalid extension.
fn template_format(
    cli: &MergeCli,
    template_path: &str,
    template_source: &str,
) -> CliResult<String> {
    Ok(match cli.from.as_deref() {
        Some(spec) => {
            let parsed = parse_format_spec(spec)?;
            if formats::reader_with_mode(&parsed.name, CompatMode::Native).is_none() {
                return Err(crate::unknown_reader_err(&parsed.name).into());
            }
            parsed.extensions_with_mode(CompatMode::Native)?;
            parsed.name.to_string()
        }
        None => formats::native_input_format(template_path, template_source.as_bytes())?.to_owned(),
    })
}

/// The `--to` format, checked with its extensions before any row is planned.
fn explicit_target(cli: &MergeCli, pdf_engine: &str) -> CliResult<Option<String>> {
    Ok(match cli.to.as_deref() {
        Some(raw) => {
            let spec = parse_format_spec(raw)?;
            validate_target_format(&spec.name, pdf_engine, cli.sandbox)?;
            if spec.name != FormatId::Pdf {
                spec.extensions_with_mode(CompatMode::Native)?;
            }
            Some(raw.to_owned())
        }
        None => None,
    })
}

/// The `--filename` pattern, or `row-{{@index}}` with the extension of the
/// output format.
fn filename_pattern(cli: &MergeCli, explicit_to: Option<&str>) -> CliResult<String> {
    Ok(match cli.filename.as_deref() {
        Some(pattern) => {
            if pattern.trim().is_empty() {
                return Err(
                    crate::opt_err("weavon merge: --filename pattern must not be empty.").into(),
                );
            }
            pattern.to_owned()
        }
        None => {
            let ext = match explicit_to {
                Some(raw) => {
                    let spec = parse_format_spec(raw)?;
                    if spec.name == FormatId::Pdf {
                        "pdf".to_owned()
                    } else {
                        output_extension(&spec.name).to_owned()
                    }
                }
                None => "html".to_owned(),
            };
            format!("row-{{{{@index}}}}.{ext}")
        }
    })
}

fn parse_args(arguments: &[String]) -> CliResult<MergeCli> {
    let mut args = Args::new("merge", OPTIONS, arguments);
    let mut cli = MergeCli::default();
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) if cli.template_path.is_none() => {
                cli.template_path = Some(path);
            }
            Arg::Positional(path) => return Err(args.extra(&path).into()),
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "-d" | "--data" => cli.data_path = Some(args.value(&name, value)?),
                "--data-format" => cli.data_format = Some(args.value(&name, value)?),
                "--sheet" => cli.sheet = Some(args.value(&name, value)?),
                "--range" => cli.range = Some(args.value(&name, value)?),
                "--output-dir" => cli.output_dir = Some(args.value(&name, value)?),
                "--filename" => cli.filename = Some(args.value(&name, value)?),
                "-f" | "--from" => cli.from = Some(args.value(&name, value)?),
                "-t" | "--to" => cli.to = Some(args.value(&name, value)?),
                "--pdf-engine" => cli.pdf_engine = Some(args.value(&name, value)?),
                "--pdf-preset" => {
                    let raw = args.value(&name, value)?;
                    cli.pdf_preset = Some(crate::native::parse_pdf_preset(&raw)?);
                },
                "--pdf-standard" => {
                    let raw = args.value(&name, value)?;
                    cli.pdf_standard = Some(crate::native::parse_pdf_standard(&raw)?);
                },
                "--template" => cli.layout_template = Some(args.value(&name, value)?),
                "--css" => cli.css.push(args.value(&name, value)?),
                "-j" | "--jobs" => {
                    let raw = args.value(&name, value)?;
                    cli.jobs = Some(crate::native::parse_jobs(&raw)?);
                },
                "-s" | "--standalone" => {
                    args.flag(&name, value)?;
                    cli.standalone = true;
                },
                "--strict" => {
                    args.flag(&name, value)?;
                    cli.strict = true;
                },
                "--keep-going" => {
                    args.flag(&name, value)?;
                    cli.keep_going = true;
                },
                "--dry-run" => {
                    args.flag(&name, value)?;
                    cli.dry_run = true;
                },
                "--sandbox" => {
                    args.flag(&name, value)?;
                    cli.sandbox = true;
                },
                "--json" => {
                    args.flag(&name, value)?;
                    cli.json = true;
                },
                _ => return Err(args.unknown(&name).into()),
            },
        }
    }
    Ok(cli)
}

fn read_bounded(mut reader: impl std::io::Read, limit: usize, label: &str) -> CliResult<Vec<u8>> {
    read_bounded_dyn(&mut reader, limit, label)
}

#[inline(never)]
fn read_bounded_dyn(
    reader: &mut dyn std::io::Read,
    limit: usize,
    label: &str,
) -> CliResult<Vec<u8>> {
    use std::io::Read as _;

    let cap = (limit as u64).saturating_add(1);
    let mut bytes = Vec::new();
    reader
        .take(cap)
        .read_to_end(&mut bytes)
        .map_err(|err| crate::io_err_fmt(format_args!("{label}: {err}")))?;
    if bytes.len() > limit {
        return Err(crate::app_err_fmt(format_args!(
            "weavon merge: {label} exceeds the maximum size of {limit} bytes."
        ))
        .into());
    }
    Ok(bytes)
}

fn read_local_file(path: &str, limit: usize, context: &mut Context) -> CliResult<Vec<u8>> {
    if path == "-" {
        read_bounded(std::io::stdin().lock(), limit, "standard input")
    } else {
        context
            .host()
            .read_file_limited(path, limit)
            .map_err(|err| weavon::error::io_error(path, "withBinaryFile", &err).into())
    }
}

fn parse_format_spec(spec: &str) -> CliResult<FormatSpec> {
    if spec.is_empty() || spec.starts_with(['+', '-']) {
        return Err(Error::Format(
            weavon_data::concat3("weavon merge: invalid format specification '", spec, "'.")
                .into_text(),
        )
        .into());
    }
    Ok(native_format_spec(spec).unwrap_or_else(|| FormatSpec::parse(spec)))
}

fn validate_target_format(format_name: &str, pdf_engine: &str, sandbox: bool) -> CliResult<()> {
    if format_name == FormatId::Pdf {
        if pdf_engine == weavon_pdf::EMBEDDED_ENGINE {
            return Ok(());
        }
        if sandbox {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon merge: external --pdf-engine={pdf_engine} is not allowed in --sandbox mode; use --pdf-engine=embedded."
            )).into());
        }
        weavon_pdf::resolve_pdf_plan(Some("pdf"), Some(pdf_engine))?;
        return Ok(());
    }
    if formats::writer_with_mode(format_name, CompatMode::Native).is_none() {
        return Err(crate::unknown_writer_err(format_name).into());
    }
    Ok(())
}

fn format_family(name: &str) -> &str {
    match FormatId::from_name(name) {
        Some(
            FormatId::Html
            | FormatId::Html4
            | FormatId::Html5
            | FormatId::Chunkedhtml
            | FormatId::Revealjs
            | FormatId::S5
            | FormatId::Slidy
            | FormatId::Slideous
            | FormatId::Dzslides,
        ) => "html",
        Some(
            FormatId::Markdown
            | FormatId::MarkdownStrict
            | FormatId::MarkdownPhpextra
            | FormatId::MarkdownGithub
            | FormatId::MarkdownMmd
            | FormatId::Gfm
            | FormatId::Commonmark
            | FormatId::CommonmarkX
            | FormatId::LlmMarkdown
            | FormatId::MkdocsMd
            | FormatId::HugoMd
            | FormatId::StarlightMd
            | FormatId::MystMd
            | FormatId::Markua,
        ) => "markdown",
        Some(FormatId::Epub | FormatId::Epub2 | FormatId::Epub3) => "epub",
        Some(FormatId::Latex | FormatId::Beamer) => "latex",
        Some(FormatId::Asciidoc | FormatId::Asciidoctor | FormatId::AsciidocLegacy) => "asciidoc",
        Some(FormatId::Docbook | FormatId::Docbook4 | FormatId::Docbook5) => "docbook",
        Some(
            FormatId::Jats
            | FormatId::JatsArchiving
            | FormatId::JatsArticleauthoring
            | FormatId::JatsPublishing,
        ) => "jats",
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::render::{collect_worker_results, make_worker_context};
    use super::rows::{PlannedRow, RowPlan, RowResult};
    use super::*;

    #[test]
    fn filename_validator_rejects_traversal_and_unsafe_paths() {
        for bad in [
            "",
            "   ",
            "../escape.pdf",
            "../../etc/evil.pdf",
            "sub/../escape.pdf",
            "/etc/passwd",
            "\\windows\\evil.pdf",
            "sub\\evil.pdf",
            "C:evil.pdf",
            "a//b.pdf",
            "trailing/",
            "./foo.pdf",
            "bad\0name.pdf",
            "bad\nname.pdf",
        ] {
            assert!(
                validate_relative_filename(bad, 0).is_err(),
                "expected rejection for {bad:?}"
            );
        }
        for good in ["invoice-1.pdf", "2026/q1/inv-001.html", "report.docx"] {
            assert_eq!(
                validate_relative_filename(good, 0).ok().as_deref(),
                Some(good)
            );
        }
    }

    #[test]
    fn read_bounded_stops_at_limit_on_infinite_stream() {
        let ok = read_bounded(std::io::Cursor::new(b"hello"), 5, "test");
        assert_eq!(ok.ok().as_deref(), Some(b"hello".as_slice()));

        let err = read_bounded(std::io::repeat(b'a'), 1024, "standard input");
        assert!(err.is_err());
        if let Err(e) = err {
            assert!(e.to_string().contains("1024 bytes"), "{e}");
        }
    }

    #[test]
    fn sandbox_worker_context_reports_is_sandboxed_true() {
        let cache = BatchCache::new();
        let mut sandboxed = make_worker_context(true, false, &cache);
        assert!(sandboxed.host().is_sandboxed());

        let mut unsandboxed = make_worker_context(false, false, &cache);
        assert!(!unsandboxed.host().is_sandboxed());
    }

    #[test]
    fn a_worker_context_refuses_private_and_metadata_addresses() {
        let cache = BatchCache::new();
        let mut context = make_worker_context(false, false, &cache);
        let request = weavon::FetchRequest::new("http://169.254.169.254/latest/meta-data/", &[]);
        let error = context.host().fetch(&request).unwrap_err();
        assert!(
            error.to_string().contains("not a public address"),
            "{error}"
        );
    }

    #[test]
    fn conflict_checker_detects_unicode_case_and_file_dir_prefixes() {
        let check_and_commit = |key: &str,
                                display: &str,
                                idx: usize,
                                files: &mut HashMap<String, usize>,
                                dirs: &mut HashMap<String, usize>,
                                ci: bool|
         -> Result<()> {
            check_path_conflicts(key, display, idx, files, dirs, ci)?;
            commit_path_reservation(key, idx, files, dirs);
            Ok(())
        };

        // Exact file-vs-directory conflicts in both orders.
        let mut files = HashMap::new();
        let mut dirs = HashMap::new();
        assert!(check_and_commit("a", "a", 0, &mut files, &mut dirs, false).is_ok());
        assert!(check_and_commit("a/b", "a/b", 1, &mut files, &mut dirs, false).is_err());

        let mut files = HashMap::new();
        let mut dirs = HashMap::new();
        assert!(check_and_commit("x/y/z", "x/y/z", 0, &mut files, &mut dirs, false).is_ok());
        assert!(check_and_commit("x/y", "x/y", 1, &mut files, &mut dirs, false).is_err());

        // Rejected deeper prefix conflict must NOT poison intermediate directories.
        let mut files = HashMap::new();
        let mut dirs = HashMap::new();
        assert!(check_and_commit("p/q", "p/q", 0, &mut files, &mut dirs, false).is_ok());
        assert!(check_and_commit("p/q/r", "p/q/r", 1, &mut files, &mut dirs, false).is_err());
        assert!(check_and_commit("other/p", "other/p", 2, &mut files, &mut dirs, false).is_ok());

        // Pure conflict check does not mutate reservation maps when rejected.
        let mut files = HashMap::new();
        let mut dirs = HashMap::new();
        assert!(check_and_commit("k/leaf", "k/leaf", 0, &mut files, &mut dirs, false).is_ok());
        assert!(check_path_conflicts("k/leaf/sub", "k/leaf/sub", 1, &files, &dirs, false).is_err());
        assert!(!dirs.contains_key("k/leaf"));

        // Unicode case-folded collisions (`É.html` vs `é.html`) and prefix conflicts (`É` vs `é/b`).
        let mut ci_files = HashMap::new();
        let mut ci_dirs = HashMap::new();
        assert!(
            check_and_commit(
                &"É.html".to_lowercase(),
                "É.html",
                0,
                &mut ci_files,
                &mut ci_dirs,
                true
            )
            .is_ok()
        );
        assert!(
            check_and_commit(
                &"é.html".to_lowercase(),
                "é.html",
                1,
                &mut ci_files,
                &mut ci_dirs,
                true
            )
            .is_err()
        );

        let mut ci_files = HashMap::new();
        let mut ci_dirs = HashMap::new();
        assert!(
            check_and_commit(
                &"É".to_lowercase(),
                "É",
                0,
                &mut ci_files,
                &mut ci_dirs,
                true
            )
            .is_ok()
        );
        assert!(
            check_and_commit(
                &"é/doc.html".to_lowercase(),
                "é/doc.html",
                1,
                &mut ci_files,
                &mut ci_dirs,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn rejected_row_under_keep_going_does_not_poison_later_valid_row() {
        let base = std::env::temp_dir().join(format!(
            "weavon-merge-keep-going-poison-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let root = std::fs::canonicalize(&base).unwrap();

        let make_row = |name: &str| {
            let mut row = MergeRow::new();
            row.insert("name".to_owned(), data::MergeValue::String(name.to_owned()));
            row
        };
        // Row 1 uses `sub/doc.pdf` with an unknown target format in `--to`? Even better:
        // Row 1 collides with Row 0 on macOS case-insensitively OR tries a directory-prefix
        // after an earlier file, or fails target validation under `--sandbox` (e.g. external engine).
        // Under sandbox with pdf_engine = "xelatex", row 1 (`report/out.pdf`) fails
        // `validate_target_format`, which MUST NOT reserve `report` or `report/out.pdf`.
        // Row 2 (`report`) is then a valid file path if `report` was NOT poisoned into `seen_dirs`!
        let rows = vec![make_row("report/out.pdf"), make_row("report")];
        let compiled =
            super::template::CompiledTemplate::compile("{{name}}", "--filename").unwrap();
        let plans = plan_rows(
            &rows,
            None,
            &compiled,
            &root.to_string_lossy(),
            &root,
            &[],
            None,
            "xelatex",
            true,
            false,
            true,
        )
        .unwrap();
        assert_eq!(plans.len(), 2);
        assert!(
            matches!(plans[0], PlannedRow::Failed(_)),
            "row 1 should fail sandbox external PDF validation"
        );
        assert!(
            matches!(plans[1], PlannedRow::Ready(ref p) if p.relative == "report"),
            "row 2 must succeed and not be poisoned by rejected row 1"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn merge_summary_counts_planned_rows_on_worker_panic_or_poison() {
        let make_plan = |index: usize| {
            PlannedRow::Ready(RowPlan {
                index,
                relative: format!("row-{index}.html"),
                display_path: format!("out/row-{index}.html"),
                output_path: PathBuf::from(format!("out/row-{index}.html")),
                target_format: "html".to_owned(),
                stem: format!("row-{index}"),
            })
        };
        let make_ok = |index: usize| RowResult {
            index,
            display_path: format!("out/row-{index}.html"),
            relative: format!("row-{index}.html"),
            format: "html".to_owned(),
            bytes: 32,
            error: None,
        };

        // Worker panics and leaves slot 2 empty while slots 0 and 1 succeeded.
        let planned = vec![make_plan(0), make_plan(1), make_plan(2)];
        let slots = vec![
            Mutex::new(Some(make_ok(0))),
            Mutex::new(Some(make_ok(1))),
            Mutex::new(None),
        ];
        let collected = collect_worker_results(&planned, slots, false, true);
        assert_eq!(collected.len(), 3);
        assert!(collected[2].error.is_some());
        let code = emit_summary(
            &collected,
            planned.len(),
            "out",
            false,
            crate::JsonMode::Off,
            Instant::now(),
        )
        .unwrap();
        assert_eq!(code, 1, "worker panic must produce non-zero exit code");

        // Mutex for slot 2 is poisoned without storing a RowResult.
        let poisoned_slot: Arc<Mutex<Option<RowResult>>> = Arc::new(Mutex::new(None));
        let slot_for_thread = Arc::clone(&poisoned_slot);
        let _ = std::thread::spawn(move || {
            let _guard = slot_for_thread.lock().unwrap();
            panic!("poison slot");
        })
        .join();
        let poisoned_mutex = Arc::try_unwrap(poisoned_slot).unwrap();
        let slots_poisoned = vec![
            Mutex::new(Some(make_ok(0))),
            Mutex::new(Some(make_ok(1))),
            poisoned_mutex,
        ];
        let collected_poisoned = collect_worker_results(&planned, slots_poisoned, false, true);
        assert_eq!(collected_poisoned.len(), 3);
        assert!(collected_poisoned[2].error.is_some());
        let code_poisoned = emit_summary(
            &collected_poisoned,
            planned.len(),
            "out",
            false,
            crate::JsonMode::Off,
            Instant::now(),
        )
        .unwrap();
        assert_eq!(
            code_poisoned, 1,
            "poisoned slot must produce non-zero exit code"
        );

        // Even if the results slice has fewer items than planned, exit code is 1.
        let partial_ok = vec![make_ok(0), make_ok(1)];
        let code_partial = emit_summary(
            &partial_ok,
            3,
            "out",
            false,
            crate::JsonMode::Off,
            Instant::now(),
        )
        .unwrap();
        assert_eq!(
            code_partial, 1,
            "incomplete result set must not return exit code 0"
        );
    }
}
