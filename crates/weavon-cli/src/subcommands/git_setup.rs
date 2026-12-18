//! Installs the Git text conversion and Markdown check.

#![forbid(unsafe_code)]

use crate::CliResult;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use weavon::shared::IntoText;

use weavon::{Error, Result};

use super::args::{Arg, Args};
use super::document::write_output;

const START: &str = "# weavon git-setup";
const END: &str = "# end weavon git-setup";
const PATTERNS: &[&str] = &["*.docx", "*.pptx", "*.xlsx", "*.pdf", "*.odt", "*.epub"];
const TEXTCONV_KEY: &str = "diff.weavon.textconv";
const CACHE_KEY: &str = "diff.weavon.cachetextconv";
fn check_script() -> &'static str {
    crate::cold_text::get(crate::cold_text::GIT_SETUP_CHECK)
}
const ORIGINAL: &str = "pre-commit.weavon-original";

fn resolved_textconv() -> String {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    if super::doctor::find_program("weavon", &path_var).is_some() {
        "weavon extract --format markdown --".to_owned()
    } else if let Ok(exe) = std::env::current_exe() {
        weavon::ast::join_text!(super::setup::quote(&exe), " extract --format markdown --")
    } else {
        "weavon extract --format markdown --".to_owned()
    }
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("git-setup", "global pre-commit dry-run dir", arguments);
    let (mut global, mut hook, mut dry) = (false, false, false);
    let mut dir = PathBuf::from(".");
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "--dir" => dir = PathBuf::from(args.value(&name, value)?),
                "--global" | "--pre-commit" | "--dry-run" => {
                    args.flag(&name, value)?;
                    match name.as_str() {
                        "--global" => global = true,
                        "--pre-commit" => hook = true,
                        _ => dry = true,
                    }
                },
                _ => return Err(args.unknown(&name)),
            },
        }
    }
    let scope = if global { "--global" } else { "--local" };
    let attributes = if global {
        global_attributes(&dir)?
    } else {
        PathBuf::from(git_text(&dir, &["rev-parse", "--show-toplevel"], false)?.unwrap_or_default())
            .join(".gitattributes")
    };
    let hook_path = if hook {
        Some(PathBuf::from(
            git_text(
                &dir,
                &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
                false,
            )?
            .unwrap_or_default(),
        ))
    } else {
        None
    };
    let attributes_changed = attributes_file(&attributes, dry)?;
    let textconv = resolved_textconv();
    let settings = [(TEXTCONV_KEY, textconv.as_str()), (CACHE_KEY, "true")];
    let mut config_changed = false;
    for (key, value) in settings {
        if git_text(&dir, &["config", scope, "--get", key], true)?.as_deref() != Some(value) {
            config_changed = true;
            if dry {
                report(&format!(
                    "git config {scope} --replace-all {key} \"{value}\"\n"
                ))?;
            } else {
                git_text(&dir, &["config", scope, "--replace-all", key, value], false)?;
            }
        }
    }
    let mut hook_installed = false;
    if let Some(path) = hook_path {
        pre_commit(&path.join("pre-commit"), dry)?;
        hook_installed = true;
    }
    if !dry {
        let mut details = vec![format!("attributes: {}", attributes.display())];
        if config_changed {
            details.push(format!("git config {scope} ({TEXTCONV_KEY}={textconv})"));
        }
        if hook_installed {
            details.push("pre-commit hook installed".to_owned());
        }
        let status = if attributes_changed || config_changed || hook_installed {
            "Configured Git diff integration"
        } else {
            "Git diff integration is already configured"
        };
        report(&format!("{status} ({}).\n", details.join(", ")))?;
    }
    Ok(0)
}

fn report(text: &str) -> CliResult<()> {
    write_output(None, text.as_bytes()).map_err(Into::into)
}

fn git_text(dir: &Path, args: &[&str], optional: bool) -> CliResult<Option<String>> {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .map_err(|err| weavon::error::io_error("git", "runProcess", &err))?;
    if status.success() {
        return String::from_utf8(stdout)
            .map(|text| Some(text.trim_end_matches(['\r', '\n']).to_owned()))
            .map_err(|_| {
                crate::app_err("Git returned a path or setting that is not UTF-8.").into()
            });
    }
    if optional && status.code() == Some(1) {
        return Ok(None);
    }
    Err(Error::App(String::from_utf8_lossy(&stderr).trim_end().into_text()).into())
}

fn global_attributes(dir: &Path) -> CliResult<PathBuf> {
    if let Some(path) = git_text(
        dir,
        &[
            "config",
            "--global",
            "--path",
            "--get",
            "core.attributesFile",
        ],
        true,
    )? {
        return Ok(dir.join(path));
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|p| PathBuf::from(p).join(".config"))
        });
    config
        .map(|p| p.join("git/attributes"))
        .ok_or_else(|| crate::app_err("Git's global attributes directory is unavailable.").into())
}

fn read_existing(path: &Path) -> CliResult<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(path_error(path, &err).into()),
    }
}

fn attributes_file(path: &Path, dry: bool) -> CliResult<bool> {
    let text = read_existing(path)?;
    let missing = PATTERNS
        .iter()
        .filter(|&&pattern| !text.lines().any(|line| diff_attr(line, pattern).is_some()))
        .map(|p| weavon_data::concat2(p, " diff=weavon\n"))
        .collect::<String>();
    if missing.is_empty() {
        return Ok(false);
    }
    let block = weavon_data::concat5(START, "\n", &missing, END, "\n");
    if dry {
        report(&format!(
            "Add default rules at the start of {}\n{block}",
            path.display()
        ))?;
        return Ok(true);
    }
    // Later rules can override these defaults for specific files and directories.
    let permissions = fs::metadata(path).ok().map(|meta| meta.permissions());
    replace(path, &(block + &text), permissions)?;
    Ok(true)
}

fn diff_attr<'a>(line: &'a str, pattern: &str) -> Option<&'a str> {
    let mut fields = line.split_whitespace();
    let field = fields.next()?;
    if field
        .strip_prefix('"')
        .and_then(|f| f.strip_suffix('"'))
        .unwrap_or(field)
        != pattern
    {
        return None;
    }
    fields.rev().find(|attr| {
        attr.starts_with("diff=") || weavon::ast::is_name!(*attr, "diff" | "-diff" | "!diff")
    })
}

fn pre_commit(path: &Path, dry: bool) -> CliResult<()> {
    if dry {
        return install_hook(path, true);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|err| path_error(dir, &err))?;
    }
    let lock_path = path.with_extension("weavon-lock");
    let lock = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .map_err(|err| path_error(&lock_path, &err))?;
    let result = install_hook(path, false);
    drop(lock);
    let unlock = fs::remove_file(&lock_path).map_err(|err| path_error(&lock_path, &err));
    result.and(unlock.map_err(Into::into))
}

fn hook_metadata(path: &Path) -> CliResult<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(path_error(path, &err).into()),
    }
}

fn install_hook(path: &Path, dry: bool) -> CliResult<()> {
    let original = hook_metadata(path)?;
    let script = check_script();
    let mut updated = String::from("#!/bin/sh\n");
    updated.push_str(script);
    let mut backup = None;
    if let Some(meta) = &original {
        if meta.is_file() {
            let bytes = fs::read(path).map_err(|err| path_error(path, &err))?;
            if let Ok(text) = std::str::from_utf8(&bytes)
                && let Some((before, check)) = text.split_once(&weavon_data::concat2(START, "\n"))
                && let Some((_, after)) = check.split_once(&weavon_data::concat2(END, "\n"))
                && before.starts_with("#!")
            {
                updated = weavon_data::concat3(before, script, after);
                if updated == text {
                    return Ok(());
                }
            } else {
                backup = Some(path.with_file_name(ORIGINAL));
            }
        } else if meta.is_symlink() {
            backup = Some(path.with_file_name(ORIGINAL));
        } else {
            return Err(crate::app_err_fmt(format_args!(
                "The hook at {} must be a file or a symbolic link.",
                path.display()
            ))
            .into());
        }
    }
    if let Some(backup) = &backup {
        if hook_metadata(backup)?.is_some() {
            return Err(crate::app_err_fmt(format_args!(
                "Cannot preserve the hook because {} already exists.",
                backup.display()
            ))
            .into());
        }
        updated.push_str("exec \"$(dirname -- \"$0\")/pre-commit.weavon-original\" \"$@\"\n");
        if dry {
            report(&weavon::ast::join_text!(
                "Move ",
                path.display(),
                " to ",
                backup.display(),
                "\n"
            ))?;
        }
    }
    if dry {
        return report(&format!("Install check in {}\n{script}", path.display()));
    }
    let permissions = match original {
        Some(meta) if meta.is_symlink() => {
            fs::metadata(path).ok().map(|target| target.permissions())
        }
        Some(meta) => Some(meta.permissions()),
        None => None,
    };
    #[cfg(unix)]
    let permissions = permissions.or_else(|| {
        use std::os::unix::fs::PermissionsExt;
        Some(fs::Permissions::from_mode(0o755))
    });
    if let Some(backup) = &backup {
        fs::rename(path, backup).map_err(|err| path_error(path, &err))?;
    }
    if let Err(error) = replace(path, &updated, permissions) {
        if let Some(backup) = backup {
            fs::rename(backup, path).map_err(|err| path_error(path, &err))?;
        }
        return Err(error);
    }
    Ok(())
}

fn replace(path: &Path, text: &str, permissions: Option<fs::Permissions>) -> CliResult<()> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|err| path_error(dir, &err))?;
    }
    let tmp = path.with_extension(weavon::ast::join_text!(
        "weavon-",
        std::process::id(),
        ".tmp"
    ));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(|err| path_error(&tmp, &err))?;
    let result = (|| {
        file.write_all(text.as_bytes())
            .map_err(|err| path_error(&tmp, &err))?;
        drop(file);
        if let Some(permissions) = permissions {
            fs::set_permissions(&tmp, permissions).map_err(|err| path_error(&tmp, &err))?;
        }
        fs::rename(&tmp, path).map_err(|err| path_error(path, &err))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(Into::into)
}

fn path_error(path: &Path, error: &io::Error) -> Error {
    weavon::error::io_error(&path.to_string_lossy(), "withFile", error)
}
