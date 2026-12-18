//! `weavon init`: a starter `weavon.yaml` or project template.

use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use weavon::shared::IntoText;

use weavon::{Error, Result, did_you_mean};

use super::args::{Arg, Args};

const KNOWN: &str = "dir force help template";

/// The name of the file that `weavon init` writes.
const FILE_NAME: &str = "weavon.yaml";

/// Names of the built-in project templates.
const TEMPLATE_NAMES: &[&str] = &["paper", "resume", "book", "slides", "invoice", "report"];

/// One file emitted by a project template.
struct TemplateFile {
    path: &'static str,
    contents: &'static str,
}

impl TemplateFile {
    fn contents(&self) -> &'static str {
        self.contents
    }
}

pub(super) fn starter() -> &'static str {
    crate::cold_text::local(crate::cold_text::LOCAL_INIT_STARTER)
}

fn template_files(name: &str) -> Result<(&'static str, Vec<TemplateFile>)> {
    use crate::cold_text as ct;
    let lower = name.trim().to_ascii_lowercase();
    let (canonical, chunk) = weavon::ast::match_name! { lower.as_str(),
        "paper" => ("paper", ct::LOCAL_INIT_PAPER),
        "resume" => ("resume", ct::LOCAL_INIT_RESUME),
        "book" => ("book", ct::LOCAL_INIT_BOOK),
        "slides" => ("slides", ct::LOCAL_INIT_SLIDES),
        "invoice" => ("invoice", ct::LOCAL_INIT_INVOICE),
        "report" => ("report", ct::LOCAL_INIT_REPORT),
        _ => {
            let mut msg = weavon_data::concat5(
                "weavon init: unknown template '",
                name,
                "'. Available templates: ",
                &TEMPLATE_NAMES.join(", "),
                ".",
            );
            if let Some(near) = did_you_mean(&lower, TEMPLATE_NAMES.iter().copied()) {
                weavon_data::push3(&mut msg, "\nDid you mean '", near, "'?");
            }
            return Err(Error::Option(msg.into_text()));
        }
    };
    let files = ct::local(chunk)
        .split('\u{1e}')
        .filter_map(|entry| entry.split_once('\u{1f}'))
        .map(|(path, contents)| TemplateFile { path, contents })
        .collect();
    Ok((canonical, files))
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("init", KNOWN, arguments);
    let mut dir = None;
    let mut force = false;
    let mut template = None;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) if name == "--dir" => {
                dir = Some(PathBuf::from(args.value(&name, value)?));
            }
            Arg::Option(name, value) if name == "--force" => {
                args.flag(&name, value)?;
                force = true;
            }
            Arg::Option(name, value) if name == "--template" || name == "-t" => {
                template = Some(args.value(&name, value)?);
            }
            Arg::Option(name, _) => return Err(args.unknown(&name)),
            Arg::Positional(path) => return Err(args.extra(&path)),
        }
    }
    if let Some(template_name) = template {
        let (canonical, files) = template_files(&template_name)?;
        let base = dir.unwrap_or_else(|| PathBuf::from("."));
        write_template_files(&base, &files, force)?;
        let listed: Vec<String> = files.iter().map(|f| display_path(&base, f.path)).collect();
        crate::write_stdout(
            format!(
                "Created '{canonical}' project ({} files):\n  {}\n\n\
                 Build with:\n  weavon build\n",
                files.len(),
                listed.join("\n  ")
            )
            .as_bytes(),
        )?;
        return Ok(0);
    }
    let base = dir.unwrap_or_else(|| PathBuf::from("."));
    let path = if base == Path::new(".") {
        PathBuf::from(FILE_NAME)
    } else {
        base.join(FILE_NAME)
    };
    preflight_descendant(&base, Path::new(FILE_NAME), force)?;
    if base != Path::new(".") {
        std::fs::create_dir_all(&base).map_err(|error| {
            weavon::error::io_error(&base.to_string_lossy(), "createDirectory", &error)
        })?;
    }
    write_starter(&path, force)?;
    let shown = path.display();
    crate::write_stdout(
        format!(
            "Created {shown} with the profiles web, pdf and llm.\n\
             \n\
             Try these next\n\
             \x20\x20weavon notes.md --profile web -o notes.html\n\
             \x20\x20weavon build .\n\
             \x20\x20weavon doctor\n"
        )
        .as_bytes(),
    )?;
    Ok(0)
}

fn display_path(base: &Path, rel: &str) -> String {
    if base == Path::new(".") {
        rel.to_owned()
    } else {
        base.join(rel).display().to_string()
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Checks every path component of `rel` below `base` using `symlink_metadata`.
///
/// Rejects any symlinked descendant (including dangling symlinks), any
/// non-directory intermediate component, any directory at a leaf path, and
/// any existing leaf path when `force` is `false`.
fn preflight_descendant(base: &Path, rel: &Path, force: bool) -> Result<()> {
    let components: Vec<_> = rel
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    let mut cur = base.to_path_buf();
    for (idx, component) in components.iter().enumerate() {
        let is_last = idx + 1 == components.len();
        cur.push(component.as_os_str());
        let shown = display_path(base, &rel.to_string_lossy());
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon init: refuses to write through symlink '{}'",
                        cur.display()
                    )));
                }
                if !is_last {
                    if !meta.is_dir() {
                        return Err(crate::app_err_fmt(format_args!(
                            "weavon init: '{}' exists and is not a directory",
                            cur.display()
                        )));
                    }
                } else if meta.is_dir() {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon init: {shown} is an existing directory"
                    )));
                } else if !force {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon init: {shown} already exists, so weavon init left it unchanged.\n\
                             Use --force to replace it."
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => {
                return Err(weavon::error::io_error(
                    &cur.to_string_lossy(),
                    "symlinkMetadata",
                    &error,
                ));
            }
        }
    }
    Ok(())
}

/// Creates missing directories between `base` and `dir`, recording every newly
/// created directory in `created_dirs` for rollback on failure.
fn create_dirs_tracked(
    base: &Path,
    rel_parent: &Path,
    created_dirs: &mut Vec<PathBuf>,
) -> Result<()> {
    let mut cur = base.to_path_buf();
    if !base.as_os_str().is_empty() && base != Path::new(".") {
        let mut missing = Vec::new();
        let mut probe = base;
        while !probe.as_os_str().is_empty() && probe != Path::new(".") {
            match std::fs::symlink_metadata(probe) {
                Ok(_) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.push(probe.to_path_buf());
                    match probe.parent() {
                        Some(parent) if parent != probe => probe = parent,
                        _ => break,
                    }
                }
                Err(error) => {
                    return Err(weavon::error::io_error(
                        &probe.to_string_lossy(),
                        "createDirectory",
                        &error,
                    ));
                }
            }
        }
        for dir in missing.into_iter().rev() {
            std::fs::create_dir(&dir).map_err(|err| {
                weavon::error::io_error(&dir.to_string_lossy(), "createDirectory", &err)
            })?;
            created_dirs.push(dir);
        }
    }
    for component in rel_parent.components() {
        if matches!(component, Component::CurDir) {
            continue;
        }
        cur.push(component.as_os_str());
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon init: refuses to use '{}' as a directory",
                        cur.display()
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cur).map_err(|err| {
                    weavon::error::io_error(&cur.to_string_lossy(), "createDirectory", &err)
                })?;
                created_dirs.push(cur.clone());
            }
            Err(error) => {
                return Err(weavon::error::io_error(
                    &cur.to_string_lossy(),
                    "createDirectory",
                    &error,
                ));
            }
        }
    }
    Ok(())
}

/// Writes every file of a template. Preflights all paths (including dangling
/// symlinks and symlinked descendant directories) before touching disk, rolls
/// back any newly created files and empty directories on error, and replaces
/// files atomically under `--force`.
fn write_template_files(base: &Path, files: &[TemplateFile], force: bool) -> Result<()> {
    for file in files {
        preflight_descendant(base, Path::new(file.path), force)?;
    }

    let mut created_files: Vec<PathBuf> = Vec::new();
    let mut created_dirs: Vec<PathBuf> = Vec::new();

    let result: Result<()> = (|| {
        for file in files {
            let rel = Path::new(file.path);
            let rel_parent = rel.parent().unwrap_or_else(|| Path::new(""));
            create_dirs_tracked(base, rel_parent, &mut created_dirs)?;
            let dest = base.join(rel);
            let existed_before = std::fs::symlink_metadata(&dest).is_ok();
            write_file_checked(&dest, file.contents().as_bytes(), force)?;
            if !existed_before {
                created_files.push(dest);
            }
        }
        Ok(())
    })();

    if result.is_err() {
        for file in created_files.into_iter().rev() {
            let _ = std::fs::remove_file(file);
        }
        for dir in created_dirs.into_iter().rev() {
            let _ = std::fs::remove_dir(dir);
        }
    }
    result
}

/// Writes [`starter`] to `path`. Without `force`, an existing file stops
/// the command, and the check and the write are one step, so a file that
/// appears in between is not replaced.
fn write_starter(path: &Path, force: bool) -> Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(crate::app_err_fmt(format_args!(
            "weavon init: refuses to write through symlink '{}'",
            path.display()
        )));
    }
    write_file_checked(path, starter().as_bytes(), force)
}

fn write_file_checked(path: &Path, contents: &[u8], force: bool) -> Result<()> {
    let shown = path.to_string_lossy();
    if !force {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    crate::app_err_fmt(format_args!(
                        "weavon init: {shown} already exists, so weavon init left it unchanged.\n\
                             Use --force to replace it."
                    ))
                } else {
                    weavon::error::io_error(&shown, "withFile", &error)
                }
            })?;
        if let Err(error) = file.write_all(contents).and_then(|()| file.flush()) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(weavon::error::io_error(&shown, "withFile", &error));
        }
        return Ok(());
    }

    // Atomic replacement via sibling temp file + rename.
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("weavon");
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".{file_name}.weavon-init-tmp-{}-{seq}",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|error| weavon::error::io_error(&tmp.to_string_lossy(), "withFile", &error))?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(weavon::error::io_error(&shown, "withFile", &error));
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
        return Err(weavon::error::io_error(&shown, "renameFile", &error));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_starter(profile: Option<&str>) -> weavon::config::ExtendedConfig {
        let file = weavon::config::ProjectFile {
            path: FILE_NAME.to_owned(),
            bytes: starter().as_bytes().to_vec(),
        };
        file.parse(profile, &mut weavon::NativeHost)
            .unwrap_or_default()
    }

    #[test]
    fn the_starter_parses_and_has_the_three_profiles() {
        let config = parse_starter(Some("llm"));
        let config = config.base;
        assert_eq!(config.available_profiles, ["llm", "pdf", "web"]);
        assert_eq!(config.to.as_deref(), Some("llm-markdown"));
        assert_eq!(config.standalone, Some(false));
        assert!(
            config.unknown_key_warnings.is_empty(),
            "{:?}",
            config.unknown_key_warnings
        );
    }

    #[test]
    fn the_starter_pdf_profile_selects_the_embedded_engine_without_trust() {
        let config = parse_starter(Some("pdf"));
        assert_eq!(
            config.base.pdf_engine.as_deref(),
            Some(weavon::config::EMBEDDED_PDF_ENGINE)
        );
    }

    #[test]
    fn the_starter_sets_the_language_and_each_profile_is_data_only() {
        for profile in [None, Some("web"), Some("pdf"), Some("llm")] {
            let config = parse_starter(profile);
            assert_eq!(
                config.base.metadata.get("lang").map(String::as_str),
                Some("en")
            );
            assert!(config.split().1.skipped_keys().is_empty(), "{profile:?}");
        }
    }

    #[test]
    fn a_second_write_needs_force() {
        let dir = std::env::temp_dir().join(format!("weavon-init-force-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let path = dir.join(FILE_NAME);
        std::fs::write(&path, "to: docx\n").unwrap_or_default();
        let refused = write_starter(&path, false);
        let kept = std::fs::read_to_string(&path).unwrap_or_default();
        let replaced = write_starter(&path, true);
        let after = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(refused, Err(Error::App(_))), "{refused:?}");
        assert_eq!(kept, "to: docx\n");
        assert!(replaced.is_ok());
        assert_eq!(after, starter());
    }

    #[test]
    fn all_six_templates_are_compact_and_parse_cleanly() {
        let mut host = weavon::NativeHost;
        for name in TEMPLATE_NAMES {
            let (canonical, files) = template_files(name).unwrap();
            assert_eq!(canonical, *name);
            let total_bytes: usize = files.iter().map(|f| f.contents().len()).sum();
            assert!(
                total_bytes < 2048,
                "template {name} is {total_bytes} bytes (must be < 2048)"
            );
            let dir =
                std::env::temp_dir().join(format!("weavon-init-tpl-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            write_template_files(&dir, &files, false).unwrap();
            let cfg_path = dir.join("weavon.yaml");
            let cfg =
                weavon::config::load_project_config(&cfg_path.to_string_lossy(), None, &mut host)
                    .unwrap();
            assert!(
                cfg.unknown_key_warnings.is_empty(),
                "{name}: {:?}",
                cfg.unknown_key_warnings
            );
            assert!(cfg.is_multi_target(), "{name}");
            // Refuses overwrite without --force.
            assert!(write_template_files(&dir, &files, false).is_err());
            // Succeeds with --force.
            assert!(write_template_files(&dir, &files, true).is_ok());
            let _ = std::fs::remove_dir_all(&dir);
        }
        assert!(template_files("unknown").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn init_rejects_dangling_and_descendant_symlinks_without_partial_scaffold() {
        let dir = std::env::temp_dir().join(format!("weavon-init-sym-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Dangling symlink at second file must fail preflight before creating weavon.yaml.
        let (_, book_files) = template_files("book").unwrap();
        std::os::unix::fs::symlink(dir.join("missing-target"), dir.join("ch01.md")).unwrap();
        let err = write_template_files(&dir, &book_files, false).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert!(
            !dir.join("weavon.yaml").exists(),
            "failed preflight must not leave partial weavon.yaml"
        );
        // Even --force refuses symlinked descendants.
        assert!(write_template_files(&dir, &book_files, true).is_err());
        std::fs::remove_file(dir.join("ch01.md")).unwrap();

        // Symlinked descendant directory (`data -> outside`) must also be rejected.
        let outside = std::env::temp_dir().join(format!("weavon-init-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("data")).unwrap();
        let err = write_template_files(&dir, &book_files, true).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert!(!dir.join("weavon.yaml").exists());
        assert!(!outside.join("metrics.csv").exists());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn init_rolls_back_created_files_on_write_error() {
        let dir = std::env::temp_dir().join(format!("weavon-init-rb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Two template files where the second tries to write to an existing directory after
        // creating the first (simulated via custom TemplateFile slice with colliding path).
        let files = &[
            TemplateFile {
                path: "sub/first.txt",
                contents: starter(),
            },
            TemplateFile {
                path: "sub",
                contents: starter(),
            },
        ];
        assert!(write_template_files(&dir, files, false).is_err());
        assert!(
            !dir.join("sub/first.txt").exists(),
            "rollback must remove files created before failure"
        );
        assert!(
            !dir.join("sub").exists(),
            "rollback must remove newly created empty directories"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
