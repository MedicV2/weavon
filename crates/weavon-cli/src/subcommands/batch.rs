//! `weavon build` and `--output-dir`: a parallel batch conversion (ADR 34
//! items 5 and 6).
//!
//! The inputs are files, folders and glob patterns (`*`, `?` and `**`). A
//! folder gives each document file in it and in its subfolders. The batch
//! mirrors the tree of each input under the output folder, gives each output
//! the file extension of the output format, and converts the files on
//! `--jobs` threads. Each file has the full conversion of the command line.
//!
//! The workers share one [`BatchCache`], so a template, a CSL style or a
//! bibliography that each file uses is read from the disk one time.
//!
//! The folder walk does not follow a link to a folder, so a link loop
//! cannot stop it. Two inputs with one output path stop the batch before
//! any conversion starts.

use crate::CliResult;
use weavon::ast::slicing::SliceExt as _;
mod assemble;
mod book_args;
mod dep_hash;
mod files;
mod folder;
mod html_book;
mod links;
mod output_plan;
mod paths;
mod target_steps;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;
use weavon::ast::SortCold as _;

use crate::native::trust::Refusal;
use weavon::ast::json::JsonWriter;
use weavon::ast::{Block, Inline, MetaValue, Pandoc};
use weavon::cache::{
    BatchCache, CacheKeyBuilder, CachedHost, DEFAULT_CACHE_DIR, DepDigest, PersistentCache,
    hash_file_content,
};
use weavon::charts::{ChartOptions, expand_charts};
use weavon::config::{ExtendedConfig, ResolvedConfig, TargetConfig};
use weavon::crossref::{CrossrefOptions, chapters_from_meta, resolve_crossrefs_with_cache};
use weavon::diagrams::{DiagramOptions, DiagramOutput, expand_diagrams_with_cache};
use weavon::include::{IncludeOptions, expand_includes};
use weavon::rag::{LlmsEntry, clean_ast_for_llm, render_llms_txt};
use weavon::{
    CompatMode, Context, DiagnosticFormat, Error, Extension, Extensions, FormatId, FormatSpec,
    Output, Reader, ReaderOptions, Result, ScopedNativeHost, Source, Sources, Verbosity,
    WriterOptions, default_extensions, formats,
    shared::{stringify, stringify_blocks, stringify_meta},
};
use weavon_yaml::Entrance;

use super::assets::{self, AssetOptimizer, AssetReadPolicy};
use super::document::{native_context, note, note_diagnostics};
use super::output_record::{Existing, OutputRecord, Prune, recover_interrupted_build};
use crate::settings::Settings;
use assemble::{ChapterAnchor, assemble_book, book_context, strip_speaker_notes};
use book_args::{
    BookCli, apply_book_cli_overrides, apply_book_trust_policy, check_book_settings,
    load_raw_book_config, resolve_book_pdf_css_paths, resolve_targets, scan_build_args,
};
use dep_hash::build_dep_hash_for_book;
use files::{
    file_extension, glob_match, has_document_extension, join, lexical_path, mark_weavon_output_dir,
    relative_paths, split_glob, walk,
};
pub(super) use folder::output_extension;
pub use folder::run_conversion_batch;
use folder::{file_stem, prune_rule, run_conversion_batch_inner, slash_path};
use html_book::{
    apply_writer_css, is_rtl_language, load_book_syntax_definitions, load_cached_template,
    load_inline_css, render_html_book, slugify, text_words,
};
use links::{
    collect_chapter_anchor, copy_referenced_local_assets, normalize_chapter_image_urls,
    rewrite_book_markdown_links,
};
use output_plan::{OutputPlanner, begin_book_record, plan_target_outputs};
use paths::validate_book_input_paths;
pub(super) use paths::{ensure_within_root, resolve_real_path, write_bytes_atomic};
use target_steps::{BookFilters, expand_target_figures};
use weavon::shared::is_scheme_url as is_url_like;
use weavon::shared::{Quotes, escape_html};

/// The largest default number of threads.
const MAX_DEFAULT_JOBS: usize = 8;

/// Returns `true` for file extensions that a folder walk takes as documents.
fn is_document_extension(ext: &str) -> bool {
    weavon::ast::is_name!(
        ext,
        "adoc"
            | "asciidoc"
            | "dj"
            | "docx"
            | "dokuwiki"
            | "epub"
            | "fb2"
            | "htm"
            | "html"
            | "ipynb"
            | "latex"
            | "ltx"
            | "markdown"
            | "md"
            | "mdown"
            | "mdwn"
            | "mkd"
            | "mkdn"
            | "muse"
            | "odt"
            | "opml"
            | "org"
            | "rst"
            | "rtf"
            | "t2t"
            | "tex"
            | "textile"
            | "typ"
            | "wiki"
            | "xhtml"
    )
}

/// Returns `true` for rendered output extensions that are often generated
/// beside a markup source file (for example `notes.html` or `notes.docx`
/// alongside `notes.md`).
fn is_rendered_output_extension(ext: &str) -> bool {
    weavon::ast::is_name!(
        ext,
        "docx" | "epub" | "htm" | "html" | "odt" | "rtf" | "xhtml"
    )
}

/// An exFAT drive on macOS lists `cafe\u{301}.md` for the `caf\u{e9}.md` of a
/// document.
fn name_key(name: &str) -> String {
    weavon::shared::nfc(name).to_lowercase()
}

fn relative_stem_key(relative: &str) -> Option<String> {
    let slash = relative.rfind('/').map_or(0, |idx| idx + 1);
    let name = relative.at(slash..);
    let (stem, _) = name.rsplit_once('.')?;
    Some(name_key(relative.at(..slash + stem.len())))
}

/// One file of the batch.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    /// The input path.
    input: String,
    /// The path of the input below its root, with `/` separators.
    relative: String,
}

#[derive(Debug)]
struct BookHashes {
    output: String,
    search: Option<String>,
}

fn write_and_hash(path: &Path, bytes: &[u8]) -> Result<String> {
    write_bytes_atomic(path, bytes)?;
    Ok(weavon::shared::sha256_hex(bytes))
}

/// Resolved destination paths for one book target, pre-validated for
/// containment and zero collisions before any worker starts.
struct TargetPlan {
    target: TargetConfig,
    output_path: PathBuf,
    search_path: Option<PathBuf>,
    search_fetch_name: Option<String>,
}

#[inline(never)]
pub(super) fn run(arguments: &[String], json: crate::JsonMode) -> Result<i32> {
    let _pool = crate::lua::enable_thread_pool();
    let mut cli = scan_build_args(arguments)?;
    cli.json = json;
    cli.json_summary |= json == crate::JsonMode::Output;
    let loaded = load_raw_book_config(&cli, &mut weavon::NativeHost)?;
    let wants_target = !cli.targets.is_empty();
    if wants_target {
        if let Some(unknown) = &cli.unknown_option {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: unknown option {unknown}.\nTry weavon build --help for more information."
            )));
        }
        if let Some(unsupported) = &cli.unsupported_book_option {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: option {unsupported} cannot be used with --target.\nTry omitting --target for batch conversion, or set the option in weavon.yaml."
            )));
        }
        return run_project_build(&cli, loaded).map_err(Into::into);
    }
    if cli.positionals.is_empty()
        && !cli.has_legacy_flags
        && loaded
            .as_ref()
            .is_some_and(|loaded| loaded.config.base.is_multi_target())
    {
        return run_project_build(&cli, loaded).map_err(Into::into);
    }
    if let Some(loaded) = &loaded
        && !loaded.trust.is_trusted()
        && !loaded.config.base.is_multi_target()
    {
        apply_book_trust_policy(loaded.clone())?;
    }
    let output_file_arg = arguments.iter().take_while(|arg| *arg != "--").find(|arg| {
        *arg == "-o"
            || *arg == "--output"
            || arg.starts_with("--output=")
            || (arg.starts_with("-o") && !arg.starts_with("--"))
    });
    if let Some(arg) = output_file_arg {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon build: '{arg}' names one output file, but 'weavon build' writes one file for each input into an output folder.\nhint: use '--output-dir DIR' to choose the folder, or 'weavon INPUT -o FILE' to convert one file."
        )));
    }
    let forwarded_args: Vec<String> = {
        let mut out = Vec::with_capacity(arguments.len());
        let mut after_sep = false;
        for arg in arguments {
            if arg == "--" {
                after_sep = true;
                out.push(arg.clone());
                continue;
            }
            if !after_sep && matches!(arg.as_str(), "--clean-output" | "--force") {
                continue;
            }
            out.push(arg.clone());
        }
        out
    };
    let project_dir = loaded
        .as_ref()
        .map(|loaded| crate::native::config::parent_folder(&loaded.file.path))
        .unwrap_or_else(|| ".".to_owned());
    let project = crate::native::config::ProjectConfig::Loaded(loaded.map(Box::new));
    match crate::native_settings("weavon", &forwarded_args, project, &mut weavon::NativeHost)? {
        crate::NativeRun::Exit(code) => Ok(code),
        crate::NativeRun::Convert(mut settings, positional) => {
            settings.native.json = json;
            if settings.native.output_dir.is_none() {
                settings.native.output_dir = Some("dist".to_owned());
            }
            let output_dir = settings.native.output_dir.as_deref().unwrap_or("dist");
            if cli.output_dir.is_none() {
                let canonical_project_root =
                    resolve_real_path(Path::new(&project_dir)).map_err(|error| {
                        weavon::error::io_error(&project_dir, "canonicalize", &error)
                    })?;
                ensure_within_root(
                    &canonical_project_root,
                    Path::new(output_dir),
                    "output-dir",
                    output_dir,
                )?;
            }
            if cli.clean {
                note(
                    "[WARNING] weavon build: '--clean' is deprecated; use '--clean-markup' to clean markup or '--clean-output' to delete build outputs.",
                );
            }
            run_conversion_batch_inner(*settings, positional, cli.clean_output, cli.force)
                .map_err(Into::into)
        }
    }
}

fn run_project_build(
    cli: &BookCli,
    loaded: Option<crate::native::config::Loaded>,
) -> CliResult<i32> {
    let (mut config, trusted, scripts) = match loaded {
        Some(loaded) => {
            let trusted = loaded.trust.is_trusted();
            let applied = apply_book_trust_policy(loaded)?;
            check_book_settings(&applied.config)?;
            let mut cfg = applied.config.base;
            resolve_book_pdf_css_paths(&mut cfg);
            (cfg, trusted, applied.scripts)
        }
        None => {
            if let Some(profile) = &cli.profile {
                return Err(crate::opt_err_fmt(format_args!(
                    "--profile {profile} needs a weavon.yaml file."
                ))
                .into());
            }
            (ResolvedConfig::default(), true, None)
        }
    };
    apply_book_cli_overrides(&mut config, cli);
    run_multi_target_book(cli, config, trusted, scripts)
}

/// The number of worker threads for `jobs` conversions. Without `--jobs`
/// the batch uses each processor, up to [`MAX_DEFAULT_JOBS`].
fn worker_count(requested: Option<usize>, jobs: usize) -> usize {
    requested
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(1, std::num::NonZeroUsize::get)
                .min(MAX_DEFAULT_JOBS)
        })
        .clamp(1, jobs)
}

/// Writes the summary line of a build of `total` items. `line` makes the
/// line from the counts of the items that are done, that failed and that
/// did not start. When a failure stopped the items that did not start, a
/// hint to add `--keep-going` follows the line.
fn note_summary(
    done: usize,
    failed: usize,
    total: usize,
    items: &str,
    line: impl FnOnce(&str) -> String,
) {
    let not_started = total.saturating_sub(done + failed);
    let groups = match not_started {
        0 => weavon::ast::join_text!(failed, " failed"),
        _ => weavon::ast::join_text!(failed, " failed, ", not_started, " not started"),
    };
    note(&line(&format!("{done}/{total} {items} ({groups})")));
    if not_started > 0 {
        note(&weavon::ast::join_text!(
            "hint: add --keep-going to build the other ",
            items,
            " after a failure"
        ));
    }
}

#[inline(never)]
fn run_workers(threads: usize, worker: &(dyn Fn() + Sync)) {
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            if let Ok(handle) = std::thread::Builder::new()
                .stack_size(crate::CONVERSION_STACK_BYTES)
                .spawn_scoped(scope, || {
                    let _pool = crate::lua::enable_thread_pool();
                    worker();
                })
            {
                handles.push(handle);
            }
        }
        for handle in handles {
            let _ = handle.join();
        }
    });
}

fn run_multi_target_book(
    cli: &BookCli,
    config: ResolvedConfig,
    trusted: bool,
    scripts: Option<Arc<crate::native::trust::TrustedScripts>>,
) -> CliResult<i32> {
    let started = Instant::now();
    let project_dir = config
        .config_path
        .as_deref()
        .map(crate::native::config::parent_folder)
        .unwrap_or_else(|| ".".to_owned());
    let canonical_project_root = resolve_real_path(Path::new(&project_dir))
        .map_err(|error| weavon::error::io_error(&project_dir, "canonicalize", &error))?;

    let chapters = book_chapters(cli, &config)?;
    let targets = resolve_targets(cli, &config)?;
    let filters = BookFilters::new(&config, cli, scripts, &chapters);

    // Enforce canonical path containment on ALL project input/resource paths before any read.
    let input_paths =
        validate_book_input_paths(&canonical_project_root, &config, &chapters, &targets)?;

    let (output_dir, approved_output_root) =
        book_output_root(cli, &config, &project_dir, &canonical_project_root)?;

    // Pre-compute and validate ALL destination paths (targets + search indices) for containment
    // and zero collisions (including against input files) BEFORE assembling or spawning workers.
    let (plans, planner, named_book_outputs) = plan_target_outputs(
        &output_dir,
        &approved_output_root,
        &config,
        &targets,
        &chapters,
        &input_paths,
    )?;
    let reservations = Mutex::new(planner);

    let offline = cli.offline || crate::native::offline_from_env();
    let persistent_cache = book_persistent_cache(cli, &project_dir);
    let book_dep_hash = if persistent_cache.is_some() {
        build_dep_hash_for_book(&config, &project_dir, &targets, trusted, cli)
    } else {
        String::new()
    };
    let cache = BatchCache::new();
    let sandboxed = cli.sandbox || !trusted;
    let (mut assembled, book_extensions, mut book_media, chapter_anchors) = assemble_book(
        &config,
        &project_dir,
        &canonical_project_root,
        &chapters,
        trusted,
        sandboxed,
        offline,
        &cache,
        persistent_cache.as_deref(),
        &book_dep_hash,
    )?;

    let (mut record, journal) = begin_book_record(
        cli,
        &plans,
        &named_book_outputs,
        &input_paths,
        &approved_output_root,
    )?;

    std::fs::create_dir_all(&approved_output_root).map_err(|error| {
        weavon::error::io_error(
            &approved_output_root.to_string_lossy(),
            "createDirectory",
            &error,
        )
    })?;

    let optimize_assets = cli.optimize_assets || config.optimize_assets.unwrap_or(false);
    let (emitted_asset_urls, asset_summary) = if optimize_assets {
        let mut opt_ctx = book_context(
            &project_dir,
            &canonical_project_root,
            sandboxed,
            offline,
            &cache,
        );
        opt_ctx.media = std::mem::take(&mut book_media);
        let optimized = optimize_book_assets(
            cli,
            &config,
            &project_dir,
            &canonical_project_root,
            &approved_output_root,
            &mut assembled,
            &mut opt_ctx,
        );
        book_media = opt_ctx.media;
        optimized?
    } else {
        (HashSet::new(), None)
    };

    let threads = worker_count(cli.jobs.or(config.jobs), plans.len());

    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let keep_going = cli.json.enabled() || cli.keep_going || config.keep_going.unwrap_or(false);
    let results: Vec<Mutex<Option<CliResult<()>>>> =
        plans.iter().map(|_| Mutex::new(None)).collect();
    let progress = book_progress_status(cli, plans.len())
        .and_then(|status| crate::terminal::Progress::start(crate::terminal::Kind::Steps, status));

    let worker = || {
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(plan) = plans.get(index) else {
                return;
            };
            if let Some(progress) = &progress {
                progress.update(|status| {
                    status.detail = crate::terminal::file_name(&plan.output_path.to_string_lossy());
                });
            }
            let outcome = emit_book_target(
                &assembled,
                book_extensions,
                &config,
                &filters,
                plan,
                &approved_output_root,
                &chapters,
                &chapter_anchors,
                &project_dir,
                &canonical_project_root,
                &reservations,
                sandboxed,
                offline,
                optimize_assets,
                &cache,
                &book_media,
                &emitted_asset_urls,
                persistent_cache.as_deref(),
            )
            .map(|hashes| {
                journal.written(&plan.output_path, None, Some(hashes.output));
                if let Some(search_path) = &plan.search_path {
                    journal.written(search_path, None, hashes.search);
                }
            });
            if outcome.is_err() && !keep_going {
                stop.store(true, Ordering::Relaxed);
            }
            if let Some(progress) = &progress {
                progress.step(outcome.is_ok());
            }
            if let Ok(mut slot) = results.at(index).lock() {
                *slot = Some(outcome);
            }
        }
    };

    run_workers(threads, &worker);
    drop(progress);

    let mut errors = Vec::new();
    let (built, failed) = tally_book_targets(&plans, results, cli.json, &mut errors);
    if built > 0 {
        mark_weavon_output_dir(&approved_output_root, Some(&canonical_project_root));
    }
    journal.finish(&mut record);
    let elapsed_ms = started.elapsed().as_millis();
    if !cli.json.enabled() {
        if let Some(summary) = asset_summary {
            note(&summary);
        }
        note_summary(built, failed, plans.len(), "targets", |counts| {
            format!("Built {counts} into {output_dir} in {elapsed_ms} ms")
        });
    }
    report_cache_and_summary(
        cli.verbose && !cli.json.enabled(),
        cli.json_summary,
        "book",
        (built, plans.len(), failed, &errors),
        elapsed_ms,
        &output_dir,
        persistent_cache.as_deref(),
    )?;
    Ok(i32::from(failed > 0 || built < plans.len()))
}

/// The chapters of `weavon.yaml`, or else the input files of the command line.
fn book_chapters(cli: &BookCli, config: &ResolvedConfig) -> CliResult<Vec<String>> {
    if !config.chapters.is_empty() {
        if !cli.positionals.is_empty() {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: unexpected input '{}' when 'chapters' is already set in weavon.yaml.\nhint: edit 'chapters' in weavon.yaml, or pass --no-config to build explicit files.",
                cli.positionals[0]
            )).into());
        }
        Ok(config.chapters.clone())
    } else if !cli.positionals.is_empty() {
        Ok(cli.positionals.clone())
    } else {
        Err(
            crate::opt_err("weavon build: no chapters or input files declared in weavon.yaml.")
                .into(),
        )
    }
}

/// The output folder of a book and its real path. The command line names
/// any folder, and `weavon.yaml` names a folder inside the project. The
/// check comes before any folder is made, cleaned or written.
fn book_output_root(
    cli: &BookCli,
    config: &ResolvedConfig,
    project_dir: &str,
    canonical_project_root: &Path,
) -> CliResult<(String, PathBuf)> {
    Ok(match &cli.output_dir {
        Some(dir) => {
            let root = resolve_real_path(Path::new(dir))
                .map_err(|error| weavon::error::io_error(dir, "canonicalize", &error))?;
            (dir.clone(), root)
        }
        None => {
            let raw = config
                .output_dir
                .clone()
                .unwrap_or_else(|| join(project_dir, "dist"));
            let root =
                ensure_within_root(canonical_project_root, Path::new(&raw), "output-dir", &raw)?;
            (raw, root)
        }
    })
}

fn book_persistent_cache(cli: &BookCli, project_dir: &str) -> Option<Arc<PersistentCache>> {
    if cli.sandbox || cli.no_cache {
        None
    } else {
        let dir = cli
            .cache_dir
            .clone()
            .unwrap_or_else(|| join(project_dir, DEFAULT_CACHE_DIR));
        PersistentCache::open(&dir).map(Arc::new)
    }
}

/// Optimizes the images of the assembled book into the `assets` folder.
/// Gives the URLs of the written assets and the summary line of the
/// optimizer.
fn optimize_book_assets(
    cli: &BookCli,
    config: &ResolvedConfig,
    project_dir: &str,
    canonical_project_root: &Path,
    approved_output_root: &Path,
    assembled: &mut Pandoc,
    context: &mut Context,
) -> CliResult<(HashSet<String>, Option<String>)> {
    let max_w = cli
        .max_image_width
        .or(config.max_image_width)
        .unwrap_or(assets::DEFAULT_MAX_IMAGE_WIDTH);
    let read_policy = if cli.sandbox {
        AssetReadPolicy::MediaOnly
    } else {
        AssetReadPolicy::ConfinedRoots(vec![canonical_project_root.to_path_buf()])
    };
    let optimizer = AssetOptimizer::new(
        approved_output_root.join("assets"),
        approved_output_root.to_path_buf(),
        read_policy,
        max_w,
    );
    optimizer.optimize_document(
        assembled,
        Path::new(project_dir),
        approved_output_root,
        context,
    )?;
    Ok((
        optimizer.emitted_root_urls(),
        optimizer.stats().summary_line(),
    ))
}

fn tally_book_targets(
    plans: &[TargetPlan],
    results: Vec<Mutex<Option<CliResult<()>>>>,
    json: crate::JsonMode,
    errors: &mut Vec<String>,
) -> (usize, usize) {
    let mut built = 0usize;
    let mut failed = 0usize;
    for (plan, slot) in plans.iter().zip(results) {
        match slot.into_inner().ok().flatten() {
            Some(Ok(())) => built += 1,
            Some(Err(err)) => {
                failed += 1;
                if json.enabled() {
                    errors.push(crate::report::failure(
                        &err,
                        Some(&plan.output_path.to_string_lossy()),
                    ));
                } else {
                    note(&weavon::ast::join_text!(
                        "target ",
                        plan.target.format,
                        ": ",
                        err.to_string().trim_end()
                    ));
                }
            }
            None => {}
        }
    }
    (built, failed)
}

/// The status line of a run of `total` steps. The label is `verb`, then
/// the count of steps with `noun`, and no step is done yet.
fn steps_status(verb: &str, total: usize, noun: &str) -> crate::terminal::Status {
    crate::terminal::Status {
        label: format!("{verb} {}", crate::terminal::count_of(total, noun)),
        count: Some((0, total)),
        ..crate::terminal::Status::default()
    }
}

fn book_progress_status(cli: &BookCli, targets: usize) -> Option<crate::terminal::Status> {
    (!cli.json_summary && !cli.json.enabled()).then(|| steps_status("Building", targets, "target"))
}

/// Writes the statistics of the persistent cache when `verbose`, and the
/// JSON summary on standard output when `json_summary`.
fn report_cache_and_summary(
    verbose: bool,
    json_summary: bool,
    mode: &str,
    (succeeded, total, failed, errors): (usize, usize, usize, &[String]),
    elapsed_ms: u128,
    output_dir: &str,
    persistent_cache: Option<&PersistentCache>,
) -> CliResult<()> {
    if verbose && let Some(pc) = persistent_cache {
        note(&pc.stats().summary_line());
    }
    if !json_summary {
        return Ok(());
    }
    let mut writer = JsonWriter::new();
    writer.object(|w| {
        w.field_str("mode", mode)
            .field_u64("succeeded", succeeded as u64)
            .field_u64("total", total as u64)
            .field_u64("failed", failed as u64)
            .field_u64("elapsed_ms", u64::try_from(elapsed_ms).unwrap_or(u64::MAX))
            .field_str("output_dir", output_dir)
            .field_bool("cache_enabled", persistent_cache.is_some());
        if !errors.is_empty() {
            crate::report::partial(w);
            w.field("errors", |w| {
                w.array(|w| {
                    for error in errors {
                        w.item_raw(error);
                    }
                });
            });
        }
        if let Some(pc) = persistent_cache {
            let stats = pc.stats();
            w.field("cache", |w| stats.write_json(w));
        }
    });
    crate::write_stdout(weavon_data::concat2(&writer.into_string(), "\n").as_bytes())?;
    Ok(())
}

fn is_html_target(format: &str) -> bool {
    matches!(
        FormatId::from_name(format),
        Some(FormatId::Html | FormatId::Html5 | FormatId::Html4)
    )
}

fn is_self_contained_binary_target(format: &str) -> bool {
    matches!(
        FormatId::from_name(format),
        Some(
            FormatId::Pdf
                | FormatId::Epub
                | FormatId::Epub2
                | FormatId::Epub3
                | FormatId::Docx
                | FormatId::Odt
                | FormatId::Pptx
        )
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "target emission takes the assembled document, config, filters, plan, roots, media, and shared caches"
)]
fn emit_book_target(
    assembled: &Pandoc,
    extensions: Extensions,
    config: &ResolvedConfig,
    filters: &BookFilters,
    plan: &TargetPlan,
    approved_output_root: &Path,
    chapters: &[String],
    chapter_anchors: &[ChapterAnchor],
    project_dir: &str,
    canonical_project_root: &Path,
    reservations: &Mutex<OutputPlanner>,
    sandboxed: bool,
    offline: bool,
    optimize_assets: bool,
    cache: &Arc<BatchCache>,
    book_media: &weavon::MediaBag,
    emitted_asset_urls: &HashSet<String>,
    persistent_cache: Option<&PersistentCache>,
) -> CliResult<BookHashes> {
    let target = &plan.target;
    let out_path = &plan.output_path;
    let mut ctx = book_context(
        project_dir,
        canonical_project_root,
        sandboxed,
        offline,
        cache,
    );
    for (k, v) in book_media.iter() {
        ctx.media.insert(k.clone(), v.clone());
    }
    let mut doc = assembled.clone();
    let format = target.format.as_str();

    if !is_self_contained_binary_target(format)
        && let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty())
    {
        assets::rebase_asset_urls(&mut doc, approved_output_root, parent, emitted_asset_urls);
    }

    expand_target_figures(
        &mut doc,
        format,
        extensions,
        canonical_project_root,
        persistent_cache,
        &mut ctx,
    )?;
    let mut doc = filters.run(doc, target, out_path, extensions, &mut ctx)?;

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            weavon::error::io_error(&parent.to_string_lossy(), "createDirectory", &error)
        })?;
    }

    let syntax_definitions = load_book_syntax_definitions(target, config, &mut ctx)?;

    let bytes = match FormatId::from_name(format) {
        Some(FormatId::Pdf) => {
            let mut opts = WriterOptions::default();
            opts.native_features = true;
            opts.extensions = default_extensions("latex");
            opts.syntax_definitions = syntax_definitions;
            opts.number_sections = target
                .number_sections
                .or(config.number_sections)
                .unwrap_or(false);
            opts.table_of_contents = target.toc.or(config.toc).unwrap_or(false);
            for (k, v) in &config.variables {
                opts.variables
                    .insert(k.as_str(), weavon_templates::Val::text(v.as_str()));
            }
            let preset = target
                .preset
                .as_deref()
                .or_else(|| config.metadata.get("pdf-preset").map(String::as_str))
                .or((chapters.len() > 1).then_some("book"));
            if let Some(p) = preset {
                opts.variables
                    .insert("pdf-preset", weavon_templates::Val::text(p));
                if p.eq_ignore_ascii_case("slides") || p.eq_ignore_ascii_case("beamer") {
                    strip_speaker_notes(&mut doc.blocks);
                }
            }
            let standard = target
                .standard
                .as_deref()
                .or_else(|| config.metadata.get("pdf-standard").map(String::as_str));
            if let Some(s) = standard {
                opts.variables
                    .insert("pdf-standard", weavon_templates::Val::text(s));
            }
            let css_sources: &[String] = if !target.css.is_empty() {
                &target.css
            } else {
                &config.css
            };
            if !css_sources.is_empty() {
                let combined = load_inline_css(target, config, &mut ctx);
                if !combined.trim().is_empty() {
                    opts.variables
                        .insert("pdf-css", weavon_templates::Val::text(combined));
                } else if let Some(first_css) = css_sources.first() {
                    opts.variables
                        .insert("pdf-css", weavon_templates::Val::text(first_css.as_str()));
                }
            }
            let bytes = weavon_pdf::write_embedded_pdf_from_writer_options(&doc, &opts, &mut ctx)?;
            note_diagnostics(&ctx);
            bytes
        }
        Some(FormatId::Html | FormatId::Html5 | FormatId::Html4) => {
            rewrite_book_markdown_links(&mut doc, chapter_anchors);
            if !optimize_assets
                && !sandboxed
                && let Some(out_dir) = out_path.parent().filter(|p| !p.as_os_str().is_empty())
            {
                copy_referenced_local_assets(
                    &mut doc,
                    Path::new(project_dir),
                    out_dir,
                    approved_output_root,
                    &[canonical_project_root.to_path_buf()],
                    reservations,
                )?;
            }
            return render_html_book(&mut doc, config, plan, cache, syntax_definitions, &mut ctx);
        }
        Some(FormatId::Epub | FormatId::Epub3 | FormatId::Epub2) => {
            let epub2 = format == FormatId::Epub2;
            let epub_fmt = if epub2 { "epub2" } else { "epub3" };
            let writer = formats::writer_with_mode(epub_fmt, CompatMode::Native)
                .ok_or_else(|| crate::unknown_writer_err(epub_fmt))?;
            let mut opts = WriterOptions::default();
            opts.native_features = true;
            opts.extensions = default_extensions(epub_fmt);
            opts.syntax_definitions = syntax_definitions;
            opts.table_of_contents = target.toc.or(config.toc).unwrap_or(true);
            opts.number_sections = target
                .number_sections
                .or(config.number_sections)
                .unwrap_or(false);
            let tpl_path = target.template.as_deref().or(config.template.as_deref());
            opts.template = Some(load_cached_template(
                tpl_path,
                epub_fmt,
                cache,
                ctx.limits.max_nesting_depth,
            )?);
            apply_writer_css(&mut opts, target, config);
            writer.write(&doc, &opts, &mut ctx)?.into_bytes()
        }
        _ => {
            let writer = formats::writer_with_mode(format, CompatMode::Native)
                .ok_or_else(|| crate::unknown_writer_err(format))?;
            let mut opts = WriterOptions::default();
            opts.native_features = true;
            opts.extensions = default_extensions(format);
            opts.syntax_definitions = syntax_definitions;
            opts.table_of_contents = target.toc.or(config.toc).unwrap_or(false);
            opts.number_sections = target
                .number_sections
                .or(config.number_sections)
                .unwrap_or(false);
            opts.reference_doc = target
                .reference_doc
                .as_deref()
                .or(config.reference_doc.as_deref())
                .map(Into::into);
            if let Some(tpl_path) = target.template.as_deref().or(config.template.as_deref()) {
                opts.template = Some(load_cached_template(
                    Some(tpl_path),
                    format,
                    cache,
                    ctx.limits.max_nesting_depth,
                )?);
            }
            apply_writer_css(&mut opts, target, config);
            writer.write(&doc, &opts, &mut ctx)?.into_bytes()
        }
    };
    Ok(BookHashes {
        output: write_and_hash(out_path, &bytes)?,
        search: None,
    })
}

fn resolve_book_dir(meta: &weavon::ast::Meta, lang: &str) -> Option<String> {
    if let Some(dir) = meta
        .get("dir")
        .map(|v| stringify_meta(v).into_string())
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
    {
        return Some(dir);
    }
    is_rtl_language(lang).then(|| "rtl".to_owned())
}

#[cfg(test)]
mod tests {
    use super::assemble::book_context_with_user_data;
    use super::files::segment_match;
    use super::folder::output_path;
    use super::html_book::{build_search_index, escape_css_for_style_tag, escape_js_single_quoted};
    use super::output_plan::{AssetCopyGuard, AssetReservation};
    use super::*;

    #[test]
    fn book_progress_is_for_human_diagnostics_only() -> Result<()> {
        let human = scan_build_args(&["--target=all".into()])?;
        let progress = book_progress_status(&human, 1).expect("a book with text diagnostics");
        assert_eq!(progress.label, "Building 1 target");
        assert_eq!(progress.count, Some((0, 1)));
        let json = scan_build_args(&["--target=all".into(), "--diagnostics=json".into()])?;
        assert!(book_progress_status(&json, 1).is_none());
        Ok(())
    }

    #[test]
    fn globs_match_segments_and_double_stars() {
        let matches = |pattern: &str, path: &str| {
            let pattern: Vec<&str> = pattern.split('/').collect();
            let path: Vec<&str> = path.split('/').collect();
            glob_match(&pattern, &path)
        };
        assert!(matches("*.md", "a.md"));
        assert!(!matches("*.md", "sub/a.md"));
        assert!(matches("**/*.md", "a.md"));
        assert!(matches("**/*.md", "x/y/a.md"));
        assert!(matches("x/**", "x/y/z"));
        assert!(matches("a?c.md", "abc.md"));
        assert!(!matches("a?c.md", "ac.md"));
        assert!(!matches("*.md", "a.html"));
        assert!(segment_match("*a*b*", "xaybz"));
        assert!(!segment_match("*a*b", "xaybz"));
    }

    #[test]
    fn globs_split_at_the_first_wildcard() {
        assert_eq!(
            split_glob("docs/**/*.md"),
            ("docs".to_owned(), "**/*.md".to_owned())
        );
        assert_eq!(split_glob("*.md"), (".".to_owned(), "*.md".to_owned()));
        assert_eq!(split_glob("/a/*"), ("/a".to_owned(), "*".to_owned()));
    }

    #[test]
    fn outputs_mirror_the_tree_with_the_format_extension() {
        assert_eq!(output_path("out", "sub/a.md", "html"), "out/sub/a.html");
        assert_eq!(output_path("out", "README", "md"), "out/README.md");
        assert_eq!(output_extension("docusaurus-mdx"), "mdx");
        assert_eq!(output_extension("latex"), "tex");
        assert_eq!(output_extension("docx"), "docx");
        assert_eq!(output_extension("gfm"), "md");
    }

    #[test]
    fn style_and_js_escapers_prevent_tag_breakout() {
        let evil = "body{color:red}</style><script>alert(1)</script></STYLE></StYlE >";
        let escaped = escape_css_for_style_tag(evil);
        assert!(
            !escaped.to_ascii_lowercase().contains("</style"),
            "{escaped}"
        );
        assert!(escaped.contains("<\\/style><script>"), "{escaped}");
        assert!(escaped.contains("<\\/STYLE>"), "{escaped}");
        assert!(escaped.contains("<\\/StYlE >"), "{escaped}");

        let js = escape_js_single_quoted("a'b</script>\\c");
        assert!(!js.contains("</script>"), "{js}");
        assert!(js.contains("\\'") && js.contains("\\u003c"), "{js}");
    }

    #[test]
    fn strip_speaker_notes_removes_notes_divs_recursively() {
        let mut blocks = vec![
            Block::Para(vec![Inline::Str("Slide".into())]),
            Block::div(
                weavon::ast::Attr::new("", vec!["notes".into()], vec![]),
                vec![Block::Para(vec![Inline::Str("Secret note".into())])],
            ),
            Block::div(
                weavon::ast::Attr::new("", vec!["columns".into()], vec![]),
                vec![
                    Block::Para(vec![Inline::Str("Visible".into())]),
                    Block::div(
                        weavon::ast::Attr::new("", vec!["notes".into()], vec![]),
                        vec![Block::Para(vec![Inline::Str("Nested note".into())])],
                    ),
                ],
            ),
        ];
        strip_speaker_notes(&mut blocks);
        let text = stringify_blocks(&blocks).into_string();
        assert!(text.contains("Slide") && text.contains("Visible"), "{text}");
        assert!(
            !text.contains("Secret note") && !text.contains("Nested note"),
            "{text}"
        );
    }

    #[test]
    fn an_untrusted_book_config_with_pdf_css_stops_the_build() {
        use crate::native::config::{Loaded, Trust};
        for in_variables in [false, true] {
            let mut config = ResolvedConfig::default();
            let map = if in_variables {
                &mut config.variables
            } else {
                &mut config.metadata
            };
            map.insert("pdf-css".into(), "evil.css".into());
            let loaded = |trust| Loaded {
                file: weavon::config::ProjectFile {
                    path: "weavon.yaml".into(),
                    bytes: Vec::new(),
                },
                config: config.clone().into(),
                trust,
            };
            let refused =
                apply_book_trust_policy(loaded(Trust::Untrusted(Refusal::NoRecord))).map(|_| ());
            assert!(
                refused.is_err_and(|err| err.to_string().contains("refused to build")),
                "variables: {in_variables}"
            );
            assert!(apply_book_trust_policy(loaded(Trust::NamedFile)).is_ok());
        }
    }

    #[test]
    fn batch_collision_planner_rejects_input_and_llms_txt_overwrites_before_writing() {
        let dir =
            std::env::temp_dir().join(format!("weavon-batch-collision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Case 1: explicit input `guide.md` with `--output-dir <same dir> -t markdown`
        let guide = dir.join("guide.md");
        std::fs::write(&guide, b"ORIGINAL BYTES\n").unwrap();
        let mut settings = Settings {
            to: Some("markdown".into()),
            ..Settings::default()
        };
        settings.native.output_dir = Some(dir.to_string_lossy().into_owned());
        let err =
            run_conversion_batch(settings, vec![guide.to_string_lossy().into_owned()]).unwrap_err();
        assert!(
            err.to_string().contains("would overwrite"),
            "expected overwrite error, got: {err}"
        );
        assert_eq!(std::fs::read(&guide).unwrap(), b"ORIGINAL BYTES\n");

        // Case 2: `llms.md` -> `-t plain --emit-llms-txt` collides with generated `llms.txt`
        let src_dir = dir.join("src");
        let out_dir = dir.join("out");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("llms.md"), "# Index\n").unwrap();
        std::fs::write(src_dir.join("other.md"), "# Other\n").unwrap();
        let mut settings = Settings {
            to: Some("plain".into()),
            ..Settings::default()
        };
        settings.native.output_dir = Some(out_dir.to_string_lossy().into_owned());
        settings.native.emit_llms_txt = true;
        let err = run_conversion_batch(settings, vec![src_dir.to_string_lossy().into_owned()])
            .unwrap_err();
        assert!(
            err.to_string().contains("colliding outputs") && err.to_string().contains("llms.txt"),
            "expected llms.txt collision error, got: {err}"
        );
        assert!(
            !out_dir.exists(),
            "no files or output dir should be written on collision"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn html_book_keeps_unique_footnotes_honors_html4_toc_false_and_output_limits() {
        let dir = std::env::temp_dir().join(format!("weavon-html-book-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out_html5 = dir.join("book5.html");
        let out_html4 = dir.join("book4.html");

        let md = "# Chapter One\n\nBody one.[^a]\n\n[^a]: First note.\n\n# Preface {.unnumbered}\n\nUnnumbered body.\n\n# Chapter Two\n\nBody two.[^b]\n\n[^b]: Second note.\n";
        let mut ctx = native_context();
        let reader = formats::reader_with_mode("markdown", CompatMode::Native).unwrap();
        let mut r_opts = ReaderOptions::default();
        r_opts.extensions = default_extensions("markdown");
        r_opts.native_features = true;
        let mut doc = match reader {
            Reader::Text(r) => r
                .read(
                    &Sources(vec![Source {
                        name: "book.md".into(),
                        text: md.into(),
                    }]),
                    &r_opts,
                    &mut ctx,
                )
                .unwrap(),
            Reader::Binary(_) => unreachable!(),
        };

        let cfg = ResolvedConfig {
            number_sections: Some(true),
            ..ResolvedConfig::default()
        };
        let cache = BatchCache::new();

        // HTML5 with `toc: false`
        let target5 = TargetConfig {
            format: "html5".into(),
            toc: Some(false),
            ..TargetConfig::default()
        };
        let plan5 = TargetPlan {
            target: target5,
            output_path: out_html5.clone(),
            search_path: None,
            search_fetch_name: None,
        };
        render_html_book(&mut doc, &cfg, &plan5, &cache, Vec::new(), &mut ctx).unwrap();
        let html5 = std::fs::read_to_string(&out_html5).unwrap();
        assert_eq!(html5.matches("id=\"fnref1\"").count(), 1, "{html5}");
        assert_eq!(html5.matches("id=\"fnref2\"").count(), 1, "{html5}");
        assert_eq!(html5.matches("id=\"fn1\"").count(), 1, "{html5}");
        assert_eq!(html5.matches("id=\"fn2\"").count(), 1, "{html5}");
        assert!(
            !html5.contains("<nav id=\"book-toc\""),
            "explicit toc: false must omit book TOC: {html5}"
        );

        // HTML4 honors html4 writer (uses <div class="footnotes"> rather than <section id="footnotes">)
        let target4 = TargetConfig {
            format: "html4".into(),
            toc: Some(true),
            ..TargetConfig::default()
        };
        let plan4 = TargetPlan {
            target: target4,
            output_path: out_html4.clone(),
            search_path: None,
            search_fetch_name: None,
        };
        render_html_book(&mut doc, &cfg, &plan4, &cache, Vec::new(), &mut ctx).unwrap();
        let html4 = std::fs::read_to_string(&out_html4).unwrap();
        assert!(
            html4.contains("<div class=\"footnotes"),
            "html4 target must use html4 writer: {html4}"
        );
        assert!(html4.contains("<nav id=\"book-toc\""));

        // Small max_output_size rejects oversized HTML book template rendering
        let mut small_ctx = native_context();
        small_ctx.limits.max_output_size = 64;
        let err = render_html_book(&mut doc, &cfg, &plan5, &cache, Vec::new(), &mut small_ctx)
            .unwrap_err();
        assert!(
            err.to_string().contains("output limit") || err.to_string().contains("limit"),
            "expected output limit error, got: {err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn book_target_cli_options_are_applied_or_explicitly_diagnosed() {
        let args: Vec<String> = [
            "--target",
            "html",
            "--metadata",
            "title=Draft",
            "--from",
            "gfm",
            "--template",
            "custom.html",
            "--toc",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let cli = scan_build_args(&args).unwrap();
        assert_eq!(cli.from.as_deref(), Some("gfm"));
        assert_eq!(cli.template.as_deref(), Some("custom.html"));
        assert_eq!(cli.toc, Some(true));
        assert!(cli.unknown_option.is_none());
        assert!(cli.unsupported_book_option.is_none());

        let mut cfg = ResolvedConfig {
            title: Some("Original".into()),
            ..ResolvedConfig::default()
        };
        apply_book_cli_overrides(&mut cfg, &cli);
        assert_eq!(cfg.title.as_deref(), Some("Draft"));
        assert_eq!(cfg.metadata.get("title").map(String::as_str), Some("Draft"));
        assert_eq!(cfg.from.as_deref(), Some("gfm"));
        assert_eq!(cfg.template.as_deref(), Some("custom.html"));

        // Unsupported option with --target must produce a diagnostic naming the option
        let bad_args: Vec<String> = ["--target", "html", "--to", "latex"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let err = run(&bad_args, crate::JsonMode::Off).unwrap_err();
        assert!(
            err.to_string().contains("--to"),
            "expected error naming --to, got: {err}"
        );

        // Unknown short option with --target must produce a diagnostic naming the option
        let unknown_short: Vec<String> = ["--target", "html", "-z"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let err = run(&unknown_short, crate::JsonMode::Off).unwrap_err();
        assert!(
            err.to_string().contains("-z"),
            "expected error naming -z, got: {err}"
        );
    }

    #[test]
    fn asset_copy_tracker_propagates_failure_and_hardlinks_are_not_collapsed() {
        let dir =
            std::env::temp_dir().join(format!("weavon-asset-dedup-outcome-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src_dir = dir.join("src");
        let out_dir = dir.join("out");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&out_dir).unwrap();
        let approved = resolve_real_path(&out_dir).unwrap();

        let src_logo = src_dir.join("logo.png");
        std::fs::write(&src_logo, b"NEW_LOGO_BYTES").unwrap();
        let real_src = std::fs::canonicalize(&src_logo).unwrap();

        // Pre-existing hardlinked destinations share an inode, so both distinct
        // paths must receive Write reservations rather than collapsing by inode.
        let dest_a = out_dir.join("a.png");
        let dest_b = out_dir.join("b.png");
        std::fs::write(&dest_a, b"STALE_BYTES").unwrap();
        std::fs::hard_link(&dest_a, &dest_b).unwrap();

        let mut planner = OutputPlanner::default();
        let res_a = planner
            .reserve_asset(&dest_a, &real_src, &approved)
            .unwrap();
        assert!(matches!(res_a, AssetReservation::Write(_)));
        let res_b = planner
            .reserve_asset(&dest_b, &real_src, &approved)
            .unwrap();
        assert!(
            matches!(res_b, AssetReservation::Write(_)),
            "distinct hardlinked destination path must not be skipped"
        );

        // Second reservation for the same destination path waits for the first
        // writer's outcome and receives its failure if the write fails.
        let shared_dest = out_dir.join("shared.png");
        let first = planner
            .reserve_asset(&shared_dest, &real_src, &approved)
            .unwrap();
        let second = planner
            .reserve_asset(&shared_dest, &real_src, &approved)
            .unwrap();
        let AssetReservation::Write(writer_tracker) = first else {
            panic!("expected Write reservation for first worker");
        };
        let AssetReservation::Wait(waiter_tracker) = second else {
            panic!("expected Wait reservation for second worker");
        };
        let waiter = std::thread::spawn(move || waiter_tracker.wait());
        let guard = AssetCopyGuard::new(writer_tracker);
        guard.finish(Err("simulated write failure".to_owned()));
        let wait_err = waiter.join().unwrap().unwrap_err();
        assert!(
            wait_err.contains("simulated write failure"),
            "waiting worker should observe failure, got: {wait_err}"
        );

        // Dropping an unfinished guard also wakes waiters with an error.
        let dropped_dest = out_dir.join("dropped.png");
        let AssetReservation::Write(drop_writer) = planner
            .reserve_asset(&dropped_dest, &real_src, &approved)
            .unwrap()
        else {
            panic!("expected Write reservation");
        };
        let AssetReservation::Wait(drop_waiter) = planner
            .reserve_asset(&dropped_dest, &real_src, &approved)
            .unwrap()
        else {
            panic!("expected Wait reservation");
        };
        let guard = AssetCopyGuard::new(drop_writer);
        drop(guard);
        assert!(drop_waiter.wait().is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn book_chapter_anchors_preserve_case_sensitive_fragment_ids() {
        let mut used = HashSet::new();
        let ch1_blocks = vec![
            Block::header(
                1,
                weavon::ast::Attr::new("Intro", vec![], vec![]),
                vec![Inline::Str("Upper".into())],
            ),
            Block::header(
                2,
                weavon::ast::Attr::new("intro", vec![], vec![]),
                vec![Inline::Str("Lower".into())],
            ),
        ];
        let ch2_blocks = ch1_blocks.clone();
        let a1 = collect_chapter_anchor("ch1.md", ".", 0, &ch1_blocks, &mut used);
        let a2 = collect_chapter_anchor("ch2.md", ".", 1, &ch2_blocks, &mut used);

        let mut doc = Pandoc {
            meta: Default::default(),
            blocks: vec![Block::Para(vec![
                Inline::link(
                    weavon::ast::Attr::default(),
                    vec![Inline::Str("Upper".into())],
                    weavon::ast::Target::new("ch2.md#Intro", ""),
                ),
                Inline::Space,
                Inline::link(
                    weavon::ast::Attr::default(),
                    vec![Inline::Str("Lower".into())],
                    weavon::ast::Target::new("ch2.md#intro", ""),
                ),
            ])],
        };
        rewrite_book_markdown_links(&mut doc, &[a1, a2]);
        let Block::Para(inlines) = &doc.blocks[0] else {
            panic!("expected Para");
        };
        let Inline::Link(upper_link) = &inlines[0] else {
            panic!("expected first Link");
        };
        let Inline::Link(lower_link) = &inlines[2] else {
            panic!("expected second Link");
        };
        assert_eq!(upper_link.2.url.as_str(), "#Intro-1");
        assert_eq!(lower_link.2.url.as_str(), "#intro-1");
    }

    #[test]
    fn book_slugify_preserves_unicode_scripts_and_nfc_normalization() {
        assert_eq!(slugify("한국어 제목"), "한국어-제목");
        assert_eq!(slugify("中文标题"), "中文标题");
        assert_eq!(slugify("日本語 テスト"), "日本語-テスト");
        assert_eq!(slugify("العربية"), "العربية");
        assert_eq!(slugify("हिंदी शीर्षक"), "हिंदी-शीर्षक");
        assert_eq!(slugify("ภาษาไทย ดีมาก"), "ภาษาไทย-ดีมาก");
        let nfd_korean = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{116E}\u{11A8}\u{110B}\u{1165}";
        assert_eq!(slugify(nfd_korean), "한국어");
        assert_eq!(slugify("Hello, World!"), "hello-world");
        assert_eq!(slugify("///"), "section");
    }

    #[test]
    fn book_search_index_truncates_by_characters_not_utf8_bytes() {
        let p1 = "中".repeat(150);
        let p2 = "绝密量子算法";
        let doc = Pandoc {
            meta: Default::default(),
            blocks: vec![
                Block::header(
                    1,
                    weavon::ast::Attr::new("zh", vec![], vec![]),
                    vec![Inline::Str("中文".into())],
                ),
                Block::Para(vec![Inline::Str(p1.into())]),
                Block::Para(vec![Inline::Str(p2.into())]),
            ],
        };
        let json = build_search_index(&doc);
        assert!(
            json.contains("绝密量子算法"),
            "second paragraph should fit well within 400 characters: {json}"
        );

        // Hostile base letter + 10,000 combining marks must stay bounded.
        let flood = format!("a{}", "\u{0301}".repeat(10_000));
        let flood_doc = Pandoc {
            meta: Default::default(),
            blocks: vec![
                Block::header(
                    1,
                    weavon::ast::Attr::new("flood", vec![], vec![]),
                    vec![Inline::Str("Flood".into())],
                ),
                Block::Para(vec![Inline::Str(flood.into())]),
            ],
        };
        let flood_json = build_search_index(&flood_doc);
        assert!(
            flood_json.chars().count() < 550,
            "combining mark flood bypassed search.json body cap: {} chars",
            flood_json.chars().count()
        );
    }

    #[test]
    fn book_dir_propagates_explicit_dir_and_inferred_rtl_languages() {
        let mut meta = weavon::ast::Meta::default();
        assert_eq!(resolve_book_dir(&meta, "en"), None);
        assert_eq!(resolve_book_dir(&meta, "ar").as_deref(), Some("rtl"));
        assert_eq!(resolve_book_dir(&meta, "he-IL").as_deref(), Some("rtl"));
        assert_eq!(resolve_book_dir(&meta, "fa").as_deref(), Some("rtl"));
        assert_eq!(resolve_book_dir(&meta, "ur-PK").as_deref(), Some("rtl"));
        // BCP-47 script subtags take precedence over primary language tags.
        assert_eq!(resolve_book_dir(&meta, "he-Latn"), None);
        assert_eq!(resolve_book_dir(&meta, "ar-Latn-EG"), None);
        assert_eq!(resolve_book_dir(&meta, "ug-Cyrl"), None);
        assert_eq!(resolve_book_dir(&meta, "pa-Guru"), None);
        assert_eq!(resolve_book_dir(&meta, "az-Arab").as_deref(), Some("rtl"));
        assert_eq!(resolve_book_dir(&meta, "ku-Arab").as_deref(), Some("rtl"));
        assert_eq!(resolve_book_dir(&meta, "pa-Arab").as_deref(), Some("rtl"));
        assert_eq!(resolve_book_dir(&meta, "ff-Adlm").as_deref(), Some("rtl"));

        meta.0
            .insert("dir".into(), MetaValue::MetaString("ltr".into()));
        assert_eq!(resolve_book_dir(&meta, "ar").as_deref(), Some("ltr"));

        meta.0
            .insert("dir".into(), MetaValue::MetaString("rtl".into()));
        assert_eq!(resolve_book_dir(&meta, "en").as_deref(), Some("rtl"));

        let html_src = crate::cold_text::get(crate::cold_text::BATCH_BOOK_HTML);
        let mut no_partials = |name: &str| -> Result<String> { Err(crate::data_file_err(name)) };
        let tpl = weavon_templates::Template::compile(
            "weavon-book.html",
            html_src,
            128,
            &mut no_partials,
        )
        .unwrap();
        let mut vars = weavon_templates::Context::new();
        vars.insert("title", weavon_templates::Val::text("تقرير"));
        vars.insert("lang", weavon_templates::Val::text("ar"));
        vars.insert("dir", weavon_templates::Val::text("rtl"));
        vars.insert("body", weavon_templates::Val::text("<p>مرحبا</p>"));
        vars.insert("search", weavon_templates::Val::Bool(false));
        vars.insert("custom-css", weavon_templates::Val::text(""));
        let ctx = Context::pure();
        let rendered = ctx.render_template_owned(&tpl, vars, None).unwrap();
        assert!(
            rendered.contains(r#"<html lang="ar" dir="rtl">"#),
            "book HTML must include dir=\"rtl\": {rendered}"
        );
    }

    #[test]
    fn book_context_omits_missing_user_data_dir_without_pdf_font_warnings() {
        let dir = std::env::temp_dir().join(format!(
            "weavon-book-missing-data-dir-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("no-such-user-data-dir");
        let canonical = std::fs::canonicalize(&dir).unwrap();
        let cache = Arc::new(BatchCache::default());
        let mut ctx = book_context_with_user_data(
            &dir.to_string_lossy(),
            &canonical,
            missing.to_string_lossy().into_owned(),
            false,
            true,
            &cache,
        );
        assert!(
            ctx.state.user_data_dir.is_none(),
            "missing user data dir should not be probed by embedded PDF"
        );
        let doc = Pandoc {
            blocks: vec![Block::Para(vec![Inline::Str("Hello book.".into())])],
            ..Default::default()
        };
        let pdf = weavon_pdf::write_embedded_pdf_from_writer_options(
            &doc,
            &weavon::WriterOptions::default(),
            &mut ctx,
        )
        .expect("embedded PDF build");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(pdf.starts_with(b"%PDF-"));
        let font_warnings: Vec<_> = ctx
            .diagnostics()
            .iter()
            .filter(|d| d.code == "W_PDF_FONT_UNAVAILABLE")
            .collect();
        assert!(
            font_warnings.is_empty(),
            "unexpected font policy warnings: {font_warnings:?}"
        );
    }

    #[test]
    fn folder_walk_skips_rendered_siblings_of_sources_and_batch_collisions_name_real_options() {
        let dir = std::env::temp_dir().join(format!("weavon-sn028-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("qs");
        let dist = src.join("dist");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("notes.md"), "# Hello\n\nSome *text*.\n").unwrap();
        std::fs::write(src.join("notes.html"), "<h1>Hello</h1>\n").unwrap();
        std::fs::write(src.join("notes.docx"), b"PK\x03\x04fake").unwrap();

        // Separate output dir: rendered siblings (`notes.html`, `notes.docx`) next to `notes.md`
        // are skipped so `weavon build .` succeeds cleanly.
        let mut settings = Settings::default();
        settings.native.output_dir = Some(dist.to_string_lossy().into_owned());
        settings.native.no_cache = true;
        let code = run_conversion_batch(settings, vec![src.to_string_lossy().into_owned()])
            .expect("Quick Start folder build should succeed");
        assert_eq!(code, 0);
        let html = std::fs::read_to_string(dist.join("notes.html")).unwrap();
        assert!(html.contains("<em>text</em>"), "{html}");

        // Real collision between two markup sources (`notes.md` and `notes.rst`) fails
        // with exit 6 and names real CLI options instead of `output-file`.
        let collide = dir.join("collide");
        let collide_out = dir.join("collide-out");
        std::fs::create_dir_all(&collide).unwrap();
        std::fs::write(collide.join("notes.md"), "# Markdown\n").unwrap();
        std::fs::write(collide.join("notes.rst"), "RST\n===\n").unwrap();
        let mut settings = Settings::default();
        settings.native.output_dir = Some(collide_out.to_string_lossy().into_owned());
        let err = run_conversion_batch(settings, vec![collide.to_string_lossy().into_owned()])
            .unwrap_err();
        assert_eq!(err.exit_code(), 6);
        let msg = err.to_string();
        assert!(msg.contains("colliding outputs"), "{msg}");
        assert!(
            !msg.contains("output-file"),
            "batch collision must not cite nonexistent output-file: {msg}"
        );
        assert!(msg.contains("weavon build '*.md'"), "{msg}");

        // In-place build still protects hand-authored HTML sibling from overwrite.
        let inplace = dir.join("inplace");
        std::fs::create_dir_all(&inplace).unwrap();
        std::fs::write(inplace.join("guide.md"), "# New\n").unwrap();
        std::fs::write(inplace.join("guide.html"), "<h1>Hand Authored</h1>\n").unwrap();
        let mut settings = Settings::default();
        settings.native.output_dir = Some(inplace.to_string_lossy().into_owned());
        let err = run_conversion_batch(settings, vec![inplace.to_string_lossy().into_owned()])
            .unwrap_err();
        assert_eq!(err.exit_code(), 6);
        assert_eq!(
            std::fs::read_to_string(inplace.join("guide.html")).unwrap(),
            "<h1>Hand Authored</h1>\n"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_clean_matches_v030_and_supports_explicit_clean_flags() {
        let dir = std::env::temp_dir().join(format!("weavon-sn044-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let docs = dir.join("docs");
        let out_clean = dir.join("out-clean");
        let out_markup = dir.join("out-markup");
        let out_delete = dir.join("out-delete");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(
            docs.join("page.md"),
            "# Title {#myid .myclass}\n\n[Hello]{.badge} *world*\n",
        )
        .unwrap();

        // 1. Batch `--clean` cleans markup (v0.3.0 parity) for HTML output.
        let args_clean: Vec<String> = [
            docs.to_string_lossy().into_owned(),
            "--output-dir".into(),
            out_clean.to_string_lossy().into_owned(),
            "--clean".into(),
            "--no-cache".into(),
        ]
        .into();
        assert_eq!(run(&args_clean, crate::JsonMode::Off).unwrap(), 0);
        assert_eq!(
            std::fs::read_to_string(out_clean.join("page.html"))
                .unwrap()
                .replace("\r\n", "\n"),
            "<h1>Title</h1>\n<p>Hello <em>world</em></p>\n"
        );

        // 2. Batch `--clean-markup` produces identical cleaned markup.
        let args_markup: Vec<String> = [
            docs.to_string_lossy().into_owned(),
            "--output-dir".into(),
            out_markup.to_string_lossy().into_owned(),
            "--clean-markup".into(),
            "--no-cache".into(),
        ]
        .into();
        assert_eq!(run(&args_markup, crate::JsonMode::Off).unwrap(), 0);
        assert_eq!(
            std::fs::read_to_string(out_markup.join("page.html"))
                .unwrap()
                .replace("\r\n", "\n"),
            "<h1>Title</h1>\n<p>Hello <em>world</em></p>\n"
        );

        // 3. Batch `--clean-output` deletes and rebuilds planned output without stripping markup.
        let args_first: Vec<String> = [
            docs.to_string_lossy().into_owned(),
            "--output-dir".into(),
            out_delete.to_string_lossy().into_owned(),
            "--no-cache".into(),
        ]
        .into();
        assert_eq!(run(&args_first, crate::JsonMode::Off).unwrap(), 0);
        let args_clean_out: Vec<String> = [
            docs.to_string_lossy().into_owned(),
            "--output-dir".into(),
            out_delete.to_string_lossy().into_owned(),
            "--clean-output".into(),
            "--no-cache".into(),
        ]
        .into();
        assert_eq!(run(&args_clean_out, crate::JsonMode::Off).unwrap(), 0);
        let html = std::fs::read_to_string(out_delete.join("page.html")).unwrap();
        assert!(html.contains("class=\"myclass\""), "{html}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
