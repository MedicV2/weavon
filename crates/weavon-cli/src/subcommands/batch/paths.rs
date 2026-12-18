//! Path checks and the atomic file write of the batch.

use super::*;
use crate::CliResult;

static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Resolves `path` to a real canonical path even when trailing directories or
/// files do not exist yet, expanding symlinks (including dangling symlinks and
/// symlinked parent directories) left-to-right with a loop limit.
pub(in crate::subcommands) fn resolve_real_path(path: &Path) -> std::io::Result<PathBuf> {
    const MAX_SYMLINKS: usize = 40;
    enum OwnedComp {
        Root,
        Prefix(OsString),
        Parent,
        Normal(OsString),
    }

    fn push_components_front(path: &Path, queue: &mut VecDeque<OwnedComp>) {
        let mut items = Vec::new();
        for comp in path.components() {
            match comp {
                Component::Prefix(p) => items.push(OwnedComp::Prefix(p.as_os_str().to_os_string())),
                Component::RootDir => items.push(OwnedComp::Root),
                Component::CurDir => {}
                Component::ParentDir => items.push(OwnedComp::Parent),
                Component::Normal(seg) => items.push(OwnedComp::Normal(seg.to_os_string())),
            }
        }
        for item in items.into_iter().rev() {
            queue.push_front(item);
        }
    }

    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut queue = VecDeque::new();
    push_components_front(&abs, &mut queue);

    let mut resolved = PathBuf::new();
    let mut symlinks = 0usize;
    while let Some(comp) = queue.pop_front() {
        match comp {
            OwnedComp::Prefix(p) => resolved.push(p),
            OwnedComp::Root => resolved.push(std::path::MAIN_SEPARATOR_STR),
            OwnedComp::Parent => {
                resolved.pop();
            }
            OwnedComp::Normal(seg) => {
                resolved.push(&seg);
                match std::fs::symlink_metadata(&resolved) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        symlinks += 1;
                        if symlinks > MAX_SYMLINKS {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidInput,
                                weavon::ast::join_text!(
                                    path.display(),
                                    ": too many levels of symbolic links"
                                ),
                            ));
                        }
                        let target = std::fs::read_link(&resolved)?;
                        resolved.pop();
                        if target.is_absolute() {
                            resolved.clear();
                        }
                        push_components_front(&target, &mut queue);
                    }
                    Ok(_) => {}
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) => {}
                    Err(err) => return Err(err),
                }
            }
        }
    }

    // Canonicalize the deepest existing ancestor so platform-specific path
    // normalization (e.g. case-insensitive filesystems) matches `canonicalize`.
    let mut tail = Vec::new();
    let mut ancestor = resolved.as_path();
    while !ancestor.as_os_str().is_empty() {
        if let Ok(canonical) = std::fs::canonicalize(ancestor) {
            let mut full = canonical;
            for part in tail.into_iter().rev() {
                full.push(part);
            }
            return Ok(full);
        }
        match (ancestor.file_name(), ancestor.parent()) {
            (Some(name), Some(parent)) if parent != ancestor => {
                tail.push(name.to_os_string());
                ancestor = parent;
            }
            _ => break,
        }
    }
    Ok(resolved)
}

pub(in crate::subcommands) fn ensure_within_root(
    canonical_root: &Path,
    candidate: &Path,
    label: &str,
    display: &str,
) -> Result<PathBuf> {
    if candidate.as_os_str().is_empty() {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon build: empty path for {label}."
        )));
    }
    let resolved = resolve_real_path(candidate)
        .map_err(|error| weavon::error::io_error(display, "canonicalize", &error))?;
    if !resolved.starts_with(canonical_root) {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon build: {label} '{display}' resolves outside allowed root '{}'",
            canonical_root.display()
        )));
    }
    Ok(resolved)
}

/// Validates canonical project-root containment on all book inputs and resource
/// paths before any file read or write. Returns the canonical paths of all
/// inputs so `--clean` never removes source files.
pub(super) fn validate_book_input_paths(
    canonical_project_root: &Path,
    config: &ResolvedConfig,
    chapters: &[String],
    targets: &[TargetConfig],
) -> CliResult<Vec<PathBuf>> {
    let mut canonical_inputs = Vec::new();
    if let Some(cfg_path) = &config.config_path
        && let Ok(real) = resolve_real_path(Path::new(cfg_path))
    {
        canonical_inputs.push(real);
    }
    for ch in chapters {
        canonical_inputs.push(ensure_within_root(
            canonical_project_root,
            Path::new(ch),
            "chapter",
            ch,
        )?);
    }
    for bib in &config.bibliography {
        if !is_url_like(bib) {
            canonical_inputs.push(ensure_within_root(
                canonical_project_root,
                Path::new(bib),
                "bibliography",
                bib,
            )?);
        }
    }
    if let Some(csl) = &config.csl
        && !is_url_like(csl)
    {
        canonical_inputs.push(ensure_within_root(
            canonical_project_root,
            Path::new(csl),
            "csl",
            csl,
        )?);
    }
    if let Some(tpl) = &config.template {
        canonical_inputs.push(ensure_within_root(
            canonical_project_root,
            Path::new(tpl),
            "template",
            tpl,
        )?);
    }
    if let Some(ref_doc) = &config.reference_doc {
        canonical_inputs.push(ensure_within_root(
            canonical_project_root,
            Path::new(ref_doc),
            "reference-doc",
            ref_doc,
        )?);
    }
    for css in &config.css {
        if !css.contains('{') && !is_url_like(css) {
            canonical_inputs.push(ensure_within_root(
                canonical_project_root,
                Path::new(css),
                "css",
                css,
            )?);
        }
    }
    for syntax_def in &config.syntax_definitions {
        canonical_inputs.push(ensure_within_root(
            canonical_project_root,
            Path::new(syntax_def),
            "syntax-definitions",
            syntax_def,
        )?);
    }
    for (src_label, value) in [
        ("metadata.pdf-css", config.metadata.get("pdf-css")),
        ("variables.pdf-css", config.variables.get("pdf-css")),
    ] {
        if let Some(css) = value {
            let trimmed = css.trim();
            if !trimmed.contains('{') && trimmed.to_ascii_lowercase().ends_with(".css") {
                canonical_inputs.push(ensure_within_root(
                    canonical_project_root,
                    Path::new(trimmed),
                    src_label,
                    trimmed,
                )?);
            }
        }
    }
    if let Some(out) = &config.output_file {
        ensure_within_root(canonical_project_root, Path::new(out), "output-file", out)?;
    }
    for target in targets {
        if let Some(tpl) = &target.template {
            canonical_inputs.push(ensure_within_root(
                canonical_project_root,
                Path::new(tpl),
                &weavon_data::concat3("targets.", &(target.format), ".template"),
                tpl,
            )?);
        }
        if let Some(ref_doc) = &target.reference_doc {
            canonical_inputs.push(ensure_within_root(
                canonical_project_root,
                Path::new(ref_doc),
                &weavon_data::concat3("targets.", &(target.format), ".reference-doc"),
                ref_doc,
            )?);
        }
        for css in &target.css {
            if !css.contains('{') && !is_url_like(css) {
                canonical_inputs.push(ensure_within_root(
                    canonical_project_root,
                    Path::new(css),
                    &weavon_data::concat3("targets.", &(target.format), ".css"),
                    css,
                )?);
            }
        }
        for syntax_def in &target.syntax_definitions {
            canonical_inputs.push(ensure_within_root(
                canonical_project_root,
                Path::new(syntax_def),
                &weavon_data::concat3("targets.", &(target.format), ".syntax-definitions"),
                syntax_def,
            )?);
        }
    }
    Ok(canonical_inputs)
}

/// Writes `bytes` atomically via a unique sibling temp file and rename so a
/// failed or cancelled write never leaves a truncated output behind.
pub(in crate::subcommands) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| {
        weavon::error::io_error(&parent.to_string_lossy(), "createDirectory", &error)
    })?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("weavon-out");
    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.weavon-tmp-{}-{seq}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|error| weavon::error::io_error(&tmp.to_string_lossy(), "withFile", &error))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(weavon::error::io_error(
            &path.to_string_lossy(),
            "withFile",
            &error,
        ));
    }
    drop(file);
    if let Err(error) = std::fs::rename(&tmp, path) {
        #[cfg(windows)]
        {
            if path.exists()
                && std::fs::remove_file(path).is_ok()
                && std::fs::rename(&tmp, path).is_ok()
            {
                return Ok(());
            }
        }
        let _ = std::fs::remove_file(&tmp);
        return Err(weavon::error::io_error(
            &path.to_string_lossy(),
            "renameFile",
            &error,
        ));
    }
    Ok(())
}
