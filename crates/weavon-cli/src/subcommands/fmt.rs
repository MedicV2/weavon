//! `weavon fmt`: the Markdown formatter (ADR 34 item 9).
//!
//! The formatter always compares the tree of its output with the tree of
//! the input, and it refuses to give output that changes the document.

use std::io::Write;
use std::path::Path;

use weavon::fmt::{FmtOptions, format_markdown};
use weavon::{Result, WrapOption};

use super::args::{Arg, Args};
use super::document::{is_stdin, native_context, read_bytes, write_output};

const KNOWN: &str = "check write columns wrap help";

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("fmt", KNOWN, arguments);
    let mut options = FmtOptions::default();
    let (mut check, mut write) = (false, false);
    let mut inputs = Vec::new();
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "--check" => {
                    args.flag(&name, value)?;
                    check = true;
                },
                "-w" | "--write" => {
                    args.flag(&name, value)?;
                    write = true;
                },
                "--columns" => options.columns = args.number(&name, value)?,
                "--wrap" => {
                    let value = args.value(&name, value)?;
                    options.wrap = weavon::ast::match_name! { value.as_str(),
                        "preserve" => WrapOption::WrapPreserve,
                        "auto" => WrapOption::WrapAuto,
                        "none" => WrapOption::WrapNone,
                        _ => {
                            return Err(crate::opt_err_fmt(format_args!(
                                "weavon fmt: unknown --wrap value '{value}'. The values are preserve, auto and none."
                            )));
                        }
                    };
                },
                _ => return Err(args.unknown(&name)),
            },
            Arg::Positional(path) => inputs.push(path),
        }
    }
    options.verify_ast = true;
    if inputs.is_empty() {
        inputs.push("-".to_owned());
    }
    let mut needs_change = false;
    for input in &inputs {
        let path = Some(input.as_str());
        let source = String::from_utf8(read_bytes(path, &mut native_context())?).map_err(|_| {
            crate::opt_err_fmt(format_args!("weavon fmt: {input} is not valid UTF-8 text"))
        })?;
        let result = format_markdown(&source, &options, &mut native_context())?;
        let name = if is_stdin(path) { "<stdin>" } else { input };
        if check {
            if result.changed {
                needs_change = true;
                write_output(
                    None,
                    weavon_data::concat3("would reformat ", name, "\n").as_bytes(),
                )?;
            }
        } else if write && !is_stdin(path) {
            if result.changed {
                replace_file(input, result.formatted.as_bytes())
                    .map_err(|error| weavon::error::io_error(input, "withFile", &error))?;
            }
        } else {
            write_output(None, result.formatted.as_bytes())?;
        }
    }
    Ok(i32::from(check && needs_change))
}

/// Replaces a file in one step: the text goes to a new file in the same
/// folder, which then takes the name of the file. A crash leaves the old
/// file or the new file, never a part of one. A symbolic link is refused,
/// so the write cannot change a file in another place.
fn replace_file(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    let target = Path::new(path);
    let metadata = std::fs::symlink_metadata(target)?;
    if metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the file is a symbolic link, so weavon fmt -w does not replace it",
        ));
    }
    let folder = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let temporary = folder.join(format!(".{name}.weavon-fmt-{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.set_permissions(metadata.permissions())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}
