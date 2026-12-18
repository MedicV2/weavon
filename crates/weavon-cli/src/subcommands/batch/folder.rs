//! The conversion of many input files to an output folder with `--output-dir`.

use super::dep_hash::build_dep_hash_for_batch;
use super::links::rewrite_folder_markdown_links;
use super::*;
use crate::CliResult;

/// Converts each input of a batch with the settings of the command line.
/// `settings.native.output_dir` is the output folder.
///
/// # Errors
///
/// An input that does not exist, or no input, gives [`Error::Option`]. A
/// failed file does not give an error: it gives exit code 1.
pub fn run_conversion_batch(settings: Settings, inputs: Vec<String>) -> Result<i32> {
    run_conversion_batch_inner(settings, inputs, false, false).map_err(Into::into)
}

pub(super) fn run_conversion_batch_inner(
    settings: Settings,
    inputs: Vec<String>,
    clean_output: bool,
    force: bool,
) -> CliResult<i32> {
    refuse_single_output_options(&settings)?;
    let started = Instant::now();
    let output_dir = settings.native.output_dir.clone().unwrap_or_default();
    let approved_output_root = resolve_real_path(Path::new(&output_dir))
        .map_err(|error| weavon::error::io_error(&output_dir, "canonicalize", &error))?;
    let mut inputs = inputs;
    if let Some(files) = &settings.input_files {
        inputs.splice(0..0, files.iter().cloned());
    }
    let to = settings.to.clone().unwrap_or_else(|| "html".to_owned());
    let format = crate::convert::native_format_spec(&to)
        .unwrap_or_else(|| FormatSpec::parse(&to))
        .name;
    let extension = output_extension(&format);
    recover_interrupted_build(&approved_output_root);
    let jobs = expand_inputs(&inputs, Path::new(&output_dir), extension, force)?;
    if jobs.is_empty() {
        return Err(crate::opt_err(
            "weavon: the batch has no input files.\nhint: pass a file, folder, or glob, for example: weavon build .",
        ).into());
    }
    let outputs: Vec<String> = jobs
        .iter()
        .map(|job| output_path(&output_dir, &job.relative, extension))
        .collect();
    let mut planner = OutputPlanner::default();
    let mut protected_inputs: Vec<PathBuf> = Vec::with_capacity(jobs.len());
    for job in &jobs {
        let p = Path::new(&job.input);
        planner.register_input(weavon_data::concat3("input '", &(job.input), "'"), p);
        if let Ok(real) = resolve_real_path(p) {
            protected_inputs.push(real);
        }
    }
    let mut planned_outputs: Vec<PathBuf> = Vec::with_capacity(outputs.len() + 2);
    // The paths as the user names them: a link at an output path stays a link.
    let mut named_outputs: Vec<PathBuf> = outputs.iter().map(PathBuf::from).collect();
    for (job, out) in jobs.iter().zip(&outputs) {
        let resolved = planner.register_output(
            weavon_data::concat3("output for '", &(job.input), "'"),
            Path::new(out),
            &approved_output_root,
            "output",
        )?;
        planned_outputs.push(resolved);
    }
    if settings.native.emit_llms_txt {
        for index_name in ["llms.txt", "llms-full.txt"] {
            let index_path = Path::new(&output_dir).join(index_name);
            let resolved = planner.register_output(
                weavon_data::concat3("generated index '", index_name, "'"),
                &index_path,
                &approved_output_root,
                index_name,
            )?;
            planned_outputs.push(resolved);
            named_outputs.push(index_path);
        }
    }
    let mut record = OutputRecord::load(&approved_output_root);
    record.check_planned(&named_outputs, &protected_inputs, force)?;
    record.prune(&planned_outputs, prune_rule(clean_output))?;
    if clean_output {
        clean_planned_paths(&protected_inputs, &planned_outputs)?;
    }
    let journal = record.begin(&planned_outputs)?;
    let allowed_asset_roots = batch_allowed_asset_roots(&settings, &inputs);
    let threads = worker_count(settings.native.jobs, jobs.len());
    // The workers share each file that more than one conversion reads,
    // such as a template, a CSL style or a bibliography (ADR 32).
    let cache = BatchCache::new();
    let optimizer = batch_asset_optimizer(&settings, &inputs, &approved_output_root);
    let persistent_cache = batch_persistent_cache(&settings);
    let build_dep_hash = persistent_cache
        .as_ref()
        .map(|_| build_dep_hash_for_batch(&settings));
    let reservations = Mutex::new(planner);
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let results: Vec<Mutex<Option<Done>>> = jobs.iter().map(|_| Mutex::new(None)).collect();
    let progress = crate::terminal::progress(
        &settings,
        crate::terminal::Kind::Steps,
        steps_status("Building", jobs.len(), "file"),
    );
    let worker = || {
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(job) = jobs.get(index) else {
                return;
            };
            if let Some(progress) = &progress {
                progress.update(|status| {
                    status.detail.clone_from(&job.relative);
                });
            }
            let done = convert_one(
                &settings,
                job,
                &to,
                &format,
                outputs.at(index),
                &approved_output_root,
                &allowed_asset_roots,
                &reservations,
                &cache,
                optimizer.as_deref(),
                persistent_cache.as_ref(),
                build_dep_hash.as_deref(),
            );
            if done.error.is_none() {
                stop_for_test("WEAVON_TEST_STOP_BEFORE_HASH_LINE");
                journal.written(planned_outputs.at(index), Some(Path::new(&job.input)));
            }
            if done.error.is_some() && !settings.native.keep_going {
                stop.store(true, Ordering::Relaxed);
            }
            if let Some(progress) = &progress {
                progress.step(done.error.is_none());
            }
            if let Ok(mut slot) = results.at(index).lock() {
                *slot = Some(done);
            }
        }
    };
    run_workers(threads, &worker);
    drop(progress);
    let mut converted = 0;
    let mut failed = 0;
    let mut entries = Vec::new();
    let mut written_outputs = Vec::new();
    for ((job, slot), planned_out) in jobs.iter().zip(results).zip(&planned_outputs) {
        match slot.into_inner().ok().flatten() {
            Some(Done { error: None, llms }) => {
                converted += 1;
                entries.extend(llms);
                written_outputs.push((planned_out.clone(), Some(PathBuf::from(&job.input))));
            }
            Some(Done {
                error: Some(error), ..
            }) => {
                failed += 1;
                note(&weavon_data::concat3(&(job.input), ": ", error.trim_end()));
            }
            None => {}
        }
    }
    if settings.native.emit_llms_txt {
        write_llms_txt(&output_dir, &entries)?;
        journal.written(&approved_output_root.join("llms.txt"), None);
        journal.written(&approved_output_root.join("llms-full.txt"), None);
        written_outputs.push((approved_output_root.join("llms.txt"), None));
        written_outputs.push((approved_output_root.join("llms-full.txt"), None));
    }
    if converted > 0 {
        mark_weavon_output_dir(&approved_output_root, None);
    }
    for (path, source) in &written_outputs {
        record.record_written(path, source.as_deref());
    }
    stop_for_test("WEAVON_TEST_STOP_BEFORE_RECORD");
    record.finish();
    if let Some(summary) = optimizer.as_deref().and_then(|o| o.stats().summary_line()) {
        note(&summary);
    }
    let elapsed_ms = started.elapsed().as_millis();
    note_summary(converted, failed, jobs.len(), "files", |counts| {
        weavon::ast::join_text!("Converted ", counts, " in ", elapsed_ms, " ms")
    });
    report_cache_and_summary(
        settings.verbosity == Verbosity::Info,
        settings.native.diagnostics == Some(DiagnosticFormat::Json),
        "batch",
        (converted, jobs.len(), failed),
        elapsed_ms,
        &output_dir,
        persistent_cache.as_deref(),
    )?;
    Ok(i32::from(failed > 0 || converted < jobs.len()))
}

/// Refuses the options that need one output file. The workers run at the
/// same time, so each would overwrite the one report file of the others.
fn refuse_single_output_options(settings: &Settings) -> CliResult<()> {
    if settings.native.loss_report_file.is_some() {
        return Err(crate::opt_err(
            "weavon: --loss-report-file needs one output file, not --output-dir. Use --loss-report to write the report of each file to standard error.",
        ).into());
    }
    if settings.native.depfile.is_some() {
        return Err(
            crate::opt_err("weavon: --depfile needs one conversion, not --output-dir.").into(),
        );
    }
    if settings.native.max_memory.is_some() {
        return Err(crate::opt_err(
            "weavon: --max-memory needs one output file, not --output-dir.",
        )
        .into());
    }
    if !settings.native.outputs.is_empty() {
        return Err(crate::opt_err(
            "weavon: more than one -o needs output files, not --output-dir.",
        )
        .into());
    }
    if settings.native.envelope {
        return Err(crate::opt_err(
            "weavon: --envelope needs -o or standard output, not --output-dir.",
        )
        .into());
    }
    Ok(())
}

fn batch_asset_optimizer(
    settings: &Settings,
    inputs: &[String],
    approved_output_root: &Path,
) -> Option<Arc<AssetOptimizer>> {
    settings.native.optimize_assets.then(|| {
        let max_w = settings
            .native
            .max_image_width
            .unwrap_or(assets::DEFAULT_MAX_IMAGE_WIDTH);
        let read_policy = batch_asset_read_policy(settings, inputs);
        Arc::new(AssetOptimizer::new(
            approved_output_root.join("assets"),
            approved_output_root.to_path_buf(),
            read_policy,
            max_w,
        ))
    })
}

fn batch_persistent_cache(settings: &Settings) -> Option<Arc<PersistentCache>> {
    if settings.sandbox || settings.native.no_cache {
        None
    } else {
        let cache_dir = settings
            .native
            .cache_dir
            .clone()
            .unwrap_or_else(|| DEFAULT_CACHE_DIR.to_owned());
        PersistentCache::open(&cache_dir).map(Arc::new)
    }
}

fn batch_input_roots(inputs: &[String]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push_root = |path: &Path| {
        if let Ok(canonical) = std::fs::canonicalize(path)
            && !roots.contains(&canonical)
        {
            roots.push(canonical);
        }
    };
    for input in inputs {
        if input.contains(['*', '?']) {
            let (base, _) = split_glob(input);
            push_root(Path::new(&base));
        } else {
            let path = Path::new(input);
            if path.is_dir() {
                push_root(path);
            } else {
                let parent = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                push_root(parent);
            }
        }
    }
    roots
}

fn batch_allowed_asset_roots(settings: &Settings, inputs: &[String]) -> Vec<PathBuf> {
    if settings.sandbox {
        return Vec::new();
    }
    let mut roots = batch_input_roots(inputs);
    for dir in &settings.resource_path {
        if !dir.is_empty()
            && let Ok(canonical) = std::fs::canonicalize(Path::new(dir))
            && !roots.contains(&canonical)
        {
            roots.push(canonical);
        }
    }
    roots
}

fn batch_asset_read_policy(settings: &Settings, inputs: &[String]) -> AssetReadPolicy {
    if settings.sandbox {
        return AssetReadPolicy::MediaOnly;
    }
    AssetReadPolicy::ConfinedRoots(batch_allowed_asset_roots(settings, inputs))
}

#[expect(
    clippy::too_many_arguments,
    reason = "batch worker receives settings, job paths, asset policy, and caches"
)]
fn convert_one(
    settings: &Settings,
    job: &Job,
    to: &str,
    target_format: &str,
    output: &str,
    approved_output_root: &Path,
    allowed_asset_roots: &[PathBuf],
    reservations: &Mutex<OutputPlanner>,
    cache: &Arc<BatchCache>,
    optimizer: Option<&AssetOptimizer>,
    persistent_cache: Option<&Arc<PersistentCache>>,
    build_dep_hash: Option<&str>,
) -> Done {
    let mut file_settings = settings.clone();
    file_settings.input_files = None;
    file_settings.output_file = Some(output.to_owned());
    file_settings.to = Some(to.to_owned());
    file_settings.native.output_dir = None;
    let mut document = None;
    let capture = settings.native.emit_llms_txt.then_some(&mut document);
    let source_dir = Path::new(&job.input)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    file_settings.add_resource_path(vec![source_dir.to_string_lossy().into_owned()]);
    let out_dir = Path::new(output)
        .parent()
        .and_then(|p| resolve_real_path(p).ok())
        .unwrap_or_else(|| approved_output_root.to_path_buf());
    let html_output = is_html_target(target_format);
    let copy_local_assets =
        html_output && optimizer.is_none() && !settings.sandbox && !settings.embed_resources;
    let mut post_hook = |doc: &mut Pandoc, ctx: &mut Context| -> Result<()> {
        if html_output {
            rewrite_folder_markdown_links(doc);
        }
        if let Some(opt) = optimizer {
            opt.optimize_document(doc, &source_dir, &out_dir, ctx)?;
        } else if copy_local_assets {
            copy_referenced_local_assets(
                doc,
                &source_dir,
                &out_dir,
                approved_output_root,
                allowed_asset_roots,
                reservations,
            )?;
        }
        Ok(())
    };
    let post_process: Option<crate::convert::PostProcessHook<'_>> =
        if optimizer.is_some() || html_output {
            Some(&mut post_hook)
        } else {
            None
        };
    let mut bytes = None;
    let hooks = crate::convert::RunHooks {
        capture,
        post_process,
        output: (!matches!(target_format.parse(), Ok(weavon::FormatId::Chunkedhtml)))
            .then_some(&mut bytes),
        // Each worker has its own working directory and environment, so a
        // filter of one worker does not change the paths of another worker.
        host: Some(Box::new(CachedHost::new(
            ScopedNativeHost::new(),
            Arc::clone(cache),
        ))),
        process_exits: false,
        loss_report: None,
        diagnostics: None,
        persistent_cache: persistent_cache.cloned(),
        build_dep_hash: build_dep_hash.map(str::to_owned),
    };
    let converted = crate::convert::run_with(file_settings, vec![job.input.clone()], hooks)
        .and_then(|()| match bytes {
            Some(bytes) => write_bytes_atomic(Path::new(output), &bytes),
            None => Ok(()),
        });
    if let Err(error) = converted {
        return Done {
            error: Some(error.to_string()),
            llms: None,
        };
    }
    let llms = match document {
        Some(document) => match llms_entry(settings, job, output, document) {
            Ok(entry) => Some(entry),
            Err(error) => {
                return Done {
                    error: Some(error.to_string()),
                    llms: None,
                };
            }
        },
        None => None,
    };
    Done { error: None, llms }
}

/// Writes the document of the conversion again as clean Markdown for
/// `llms-full.txt`. The file is not read a second time.
fn llms_entry(
    settings: &Settings,
    job: &Job,
    output: &str,
    mut document: Pandoc,
) -> CliResult<LlmsEntry> {
    clean_ast_for_llm(&mut document, settings.native.base_url.as_deref());
    let writer = formats::writer_with_mode("llm-markdown", CompatMode::Native)
        .ok_or_else(|| crate::unknown_writer_err("llm-markdown"))?;
    let mut options = WriterOptions::default();
    options.extensions = default_extensions("llm-markdown");
    options.native_features = true;
    let markdown = match writer.write(&document, &options, &mut native_context())? {
        Output::Text(text) => text.into_string(),
        Output::Binary(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
    };
    let title = match document.meta.0.get("title") {
        Some(MetaValue::MetaInlines(inlines)) => stringify(inlines).into_string(),
        Some(MetaValue::MetaString(text)) => text.to_string(),
        _ => document
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::Header(b) => {
                    let (_, _, inlines) = &**b;
                    Some(stringify(inlines).into_string())
                }
                _ => None,
            })
            .unwrap_or_else(|| file_stem(&job.relative).to_owned()),
    };
    let url = Path::new(output)
        .strip_prefix(settings.native.output_dir.as_deref().unwrap_or_default())
        .map_or_else(|_| output.to_owned(), slash_path);
    Ok(LlmsEntry {
        title,
        url,
        description: None,
        markdown,
    })
}

fn write_llms_txt(output_dir: &str, entries: &[LlmsEntry]) -> CliResult<()> {
    let site = Path::new(output_dir).file_name().map_or_else(
        || "Documentation".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let (index, full) = render_llms_txt(&site, None, entries);
    for (name, text) in [("llms.txt", index), ("llms-full.txt", full)] {
        let path = Path::new(output_dir).join(name);
        write_bytes_atomic(&path, text.as_bytes())?;
    }
    Ok(())
}

pub(super) fn file_stem(relative: &str) -> &str {
    let name = relative.rsplit('/').next().unwrap_or(relative);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

pub(super) fn slash_path(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Returns the output path of a file: the output folder, the relative path,
/// and the extension of the output format in place of the input extension.
/// The path uses `/` on every platform, as the relative paths do.
pub(super) fn output_path(output_dir: &str, relative: &str, extension: &str) -> String {
    let stem = match relative.rsplit_once('.') {
        Some((stem, _)) if !stem.ends_with('/') && !stem.is_empty() => stem,
        _ => relative,
    };
    join(output_dir, &weavon_data::concat3(stem, ".", extension))
}

/// Returns the file extension for an output format.
pub(in crate::subcommands) fn output_extension(format: &str) -> &str {
    match FormatId::from_name(format) {
        Some(
            FormatId::Html
            | FormatId::Html4
            | FormatId::Html5
            | FormatId::Revealjs
            | FormatId::S5
            | FormatId::Slidy
            | FormatId::Slideous
            | FormatId::Dzslides
            | FormatId::Chunkedhtml,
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
        ) => "md",
        Some(FormatId::DocusaurusMdx) => "mdx",
        Some(FormatId::Latex | FormatId::Beamer | FormatId::Context) => "tex",
        Some(FormatId::Plain | FormatId::Ansi) => "txt",
        Some(FormatId::Epub | FormatId::Epub2 | FormatId::Epub3) => "epub",
        Some(FormatId::Typst) => "typ",
        Some(FormatId::Asciidoc | FormatId::Asciidoctor | FormatId::AsciidocLegacy) => "adoc",
        Some(FormatId::Mediawiki) => "wiki",
        Some(FormatId::Man) => "1",
        Some(FormatId::Texinfo) => "texi",
        Some(
            FormatId::Docbook
            | FormatId::Docbook4
            | FormatId::Docbook5
            | FormatId::Jats
            | FormatId::JatsArchiving
            | FormatId::JatsArticleauthoring
            | FormatId::JatsPublishing
            | FormatId::Tei,
        ) => "xml",
        _ => format,
    }
}

/// Expands the inputs to files. A folder gives its document files; a glob
/// pattern gives the files that match it.
fn expand_inputs(
    inputs: &[String],
    output_dir: &Path,
    target_extension: &str,
    force: bool,
) -> CliResult<Vec<Job>> {
    let skip = resolve_real_path(output_dir).ok();
    let record = skip.as_deref().map(OutputRecord::load);
    let mut jobs = Vec::new();
    // The file inputs, by job index. They keep their path below the
    // longest common folder of all file inputs.
    let mut files: Vec<(usize, String)> = Vec::new();
    for input in inputs {
        if input.contains(['*', '?']) {
            let (base, pattern) = split_glob(input);
            let mut found = Vec::new();
            walk(Path::new(&base), "", skip.as_deref(), &mut found);
            let pattern = weavon::shared::nfc(&pattern);
            let pattern: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
            for relative in found {
                let name = weavon::shared::nfc(&relative);
                let parts: Vec<&str> = name.split('/').collect();
                if glob_match(&pattern, &parts) {
                    jobs.push(Job {
                        input: join(&base, &relative),
                        relative,
                    });
                }
            }
            continue;
        }
        let path = Path::new(input);
        if path.is_dir() {
            let mut found = Vec::new();
            walk(path, "", skip.as_deref(), &mut found);
            let docs: Vec<String> = found
                .into_iter()
                .filter(|relative| has_document_extension(relative))
                .collect();
            let mut source_by_stem: HashMap<String, String> = HashMap::new();
            for relative in &docs {
                if file_extension(relative)
                    .is_some_and(|ext| !is_rendered_output_extension(&ext.to_ascii_lowercase()))
                    && let Some(stem) = relative_stem_key(relative)
                {
                    source_by_stem
                        .entry(stem)
                        .or_insert_with(|| join(input, relative));
                }
            }
            let output_dir_str = output_dir.to_string_lossy();
            for relative in docs {
                let full = join(input, &relative);
                let ext_lower = file_extension(&relative).map(str::to_ascii_lowercase);
                let is_target_ext = ext_lower
                    .as_deref()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(target_extension));
                let planned = output_path(&output_dir_str, &relative, target_extension);
                let in_place = lexical_path(&full) == lexical_path(&planned);
                // Skip prior Weavon build outputs already tracked in this output dir
                // during in-place rebuilds so they are not re-read as inputs.
                if is_target_ext
                    && in_place
                    && is_generated_weavon_output(Path::new(&full), record.as_ref())
                {
                    continue;
                }
                // When a folder holds a markup source alongside rendered outputs of
                // the same stem (for example `notes.md` with `notes.html` and
                // `notes.docx`), skip those rendered siblings unless writing to
                // `output_dir` would overwrite them in place, and always report
                // each skipped file on stderr.
                if ext_lower
                    .as_deref()
                    .is_some_and(is_rendered_output_extension)
                    && let Some(source) =
                        relative_stem_key(&relative).and_then(|stem| source_by_stem.get(&stem))
                    && (force || !in_place)
                {
                    note(&format!(
                        "skipped '{full}' because source '{source}' writes to the same output; pass '{full}' as an explicit input to convert it"
                    ));
                    continue;
                }
                jobs.push(Job {
                    input: full,
                    relative,
                });
            }
        } else if path.is_file() {
            files.push((jobs.len(), input.clone()));
            jobs.push(Job {
                input: input.clone(),
                relative: String::new(),
            });
        } else {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon: the input '{input}' is not a file, a folder or a glob pattern that matches files."
            )).into());
        }
    }
    for ((index, _), relative) in files.iter().zip(relative_paths(&files)) {
        jobs[*index].relative = relative;
    }
    let mut unique = std::collections::HashSet::new();
    jobs.retain(|job| unique.insert(lexical_path(&job.input)));
    Ok(jobs)
}

/// True when `path` is an earlier Weavon output. With a record, only a file
/// that the record lists with its current hash counts.
fn is_generated_weavon_output(path: &Path, record: Option<&OutputRecord>) -> bool {
    match record {
        Some(record) if record.found() => {
            matches!(record.state_of(path), Ok(Existing::Unchanged))
        }
        _ => is_generated_weavon_html(path),
    }
}

/// Ends a debug build at a named point, so the command tests can model a
/// build that stops there. A release build has no such point.
fn stop_for_test(variable: &str) {
    #[cfg(debug_assertions)]
    if std::env::var_os(variable).is_some() {
        std::process::exit(70);
    }
    #[cfg(not(debug_assertions))]
    let _ = variable;
}

pub(super) fn prune_rule(clean_output: bool) -> Prune {
    if clean_output {
        Prune::NotPlanned
    } else {
        Prune::SourceGone
    }
}

fn is_generated_weavon_html(path: &Path) -> bool {
    use std::io::Read as _;
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = Vec::with_capacity(2048);
    if file.take(2048).read_to_end(&mut head).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&head);
    text.contains("<meta name=\"generator\" content=\"weavon ") || text.contains("id=\"book-toc\"")
}

fn clean_planned_paths(input_paths: &[PathBuf], outputs: &[PathBuf]) -> CliResult<()> {
    let input_set: HashSet<String> = input_paths
        .iter()
        .map(|p| p.to_string_lossy().to_lowercase())
        .collect();
    for path in outputs {
        if input_set.contains(&path.to_string_lossy().to_lowercase()) {
            continue;
        }
        match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_dir() => {
                if let Err(error) = std::fs::remove_file(path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(weavon::error::io_error(
                        &path.to_string_lossy(),
                        "removeFile",
                        &error,
                    )
                    .into());
                }
            }
            _ => {}
        }
    }
    Ok(())
}
