//! The output paths of a book target and the copies of its assets.

use super::*;
use crate::CliResult;
use crate::subcommands::output_record::Journal;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(not(unix))]
    _never: std::convert::Infallible,
}

#[cfg(unix)]
fn file_identity(path: &Path) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| FileIdentity {
        dev: m.dev(),
        ino: m.ino(),
    })
}

#[cfg(not(unix))]
fn file_identity(_path: &Path) -> Option<FileIdentity> {
    None
}

/// Completion state of a shared asset copy.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AssetCopyState {
    InProgress,
    Succeeded,
    Failed(String),
}

/// Coordinates workers that reference the same copied asset destination.
pub(super) struct AssetCopyTracker {
    state: Mutex<AssetCopyState>,
    condvar: Condvar,
}

impl AssetCopyTracker {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(AssetCopyState::InProgress),
            condvar: Condvar::new(),
        }
    }

    pub(super) fn finish(&self, result: std::result::Result<(), String>) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = match result {
            Ok(()) => AssetCopyState::Succeeded,
            Err(msg) => AssetCopyState::Failed(msg),
        };
        self.condvar.notify_all();
    }

    pub(super) fn wait(&self) -> std::result::Result<(), String> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            match &*guard {
                AssetCopyState::InProgress => {
                    guard = self
                        .condvar
                        .wait(guard)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                AssetCopyState::Succeeded => return Ok(()),
                AssetCopyState::Failed(msg) => return Err(msg.clone()),
            }
        }
    }
}

/// Ensures waiting workers wake up with an error if the copying worker unwinds.
pub(super) struct AssetCopyGuard {
    tracker: Arc<AssetCopyTracker>,
    completed: bool,
}

impl AssetCopyGuard {
    pub(super) fn new(tracker: Arc<AssetCopyTracker>) -> Self {
        Self {
            tracker,
            completed: false,
        }
    }

    pub(super) fn finish(mut self, result: std::result::Result<(), String>) {
        self.completed = true;
        self.tracker.finish(result);
    }
}

impl Drop for AssetCopyGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.tracker
                .finish(Err("asset copy interrupted before completion".to_owned()));
        }
    }
}

/// Outcome of reserving a copied asset destination in [`OutputPlanner`].
pub(super) enum AssetReservation {
    /// Caller owns this destination and should write the asset bytes and complete the tracker.
    Write(Arc<AssetCopyTracker>),
    /// Identical source file was already reserved for this destination; wait for completion.
    Wait(Arc<AssetCopyTracker>),
}

/// Shared build output planner that reserves all inputs, document outputs,
/// generated index files (`search.json`, `llms.txt`, `llms-full.txt`), and
/// copied local assets so parallel workers never overwrite one another.
#[derive(Default)]
pub(super) struct OutputPlanner {
    book_mode: bool,
    inputs_by_path: Vec<(String, String, PathBuf)>,
    inputs_by_id: Vec<(FileIdentity, String, PathBuf)>,
    outputs_by_path: Vec<(String, String)>,
    outputs_by_id: Vec<(FileIdentity, String)>,
    assets_by_path: Vec<(String, PathBuf, Arc<AssetCopyTracker>)>,
}

impl OutputPlanner {
    fn for_book() -> Self {
        Self {
            book_mode: true,
            ..Self::default()
        }
    }

    pub(super) fn register_input(&mut self, role: String, path: &Path) {
        let resolved = resolve_real_path(path).unwrap_or_else(|_| path.to_path_buf());
        let key = resolved.to_string_lossy().to_lowercase();
        if !self.inputs_by_path.iter().any(|(k, _, _)| *k == key) {
            self.inputs_by_path
                .push((key, role.clone(), resolved.clone()));
        }
        if let Some(id) = file_identity(&resolved).or_else(|| file_identity(path))
            && !self.inputs_by_id.iter().any(|(fid, _, _)| *fid == id)
        {
            self.inputs_by_id.push((id, role, resolved));
        }
    }

    pub(super) fn register_output(
        &mut self,
        role: String,
        path: &Path,
        approved_root: &Path,
        label: &str,
    ) -> CliResult<PathBuf> {
        let resolved = ensure_within_root(approved_root, path, label, &path.to_string_lossy())?;
        if resolved == approved_root {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: {role} '{}' cannot overwrite output-dir itself",
                path.display()
            ))
            .into());
        }
        let key = resolved.to_string_lossy().to_lowercase();
        let id = file_identity(&resolved).or_else(|| file_identity(path));
        if let Some((in_role, in_path)) = self
            .inputs_by_path
            .iter()
            .find(|(k, _, _)| *k == key)
            .map(|(_, r, p)| (r, p))
            .or_else(|| {
                id.and_then(|fid| {
                    self.inputs_by_id
                        .iter()
                        .find(|(i, _, _)| *i == fid)
                        .map(|(_, r, p)| (r, p))
                })
            })
        {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: {role} '{}' would overwrite {in_role} '{}'",
                resolved.display(),
                in_path.display()
            ))
            .into());
        }
        if let Some(prev) = self
            .outputs_by_path
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, r)| r)
            .or_else(|| {
                id.and_then(|fid| {
                    self.outputs_by_id
                        .iter()
                        .find(|(i, _)| *i == fid)
                        .map(|(_, r)| r)
                })
            })
        {
            let guidance = if self.book_mode {
                "Rename a target or set distinct `output-file` values in weavon.yaml."
            } else {
                "Rename an input file, or pass explicit input paths or a glob (for example: weavon build '*.md')."
            };
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: colliding outputs — {prev} and {role} both write to '{}'. {guidance}",
                resolved.display()
            )).into());
        }
        if let Some((_, existing)) = self.outputs_by_path.iter_mut().find(|(k, _)| *k == key) {
            *existing = role.clone();
        } else {
            self.outputs_by_path.push((key, role.clone()));
        }
        if let Some(fid) = id {
            if let Some((_, existing)) = self.outputs_by_id.iter_mut().find(|(i, _)| *i == fid) {
                *existing = role;
            } else {
                self.outputs_by_id.push((fid, role));
            }
        }
        Ok(resolved)
    }

    pub(super) fn reserve_asset(
        &mut self,
        dest: &Path,
        real_src: &Path,
        approved_root: &Path,
    ) -> CliResult<AssetReservation> {
        let resolved =
            ensure_within_root(approved_root, dest, "copied asset", &dest.to_string_lossy())?;
        if resolved == approved_root {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: copied asset '{}' cannot overwrite output-dir itself",
                dest.display()
            ))
            .into());
        }
        let key = resolved.to_string_lossy().to_lowercase();
        let id = file_identity(&resolved).or_else(|| file_identity(dest));
        if let Some((in_role, in_path)) = self
            .inputs_by_path
            .iter()
            .find(|(k, _, _)| *k == key)
            .map(|(_, r, p)| (r, p))
            .or_else(|| {
                id.and_then(|fid| {
                    self.inputs_by_id
                        .iter()
                        .find(|(i, _, _)| *i == fid)
                        .map(|(_, r, p)| (r, p))
                })
            })
        {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: copied asset '{}' would overwrite {in_role} '{}'",
                resolved.display(),
                in_path.display()
            ))
            .into());
        }
        if let Some((_, prev_src, tracker)) = self.assets_by_path.iter().find(|(k, _, _)| *k == key)
        {
            if prev_src == real_src {
                return Ok(AssetReservation::Wait(Arc::clone(tracker)));
            }
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: colliding assets, '{}' and '{}' both copy to '{}'.",
                prev_src.display(),
                real_src.display(),
                resolved.display()
            ))
            .into());
        }
        if let Some(prev) = self
            .outputs_by_path
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, r)| r)
        {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: copied asset '{}' collides with {prev}.",
                resolved.display()
            ))
            .into());
        }
        let role = weavon::ast::join_text!("copied asset '", real_src.display(), "'");
        let tracker = Arc::new(AssetCopyTracker::new());
        self.outputs_by_path.push((key.clone(), role));
        self.assets_by_path
            .push((key, real_src.to_path_buf(), Arc::clone(&tracker)));
        Ok(AssetReservation::Write(tracker))
    }
}

/// Computes and validates all target output paths and HTML search index paths
/// for containment inside `approved_output_root` and zero collisions BEFORE
/// any worker spawns.
pub(super) fn plan_target_outputs(
    output_dir: &str,
    approved_output_root: &Path,
    config: &ResolvedConfig,
    targets: &[TargetConfig],
    chapters: &[String],
    input_paths: &[PathBuf],
) -> CliResult<(Vec<TargetPlan>, OutputPlanner, Vec<PathBuf>)> {
    let is_multi_chapter = chapters.len() > 1;
    let html_search_count = targets
        .iter()
        .filter(|t| {
            is_html_target(&t.format) && t.search.or(config.search).unwrap_or(is_multi_chapter)
        })
        .count();

    let mut plans = Vec::with_capacity(targets.len());
    // The paths as the user names them: a link at an output path stays a link.
    let mut named_outputs = Vec::with_capacity(targets.len());
    let mut planner = OutputPlanner::for_book();
    for path in input_paths {
        planner.register_input("an input file".to_owned(), path);
    }

    for target in targets {
        let dest = if let Some(custom) = &target.output_file {
            if custom.is_empty()
                || Path::new(custom).is_absolute()
                || custom.starts_with('/')
                || custom.starts_with('\\')
            {
                return Err(crate::opt_err_fmt(format_args!(
                    "weavon build: target '{}' output-file '{custom}' must be a relative path inside output-dir",
                    target.format
                )).into());
            }
            Path::new(output_dir).join(custom)
        } else {
            PathBuf::from(target_output_path(output_dir, config, target, chapters))
        };

        let resolved_out = planner.register_output(
            weavon_data::concat3("target '", &(target.format), "' output"),
            &dest,
            approved_output_root,
            &weavon_data::concat3("target '", &(target.format), "' output-file"),
        )?;
        named_outputs.push(dest.clone());

        let enable_search = is_html_target(&target.format)
            && target.search.or(config.search).unwrap_or(is_multi_chapter);
        let (search_path, search_fetch_name) = if enable_search {
            let fetch_name = if html_search_count <= 1 {
                "search.json".to_owned()
            } else {
                let stem = resolved_out
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("index");
                weavon_data::concat2(stem, ".search.json")
            };
            let search_dest = dest
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new(output_dir))
                .join(&fetch_name);
            let resolved_search = planner.register_output(
                weavon_data::concat3("target '", &(target.format), "' search index"),
                &search_dest,
                approved_output_root,
                &weavon_data::concat3("target '", &(target.format), "' search index"),
            )?;
            named_outputs.push(search_dest);
            (Some(resolved_search), Some(fetch_name))
        } else {
            (None, None)
        };

        plans.push(TargetPlan {
            target: target.clone(),
            output_path: resolved_out,
            search_path,
            search_fetch_name,
        });
    }
    Ok((plans, planner, named_outputs))
}

/// Cleans previous planned target outputs when `--clean` is passed in book mode.
///
/// Only removes planned target output files and search indexes (never wiping
/// unrelated user files, symlinks, or source images that live in `output-dir`).
pub(super) fn clean_book_outputs(input_paths: &[PathBuf], plans: &[TargetPlan]) -> CliResult<()> {
    let input_set: HashSet<String> = input_paths
        .iter()
        .map(|p| p.to_string_lossy().to_lowercase())
        .collect();
    for plan in plans {
        for path in std::iter::once(&plan.output_path).chain(plan.search_path.iter()) {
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
    }
    Ok(())
}

fn target_output_path(
    output_dir: &str,
    config: &ResolvedConfig,
    target: &TargetConfig,
    chapters: &[String],
) -> String {
    if let Some(custom) = &target.output_file {
        return join(output_dir, custom);
    }
    if matches!(
        FormatId::from_name(target.format.as_str()),
        Some(FormatId::Html | FormatId::Html5 | FormatId::Html4)
    ) {
        return join(output_dir, "index.html");
    }
    let stem = if let Some(out) = &config.output_file {
        file_stem(out)
    } else if chapters.len() == 1 {
        file_stem(&chapters[0])
    } else {
        "book"
    };
    let ext = output_extension(&target.format);
    join(output_dir, &weavon_data::concat3(stem, ".", ext))
}

/// Loads the output record of the book, checks and prunes it for the
/// planned outputs, and starts the journal of the build.
pub(super) fn begin_book_record(
    cli: &BookCli,
    plans: &[TargetPlan],
    named_book_outputs: &[PathBuf],
    input_paths: &[PathBuf],
    approved_output_root: &Path,
) -> CliResult<(OutputRecord, Journal)> {
    let planned_book_outputs: Vec<PathBuf> = plans
        .iter()
        .flat_map(|p| std::iter::once(p.output_path.clone()).chain(p.search_path.clone()))
        .collect();
    recover_interrupted_build(approved_output_root);
    let mut record = OutputRecord::load(approved_output_root);
    record.check_planned(named_book_outputs, input_paths, cli.force)?;

    if cli.clean {
        note(
            "[WARNING] weavon build: '--clean' is deprecated; use '--clean-output' to delete build outputs or '--clean-markup' to clean markup.",
        );
    }
    let clean_output = cli.clean || cli.clean_output;
    record.prune(&planned_book_outputs, prune_rule(clean_output))?;
    if clean_output {
        clean_book_outputs(input_paths, plans)?;
    }
    let journal = record.begin(&planned_book_outputs)?;
    Ok((record, journal))
}
