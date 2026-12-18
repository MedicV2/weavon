//! The search for the input files of a batch, with globs, the folder walk and relative paths.

use super::*;

/// Returns an absolute path with no `.` or `..` parts and `/` separators.
pub(super) fn lexical_path(path: &str) -> Vec<String> {
    let path = Path::new(path);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut parts: Vec<String> = Vec::new();
    for component in absolute.components() {
        match component {
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    parts
}

/// Returns the path of each file below the longest common folder of the
/// files, for example `sub1/x.md` and `sub2/x.md` for the inputs
/// `docs/sub1/x.md` and `docs/sub2/x.md`.
pub(super) fn relative_paths(files: &[(usize, String)]) -> Vec<String> {
    let paths: Vec<Vec<String>> = files.iter().map(|(_, input)| lexical_path(input)).collect();
    let common = paths.first().map_or(0, |first| {
        let folder = first.at(..first.len().saturating_sub(1));
        paths.iter().fold(folder.len(), |count, path| {
            folder
                .iter()
                .zip(path.iter().take(path.len().saturating_sub(1)))
                .take(count)
                .take_while(|(a, b)| a == b)
                .count()
        })
    });
    paths
        .iter()
        .map(|path| path.get(common..).unwrap_or_default().join("/"))
        .collect()
}

pub(super) fn join(base: &str, relative: &str) -> String {
    if base.is_empty() || base == "." {
        relative.to_owned()
    } else {
        weavon_data::concat3(base.trim_end_matches('/'), "/", relative)
    }
}

pub(super) fn has_document_extension(relative: &str) -> bool {
    file_extension(relative)
        .is_some_and(|extension| is_document_extension(&extension.to_ascii_lowercase()))
}

pub(super) fn file_extension(relative: &str) -> Option<&str> {
    let name = relative.rsplit('/').next().unwrap_or(relative);
    name.rsplit_once('.').map(|(_, extension)| extension)
}

/// Splits a glob pattern into the folder before the first wildcard and the
/// pattern after it.
pub(super) fn split_glob(input: &str) -> (String, String) {
    let parts: Vec<&str> = input.split('/').collect();
    let first = parts
        .iter()
        .position(|part| part.contains(['*', '?']))
        .unwrap_or(parts.len());
    let base = parts[..first].join("/");
    let base = if base.is_empty() && input.starts_with('/') {
        "/".to_owned()
    } else if base.is_empty() {
        ".".to_owned()
    } else {
        base
    };
    (base, parts.at(first..).join("/"))
}

const OUTPUT_MARKER: &str = ".weavon-output";

/// Marks a generated output directory so subsequent `weavon build .` walks
/// skip it instead of re-converting generated outputs. Never marks the
/// current working directory or project root.
pub(super) fn mark_weavon_output_dir(output_root: &Path, project_root: Option<&Path>) {
    let cwd_real = std::env::current_dir()
        .ok()
        .and_then(|cwd| resolve_real_path(&cwd).ok());
    if cwd_real.as_deref() == Some(output_root) || project_root == Some(output_root) {
        return;
    }
    if output_root.is_dir() {
        let _ = write_bytes_atomic(&output_root.join(OUTPUT_MARKER), b"weavon-output\n");
    }
}

/// Adds the relative path of each file below `dir`, sorted, to `found`.
/// Hidden entries, the output folder, common build folders (`dist`, `target`,
/// `node_modules`), folders marked as earlier Weavon output directories, and
/// links to folders are skipped.
pub(super) fn walk(dir: &Path, prefix: &str, skip: Option<&Path>, found: &mut Vec<String>) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(String, PathBuf, std::fs::FileType)> = Vec::new();
    for entry in read_dir {
        let Ok(entry) = entry else { continue };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') {
            entries.push((name, entry.path(), kind));
        }
    }
    entries.sort_cold_by(|a, b| a.0.cmp(&b.0));
    for (name, path, kind) in entries {
        let is_default_build_dir =
            weavon::ast::is_name!(name.as_str(), "dist" | "target" | "node_modules");
        let relative = if prefix.is_empty() {
            name
        } else {
            weavon_data::concat3(prefix, "/", &name)
        };
        if kind.is_symlink() {
            // A link to a file counts. A link to a folder is skipped, so a
            // loop such as `sub/up -> ..` cannot stop the walk.
            if path.is_file() {
                found.push(relative);
            }
        } else if kind.is_dir() {
            let is_output = is_default_build_dir
                || path.join(OUTPUT_MARKER).is_file()
                || skip.is_some_and(|skip| {
                    std::fs::canonicalize(&path).is_ok_and(|path| path == skip)
                });
            if !is_output {
                walk(&path, &relative, skip, found);
            }
        } else if kind.is_file() {
            found.push(relative);
        }
    }
}

/// Matches path segments against pattern segments. `**` matches zero or
/// more segments.
pub(super) fn glob_match(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| glob_match(rest, path.at(skip..))),
        Some((first, rest)) => path
            .split_first()
            .is_some_and(|(segment, tail)| segment_match(first, segment) && glob_match(rest, tail)),
    }
}

/// Matches one segment: `*` matches any characters and `?` one character.
pub(super) fn segment_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern.copy_at(p) == '?' || pattern.copy_at(p) == text.copy_at(t))
        {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern.copy_at(p) == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern.at(p..).iter().all(|c| *c == '*')
}
