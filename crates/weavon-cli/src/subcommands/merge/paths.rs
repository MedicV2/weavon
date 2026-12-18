//! The output paths of a merge and the checks that keep each path in the output folder.

use super::*;
use crate::CliResult;
use weavon::ast::slicing::SliceExt as _;

/// Maximum byte length of a rendered `--filename` relative path.
pub(super) const MAX_FILENAME_BYTES: usize = 4_096;

/// The real path of `--output-dir`, checked before any folder is made or
/// any file is written.
pub(super) fn approved_output_root(output_dir: &str) -> CliResult<PathBuf> {
    let out_path_raw = Path::new(output_dir);
    if let Ok(meta) = std::fs::metadata(out_path_raw)
        && !meta.is_dir()
    {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: --output-dir '{output_dir}' exists and is not a directory."
        ))
        .into());
    }
    resolve_real_path(out_path_raw)
        .map_err(|err| weavon::error::io_error(output_dir, "canonicalize", &err).into())
}

/// The real paths of the local inputs, so that no output path replaces one.
pub(super) fn protected_inputs(
    cli: &MergeCli,
    template_path: &str,
    data_path: &str,
) -> Vec<PathBuf> {
    let mut protected_inputs = Vec::new();
    let input_sources = [template_path, data_path]
        .into_iter()
        .chain(cli.layout_template.as_deref())
        .chain(cli.css.iter().map(String::as_str));
    for src in input_sources {
        if src != "-"
            && !src.starts_with("http://")
            && !src.starts_with("https://")
            && let Ok(real) = resolve_real_path(Path::new(src))
            && !protected_inputs.contains(&real)
        {
            protected_inputs.push(real);
        }
    }
    protected_inputs
}

pub(super) fn is_protected_input(path: &Path, protected_inputs: &[PathBuf]) -> bool {
    if protected_inputs.iter().any(|p| p == path) {
        return true;
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let folded = path.to_string_lossy().to_lowercase();
        if protected_inputs
            .iter()
            .any(|input| input.to_string_lossy().to_lowercase() == folded)
        {
            return true;
        }
    }
    false
}

/// Checks for exact or case-folded file-vs-directory prefix conflicts (such as
/// `a` and `a/b`) and updates `seen_files` and `seen_dirs`.
pub(super) fn check_path_conflicts(
    key: &str,
    rel_display: &str,
    index: usize,
    seen_files: &HashMap<String, usize>,
    seen_dirs: &HashMap<String, usize>,
    case_insensitive: bool,
) -> CliResult<()> {
    let suffix = if case_insensitive {
        " on case-insensitive filesystem"
    } else {
        ""
    };
    if let Some(&prev_idx) = seen_files.get(key) {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: colliding output filename '{rel_display}' for rows {} and {}{suffix}; include a unique field or {{{{@index}}}} in --filename.",
            prev_idx + 1,
            index + 1
        )).into());
    }
    if let Some(&prev_idx) = seen_dirs.get(key) {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: output filename '{rel_display}' for row {} conflicts with directory prefix of row {}{suffix}.",
            index + 1,
            prev_idx + 1
        )).into());
    }
    for (slash_pos, _) in key.match_indices('/') {
        let dir_prefix = key.at(..slash_pos);
        if let Some(&prev_idx) = seen_files.get(dir_prefix) {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon merge: output filename '{rel_display}' for row {} conflicts with file path '{dir_prefix}' of row {}{suffix}.",
                index + 1,
                prev_idx + 1
            )).into());
        }
    }
    Ok(())
}

pub(super) fn commit_path_reservation(
    key: &str,
    index: usize,
    seen_files: &mut HashMap<String, usize>,
    seen_dirs: &mut HashMap<String, usize>,
) {
    for (slash_pos, _) in key.match_indices('/') {
        let dir_prefix = key.at(..slash_pos);
        seen_dirs.entry(dir_prefix.to_owned()).or_insert(index);
    }
    seen_files.insert(key.to_owned(), index);
}

/// Strictly validates a rendered relative filename to prevent path traversal,
/// absolute paths, drive prefixes, backslashes, NUL bytes, and control chars.
pub(in crate::subcommands) fn validate_relative_filename(
    raw: &str,
    row_index: usize,
) -> Result<String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: row {}: rendered --filename is empty.",
            row_index + 1
        )));
    }
    if raw.bytes().any(|b| b == 0) || raw.chars().any(char::is_control) {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: row {}: rendered filename contains NUL or control characters.",
            row_index + 1
        )));
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.contains('\\') {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: row {}: rendered filename '{raw}' must be a relative path inside --output-dir without leading '/' or '\\'.",
            row_index + 1
        )));
    }

    let mut segments = Vec::new();
    let split_segments: Vec<&str> = raw.split('/').collect();
    let last_idx = split_segments.len().saturating_sub(1);
    for (seg_idx, segment) in split_segments.into_iter().enumerate() {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon merge: row {}: rendered filename '{raw}' contains disallowed path segment '{segment}'.",
                row_index + 1
            )));
        }
        if seg_idx == 0 && segment.contains(':') {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon merge: row {}: rendered filename '{raw}' contains a drive or colon prefix.",
                row_index + 1
            )));
        }
        if seg_idx == last_idx
            && (segment.starts_with('.')
                || segment.trim().starts_with('.')
                || segment.ends_with('.'))
        {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon merge: row {}: rendered filename '{raw}' has an empty stem or hidden dotfile name.",
                row_index + 1
            )));
        }
        segments.push(segment);
    }

    let normalized = segments.join("/");
    let path = Path::new(&normalized);
    if path.is_absolute()
        || !path
            .components()
            .all(|comp| matches!(comp, Component::Normal(_)))
    {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: row {}: rendered filename '{raw}' escapes --output-dir.",
            row_index + 1
        )));
    }
    Ok(normalized)
}

/// Checks every path component under `root` for symlinks or directory conflicts.
fn reject_symlink_escape(root: &Path, relative: &str, row_index: usize) -> CliResult<()> {
    let mut cursor = root.to_path_buf();
    let parts: Vec<&str> = relative.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        cursor.push(part);
        let is_last = idx + 1 == parts.len();
        match std::fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(crate::opt_err_fmt(format_args!(
                        "weavon merge: row {}: output path '{relative}' traverses or targets symbolic link '{}'.",
                        row_index + 1,
                        cursor.display()
                    )).into());
                }
                if is_last && meta.is_dir() {
                    return Err(crate::opt_err_fmt(format_args!(
                        "weavon merge: row {}: output path '{relative}' targets an existing directory.",
                        row_index + 1
                    )).into());
                }
                if !is_last && !meta.is_dir() {
                    return Err(crate::opt_err_fmt(format_args!(
                        "weavon merge: row {}: output path '{relative}' has non-directory ancestor '{}'.",
                        row_index + 1,
                        cursor.display()
                    )).into());
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => break,
        }
    }
    Ok(())
}

/// Verifies that `relative` under `approved_output_root` contains no symlinks
/// or file/directory conflicts and that both the target path and its parent
/// directory stay strictly confined inside `approved_output_root`.
pub(super) fn verify_output_confinement(
    approved_output_root: &Path,
    relative: &str,
    row_index: usize,
) -> CliResult<PathBuf> {
    reject_symlink_escape(approved_output_root, relative, row_index)?;
    let candidate = approved_output_root.join(relative);
    let real = resolve_real_path(&candidate)
        .map_err(|err| weavon::error::io_error(relative, "canonicalize", &err))?;
    if !real.starts_with(approved_output_root)
        || real == approved_output_root
        || real
            .parent()
            .is_none_or(|parent| !parent.starts_with(approved_output_root))
    {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon merge: row {}: rendered filename '{relative}' escapes output directory '{}'.",
            row_index + 1,
            approved_output_root.display()
        ))
        .into());
    }
    Ok(real)
}

pub(super) fn join_display_path(dir: &str, rel: &str) -> String {
    let trimmed = dir.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "." {
        rel.to_owned()
    } else {
        weavon_data::concat3(trimmed, "/", rel)
    }
}
