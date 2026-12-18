use std::borrow::Cow;
use std::fmt;
use std::path::Path;

use weavon::{Error, Result};

pub(super) const SUMMARY: &str = "Edit DOCX, XLSX and PPTX files";
pub(super) const USAGE: &str = r#"Usage: weavon edit OPERATION FILE [--FIELD VALUE]... [-o OUT]
       weavon edit FILE --ops SPEC [-o OUT]

DOCX operations:
  replace-text --find TEXT --replace TEXT [--all] [--at bN | --para-id ID | --part PATH]
               [--track-changes --author NAME [--date DATE]]
  comment --text TEXT --author NAME [--date DATE] [--find TEXT] [--at bN | --para-id ID]
  insert-paragraph --text TEXT (--at bN | --para-id ID)
  insert-table-row --table N --after-row N --cell TEXT [--cell TEXT]...
  fill --data FILE [--missing error|keep|empty]
XLSX operations:
  set-cell --at SHEET/A1 --value VALUE [--type text|number|bool|formula|empty]
  replace-text --at SHEET/A1:C9 --find TEXT --replace TEXT [--all]
  insert-row --sheet NAME --row N [--count N]
  delete-row --sheet NAME --row N [--count N]
  chart --at SHEET/A1:C9 --type bar|hbar|line|area|pie|scatter [--title TEXT]
PPTX operations:
  replace-text --find TEXT --replace TEXT (--at pN[/bM] | --slide N --shape ID) [--all]
  insert-slide --slide N --title TEXT [--body TEXT]...
  chart --slide N --spec CHART

Each FIELD is also a key of a JSON operation, for example
{"op": "set-cell", "at": "Data/B2", "value": 42}. SPEC is a JSON file, or -
for standard input, with one operation or a list of operations. The edit
writes no file when one operation fails. CHART is a chart block in YAML or
JSON. The data of fill is a JSON file or, in SPEC, a JSON object.
With --track-changes, replace-text writes a tracked deletion and insertion.
A comment marks the one match of --find, or the paragraph without --find.
DATE is an ISO 8601 date and time. The default is SOURCE_DATE_EPOCH or now.
Edits of input.docx create input.edited.docx. Use -o OUT to select a new file.
To replace the input, use --in-place --expect-sha256 HASH.
The undo copy is input.HASH.undo. Each job accepts up to 256 MiB.
"#;

mod args;
mod ops;
mod package;
mod publish;

const MAX_BYTES: usize = 256 << 20;

pub(super) fn run(args: &[String]) -> Result<i32> {
    let job = args::parse(args)?;
    let path = Path::new(job.file);
    let format = ops::Format::of(job.file)?;
    let ops = ops::parse(&job.spec, format).map_err(|error| Error::Option(error.into()))?;
    let source = read(path, MAX_BYTES)?;
    if job
        .expected
        .is_some_and(|hash| !weavon::shared::sha256_hex(&source).eq_ignore_ascii_case(hash))
    {
        return Err(app("The SHA-256 digest does not match the file."));
    }
    let id = path.display().to_string();
    let mut bytes = Cow::Borrowed(source.as_slice());
    for (at, op) in ops.iter().enumerate() {
        let edited = ops::apply(op, &bytes, &id).map_err(|error| match ops.len() {
            1 => app(error),
            _ => app(format!("Operation {}: {error}", at + 1)),
        })?;
        bytes = Cow::Owned(edited);
    }
    publish::publish(path, &source, &bytes, &job.dest, |saved| {
        package::check(&source, saved).map_err(app)
    })?;
    Ok(0)
}

fn app(message: impl fmt::Display) -> Error {
    Error::App(message.to_string().into())
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    weavon::read_regular_nofollow_file(path, Some(limit))
        .map_err(|error| weavon::error::io_error(&path.to_string_lossy(), "readFile", &error))
}
