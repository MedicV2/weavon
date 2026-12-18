use std::collections::BTreeSet;
use std::path::Path;

use weavon::{FormatId, Result};
use weavon_index::{CitationGraph, IndexConfig, Interrupt, Schema, Vault, VaultFile, VaultOptions};

use super::super::args::{Arg, Args};
use super::super::document::{native_context, note, read_bytes, write_output};
use super::corpus::{current_index, document_text, index_error};
use super::find::{existing_folder, in_folder, note_failed};

const OWNED_FOLDERS: [&str; 2] = ["docs", "data/s"];

pub(super) fn vault(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("build", "to output-dir title help", arguments);
    let (mut dir, mut output, mut options) = (None, None, VaultOptions::default());
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) if dir.is_none() => dir = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "-t" | "--to" => {
                    let format = args.value(&name, value)?;
                    if format != "vault" {
                        return Err(crate::opt_err_fmt(format_args!(
                            "weavon build: --to vault writes only a vault, not '{format}' too."
                        )));
                    }
                },
                "--output-dir" => output = Some(args.value(&name, value)?),
                "--title" => options.title = args.value(&name, value)?,
                _ => return Err(args.unknown(&name)),
            },
        }
    }
    let dir = existing_folder("build", dir)?;
    let output = output.unwrap_or_else(|| "vault".to_owned());
    let target = Path::new(&output);
    if holds_other_files(target) {
        return Err(crate::opt_err_fmt(format_args!(
            "weavon build: {output} holds files that are not a vault. Give an empty or new folder with --output-dir."
        )));
    }
    let (index, failed) = current_index(Path::new(&dir), &IndexConfig::default())?;
    note_failed("build", &dir, &failed.failed);
    let vault = Vault::build(&index, &options, &Interrupt::none()).map_err(index_error)?;
    for file in &vault.files {
        write_output(Some(&in_folder(&output, &file.path)), &file.bytes)?;
    }
    remove_old_files(target, &vault.files)?;
    note(&format!(
        "Wrote the vault of {} documents to {output}. Open {} in a browser.",
        index.len(),
        in_folder(&output, "index.html")
    ));
    Ok(0)
}

fn holds_other_files(folder: &Path) -> bool {
    let empty = std::fs::read_dir(folder).map_or(true, |mut entries| entries.next().is_none());
    !empty && !is_vault(folder)
}

fn is_vault(folder: &Path) -> bool {
    folder.join("vault.js").is_file() && folder.join("data/meta.js").is_file()
}

fn remove_old_files(folder: &Path, files: &[VaultFile]) -> Result<()> {
    let kept: BTreeSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    for owned in OWNED_FOLDERS {
        let Ok(entries) = std::fs::read_dir(folder.join(owned)) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = entry.path();
            if !kept.contains(weavon::ast::join_text!(owned, "/", name).as_str())
                && entry.file_type().is_ok_and(|kind| kind.is_file())
            {
                std::fs::remove_file(&path).map_err(|error| {
                    weavon::error::io_error(&path.to_string_lossy(), "removeFile", &error)
                })?;
            }
        }
    }
    Ok(())
}

pub(super) fn citations(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("inspect", "citations to output help", arguments);
    let (mut dir, mut output, mut dot) = (None, None, false);
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) if dir.is_none() => dir = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "--citations" => args.flag(&name, value)?,
                "-t" | "--to" => {
                    let format = args.value(&name, value)?;
                    dot = match FormatId::from_name(&format) {
                        Some(FormatId::Json) => false,
                        _ if format == "dot" => true,
                        _ => {
                            return Err(crate::opt_err_fmt(format_args!(
                                "weavon inspect: --citations writes json or dot, not '{format}'."
                            )));
                        }
                    };
                },
                "-o" | "--output" => output = Some(args.value(&name, value)?),
                _ => return Err(args.unknown(&name)),
            },
        }
    }
    let dir = existing_folder("inspect", dir)?;
    let (index, failed) = current_index(Path::new(&dir), &IndexConfig::default())?;
    note_failed("inspect", &dir, &failed.failed);
    let graph = CitationGraph::build(&index, &Interrupt::none()).map_err(index_error)?;
    let mut text = if dot { graph.to_dot() } else { graph.to_json() };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    write_output(output.as_deref(), text.as_bytes())?;
    Ok(0)
}

pub(super) fn schema(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("extract", "schema output help", arguments);
    let (mut input, mut schema, mut output) = (None, None, None);
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Positional(path) if input.is_none() => input = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "--schema" => schema = Some(args.value(&name, value)?),
                "-o" | "--output" => output = Some(args.value(&name, value)?),
                _ => return Err(args.unknown(&name)),
            },
        }
    }
    let input = input.ok_or_else(|| crate::opt_err("weavon extract: give a file to read."))?;
    let schema = schema.ok_or_else(|| crate::opt_err("weavon extract: --schema needs a file."))?;
    let mut context = native_context();
    let schema_bytes = read_bytes(Some(&schema), &mut context)?;
    let schema_text = std::str::from_utf8(&schema_bytes).map_err(|_| {
        crate::opt_err_fmt(format_args!("weavon extract: {schema} is not UTF-8 text."))
    })?;
    let fields = Schema::parse(schema_text).map_err(|error| {
        crate::opt_err_fmt(format_args!(
            "weavon extract: {schema} is not a schema that weavon reads. {error}"
        ))
    })?;
    let bytes = read_bytes(Some(&input), &mut context)?;
    let text = document_text(&input, &bytes)?;
    let found = fields
        .extract(&input, &text, &Interrupt::none())
        .map_err(index_error)?;
    let mut json = found.to_json();
    json.push('\n');
    write_output(output.as_deref(), json.as_bytes())?;
    Ok(0)
}
