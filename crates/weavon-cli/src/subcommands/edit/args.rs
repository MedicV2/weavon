use std::io::Read as _;
use std::path::{Path, PathBuf};

use weavon::ast::json::JsonWriter;
use weavon::{Error, Result};

use super::USAGE;

const MAX_SPEC_BYTES: usize = 16 << 20;
const FLAGS: [&str; 3] = ["all", "notes", "track-changes"];

enum Field<'a> {
    Text(&'a str),
    Flag(bool),
}

pub(super) enum Destination<'a> {
    Copy(PathBuf),
    Replace(&'a str),
}

pub(super) struct Job<'a> {
    pub(super) file: &'a str,
    pub(super) dest: Destination<'a>,
    pub(super) expected: Option<&'a str>,
    pub(super) spec: String,
}

fn usage() -> Error {
    Error::Option(USAGE.into())
}

fn set<'a>(slot: &mut Option<&'a str>, value: &'a str) -> Result<()> {
    match slot.replace(value) {
        None => Ok(()),
        Some(_) => Err(usage()),
    }
}

pub(super) fn parse(args: &[String]) -> Result<Job<'_>> {
    let mut args = args.iter().map(String::as_str);
    let mut positional = Vec::new();
    let mut fields = Vec::new();
    let (mut output, mut expected, mut ops, mut replace) = (None, None, None, false);
    while let Some(arg) = args.next() {
        if arg == "--" {
            positional.extend(args.by_ref());
            break;
        }
        let (key, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(key, value)| (key, Some(value)));
        let mut value = || inline.or_else(|| args.next()).ok_or_else(usage);
        match key {
            "-o" | "--output" => set(&mut output, value()?)?,
            "--expect-sha256" => set(&mut expected, value()?)?,
            "--ops" => set(&mut ops, value()?)?,
            "--in-place" if !replace && inline.is_none() => replace = true,
            "--in-place" => return Err(usage()),
            _ => match key.strip_prefix("--").filter(|name| !name.is_empty()) {
                Some(name) if FLAGS.contains(&name) => {
                    let enabled = inline.unwrap_or("true").parse::<bool>().map_err(|_| {
                        Error::Option(format!("Use true or false for --{name}.").into())
                    })?;
                    fields.push((name, Field::Flag(enabled)));
                }
                Some(name) => fields.push((name, Field::Text(value()?))),
                None if arg.starts_with('-') => return Err(usage()),
                None => positional.push(arg),
            },
        }
    }
    let (spec, file) = match (ops, positional.as_slice()) {
        (Some(source), [file]) if fields.is_empty() => (read_spec(source)?, *file),
        (None, [op, file]) => (fields_json(op, &fields), *file),
        _ => return Err(usage()),
    };
    let dest = match (replace, output, expected) {
        (true, None, Some(hash)) => Destination::Replace(hash),
        (true, _, _) => {
            return Err(Error::Option(
                "Use --in-place with --expect-sha256 and without -o.".into(),
            ));
        }
        (false, Some(out), _) => Destination::Copy(out.into()),
        (false, None, _) => {
            let path = Path::new(file);
            let extension = path.extension().unwrap_or_default().to_string_lossy();
            Destination::Copy(path.with_extension(format!("edited.{extension}")))
        }
    };
    Ok(Job {
        file,
        dest,
        expected,
        spec,
    })
}

fn fields_json(op: &str, fields: &[(&str, Field<'_>)]) -> String {
    let mut json = JsonWriter::new();
    json.object(|json| {
        json.field_str("op", op);
        for (key, value) in fields {
            match value {
                Field::Text(value) => json.field_str(key, value),
                Field::Flag(enabled) => json.field_bool(key, *enabled),
            };
        }
    });
    json.into_string()
}

fn read_spec(source: &str) -> Result<String> {
    let bytes = if source == "-" {
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(MAX_SPEC_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| weavon::error::io_error("-", "readFile", &error))?;
        if bytes.len() > MAX_SPEC_BYTES {
            return Err(Error::Option("The SPEC is larger than 16 MiB.".into()));
        }
        bytes
    } else {
        super::read(Path::new(source), MAX_SPEC_BYTES)?
    };
    String::from_utf8(bytes).map_err(|_| Error::Option("The SPEC is not UTF-8 text.".into()))
}
