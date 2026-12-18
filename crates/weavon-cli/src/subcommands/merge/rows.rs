//! The plan of each row of the dataset and the summary of the results.

use super::*;
use crate::CliResult;
use weavon::ast::slicing::SliceExt as _;

/// Pre-validated execution plan for one dataset row.
pub(super) struct RowPlan {
    pub(super) index: usize,
    pub(super) relative: String,
    pub(super) display_path: String,
    pub(super) output_path: PathBuf,
    pub(super) target_format: String,
    pub(super) stem: String,
}

/// Planned row outcome before parallel rendering (`Failed` is only emitted
/// under `--keep-going` so valid rows still render).
pub(super) enum PlannedRow {
    Ready(RowPlan),
    Failed(RowResult),
}

/// Outcome of rendering one dataset row.
#[derive(Clone, Debug)]
pub(super) struct RowResult {
    pub(super) index: usize,
    pub(super) display_path: String,
    pub(super) relative: String,
    pub(super) format: String,
    pub(super) bytes: usize,
    pub(super) error: Option<Error>,
}

impl RowPlan {
    pub(super) fn result(&self, bytes: usize, error: Option<Error>) -> RowResult {
        RowResult {
            index: self.index,
            display_path: self.display_path.clone(),
            relative: self.relative.clone(),
            format: self.target_format.clone(),
            bytes,
            error,
        }
    }
}

impl PlannedRow {
    /// The result of a row with no output. A failed plan keeps its own error.
    pub(super) fn error_result(&self, message: &str) -> RowResult {
        match self {
            Self::Ready(plan) => plan.result(0, Some(Error::ShouldNeverHappen(message.into()))),
            Self::Failed(result) => result.clone(),
        }
    }
}

/// Renders the template of each row with no folder and no file write, so
/// `--dry-run` finds each error of the template.
pub(super) fn dry_run_results(
    planned_rows: &[PlannedRow],
    rows: &[MergeRow],
    defaults: Option<&MergeRow>,
    compiled_doc: &CompiledTemplate,
    cli: &MergeCli,
) -> CliResult<Vec<RowResult>> {
    let mut dry_results = Vec::with_capacity(planned_rows.len());
    for planned in planned_rows {
        match planned {
            PlannedRow::Failed(result) => dry_results.push(result.clone()),
            PlannedRow::Ready(plan) => {
                let row = rows.at(plan.index);
                let render_res = compiled_doc.render_tracking(
                    RowContext {
                        row,
                        defaults,
                        index: plan.index,
                        total: rows.len(),
                    },
                    MAX_RENDERED_BYTES,
                );
                let checked = render_res.and_then(|(rendered, missing)| {
                    handle_missing_placeholders(plan.index, &missing, cli.strict)?;
                    Ok(rendered)
                });
                match checked {
                    Ok(rendered) => dry_results.push(plan.result(rendered.len(), None)),
                    Err(err) if cli.keep_going => {
                        dry_results.push(plan.result(0, Some(err.into())));
                    }
                    Err(err) => return Err(err),
                }
            }
        }
    }
    Ok(dry_results)
}

pub(super) fn handle_missing_placeholders(
    row_index: usize,
    missing: &[String],
    strict: bool,
) -> CliResult<()> {
    if missing.is_empty() {
        return Ok(());
    }
    let joined = missing.join(", ");
    if strict {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: row {}: undefined placeholder(s): {joined}.",
            row_index + 1
        ))
        .into());
    }
    note(&format!(
        "[WARNING] weavon merge: row {}: undefined placeholder(s): {joined}",
        row_index + 1
    ));
    Ok(())
}

/// Renders and validates all output paths, preventing path traversal, symlink
/// escapes, input overwrites, file-vs-directory conflicts, and filename
/// collisions across rows.
#[expect(
    clippy::too_many_arguments,
    reason = "row planning validates rows, defaults, filename template, root paths, protected inputs, and target options"
)]
pub(super) fn plan_rows(
    rows: &[MergeRow],
    defaults: Option<&MergeRow>,
    compiled_filename: &CompiledTemplate,
    output_dir_display: &str,
    approved_output_root: &Path,
    protected_inputs: &[PathBuf],
    explicit_to: Option<&str>,
    pdf_engine: &str,
    sandbox: bool,
    strict: bool,
    keep_going: bool,
) -> CliResult<Vec<PlannedRow>> {
    let mut plans = Vec::with_capacity(rows.len());
    let mut seen_real: HashMap<String, usize> = HashMap::with_capacity(rows.len());
    let mut seen_files: HashMap<String, usize> = HashMap::with_capacity(rows.len());
    let mut seen_dirs: HashMap<String, usize> = HashMap::new();
    let mut seen_ci_files: HashMap<String, usize> = HashMap::with_capacity(rows.len());
    let mut seen_ci_dirs: HashMap<String, usize> = HashMap::new();
    let mut warned_ext_conflict = false;

    for (index, row) in rows.iter().enumerate() {
        let planned = (|| -> Result<RowPlan> {
            let (raw_rel, missing) = compiled_filename.render_tracking(
                RowContext {
                    row,
                    defaults,
                    index,
                    total: rows.len(),
                },
                MAX_FILENAME_BYTES,
            )?;
            handle_missing_placeholders(index, &missing, strict)?;
            let rel = validate_relative_filename(&raw_rel, index)?;
            let real = verify_output_confinement(approved_output_root, &rel, index)?;

            if is_protected_input(&real, protected_inputs) {
                return Err(crate::opt_err_fmt(format_args!(
                    "weavon merge: row {}: rendered filename '{rel}' would overwrite an input file.",
                    index + 1
                )));
            }
            let real_key = real.to_string_lossy().into_owned();
            if let Some(&prev_idx) = seen_real.get(&real_key) {
                return Err(crate::opt_err_fmt(format_args!(
                    "weavon merge: duplicate output filename '{rel}' for rows {} and {}; include a unique field or {{{{@index}}}} in --filename.",
                    prev_idx + 1,
                    index + 1
                )));
            }
            check_path_conflicts(&rel, &rel, index, &seen_files, &seen_dirs, false)?;

            #[cfg(any(target_os = "macos", windows))]
            let folded = {
                let folded = rel.to_lowercase();
                check_path_conflicts(&folded, &rel, index, &seen_ci_files, &seen_ci_dirs, true)?;
                folded
            };
            #[cfg(not(any(target_os = "macos", windows)))]
            let _ = (&mut seen_ci_files, &mut seen_ci_dirs);

            let target_format = match explicit_to {
                Some(fmt) => fmt.to_owned(),
                None => format_from_extension(&rel).unwrap_or("html").to_owned(),
            };
            let target_spec = parse_format_spec(&target_format)?;
            validate_target_format(&target_spec.name, pdf_engine, sandbox)?;

            // All path, collision, and target validations succeeded: commit reservations.
            commit_path_reservation(&rel, index, &mut seen_files, &mut seen_dirs);
            #[cfg(any(target_os = "macos", windows))]
            commit_path_reservation(&folded, index, &mut seen_ci_files, &mut seen_ci_dirs);
            seen_real.insert(real_key, index);

            if let Some(fmt) = explicit_to
                && !warned_ext_conflict
                && let Some(ext_fmt) = format_from_extension(&rel)
                && format_family(ext_fmt) != format_family(&target_spec.name)
            {
                warned_ext_conflict = true;
                note(&format!(
                    "[WARNING] weavon merge: --to {fmt} conflicts with filename extension of '{rel}' (expected '{ext_fmt}')."
                ));
            }

            let display_path = join_display_path(output_dir_display, &rel);
            let stem = Path::new(&rel)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("document")
                .to_owned();

            Ok(RowPlan {
                index,
                relative: rel,
                display_path,
                output_path: real,
                target_format,
                stem,
            })
        })();

        match planned {
            Ok(plan) => plans.push(PlannedRow::Ready(plan)),
            Err(err) if keep_going => plans.push(PlannedRow::Failed(RowResult {
                index,
                relative: weavon::ast::join_text!("row-", index + 1),
                display_path: join_display_path(
                    output_dir_display,
                    &weavon::ast::join_text!("row-", index + 1),
                ),
                format: explicit_to.unwrap_or("unknown").to_owned(),
                bytes: 0,
                error: Some(err),
            })),
            Err(err) => return Err(err.into()),
        }
    }

    Ok(plans)
}

pub(super) fn emit_summary(
    results: &[RowResult],
    total_planned: usize,
    output_dir: &str,
    dry_run: bool,
    json: crate::JsonMode,
    started: Instant,
) -> CliResult<i32> {
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let total = total_planned;
    let rendered = results.iter().filter(|r| r.error.is_none()).count();
    let error_count = results.iter().filter(|r| r.error.is_some()).count();
    let failed = if error_count == 0 && rendered < total {
        total.saturating_sub(rendered)
    } else {
        error_count
    };

    if json.enabled() {
        for item in results {
            if let Some(error) = &item.error {
                crate::report::failure(error, Some(&item.display_path));
            }
        }
    }
    if json == crate::JsonMode::Output {
        let mut out = JsonWriter::pretty(2);
        out.object(|w| {
            w.field_usize("rendered", rendered)
                .field_usize("failed", failed)
                .field_usize("total", total)
                .field_bool("dry_run", dry_run)
                .field_str("output_dir", output_dir)
                .field_u64("elapsed_ms", elapsed_ms)
                .field("files", |w| {
                    w.array(|w| {
                        for item in results.iter().filter(|r| r.error.is_none()) {
                            w.item(|w| {
                                w.object(|w| {
                                    w.field_usize("index", item.index)
                                        .field_str("path", &item.display_path)
                                        .field_str("relative", &item.relative)
                                        .field_str("format", &item.format)
                                        .field_usize("bytes", item.bytes);
                                });
                            });
                        }
                    });
                });
            if error_count > 0 {
                crate::report::partial(w);
                w.field("errors", |w| {
                    w.array(|w| {
                        for item in results {
                            let Some(error) = &item.error else { continue };
                            let message = error.message();
                            w.item(|w| {
                                w.object(|w| {
                                    w.field_usize("index", item.index)
                                        .field_str("path", &item.display_path)
                                        .field_str("error", &message);
                                    error
                                        .record(&message, Some(&item.display_path))
                                        .write_fields(w);
                                });
                            });
                        }
                    });
                });
            }
        });
        let mut text = out.into_string();
        text.push('\n');
        write_output(None, text.as_bytes())?;
    } else if dry_run {
        let mut text = String::new();
        for item in results {
            let _ = writeln!(text, "{}", item.display_path);
        }
        write_output(None, text.as_bytes())?;
        if !json.enabled() {
            note(&format!(
                "Dry run: planned {rendered}/{total} documents into {output_dir} in {elapsed_ms} ms"
            ));
        }
    } else if !json.enabled() {
        for item in results {
            if let Some(err) = &item.error {
                note(&format!(
                    "row {} ({}): {}",
                    item.index + 1,
                    item.relative,
                    err.to_string().trim_end()
                ));
            }
        }
        note(&format!(
            "Merged {rendered}/{total} documents ({failed} failed) into {output_dir} in {elapsed_ms} ms"
        ));
    }

    Ok(i32::from(failed > 0 || rendered < total))
}
