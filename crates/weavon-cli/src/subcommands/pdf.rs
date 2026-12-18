use weavon::shared::IntoText as _;
use weavon::{Error, Result};
use weavon_cos::Version;

#[cfg(feature = "pdf-edit")]
mod edit;
#[cfg(feature = "pdf-edit")]
mod flags;
#[cfg(feature = "pdf-edit")]
mod font;
#[cfg(feature = "pdf-edit")]
mod forms;
#[cfg(feature = "pdf-edit")]
mod redact;
#[cfg(feature = "pdf-edit")]
mod verify;

#[cfg(not(feature = "pdf-edit"))]
pub(super) const SUMMARY: &str = "Inspect PDF files";
#[cfg(not(feature = "pdf-edit"))]
pub(super) const USAGE: &str = "Usage: weavon pdf info FILE [--expect-sha256 HASH]\nBuild with the pdf-edit feature to edit PDF files.\n";

const MAX_BYTES: usize = 256 << 20;

#[cfg(feature = "pdf-edit")]
pub(super) const SUMMARY: &str = "Inspect and edit PDF files";
#[cfg(feature = "pdf-edit")]
pub(super) const USAGE: &str = "Usage: weavon pdf info FILE [--expect-sha256 HASH]
       weavon pdf rotate FILE DEGREES [--pages LIST]
       weavon pdf crop FILE LEFT BOTTOM RIGHT TOP [--pages LIST]
       weavon pdf set-info FILE KEY TEXT
       weavon pdf extract FILE LIST
       weavon pdf reorder FILE LIST
       weavon pdf merge FILE FILE...
       weavon pdf repair FILE
       weavon pdf forms FILE [--format human|json]
       weavon pdf fill FILE [--set NAME=VALUE]... [--data FILE] [--flatten]
       weavon pdf stamp FILE --text TEXT [--pages LIST] [--position PLACE]
                        [--opacity N] [--size N]
       weavon pdf optimize FILE
       weavon pdf redact FILE [--term TEXT]... [--rect PAGE:LEFT,BOTTOM,RIGHT,TOP]...
       weavon pdf verify-redaction FILE [--term TEXT]...
                        [--rect PAGE:LEFT,BOTTOM,RIGHT,TOP]...

Use page numbers and ranges such as 3,1-2. Rotation sets the clockwise angle.
KEY is Title, Author, Subject, Keywords, Creator or Producer.
PLACE is center, diagonal, header, footer or X,Y.
The --data file holds a JSON object of field names and values.
Each edit checks its result before it writes the file.
Edits of input.pdf create input.edited.pdf. Use -o OUT to select a new file.
To replace the first input, use --in-place --expect-sha256 HASH.
The undo copy is input.HASH.undo. Each job accepts up to 256 MiB.\n";

pub(super) fn run(args: &[String]) -> Result<i32> {
    #[cfg(feature = "pdf-edit")]
    match args.first().map(String::as_str) {
        None | Some("info") => {}
        Some("forms") => return forms::list(&args[1..]),
        Some("verify-redaction") => return redact::check(&args[1..]),
        Some(_) => return edit::run(args),
    }
    let [op, file, rest @ ..] = args else {
        return Err(Error::Option(USAGE.into_text()));
    };
    if op != "info" || file.starts_with('-') {
        return Err(Error::Option(USAGE.into_text()));
    }
    let expected = match rest {
        [] => None,
        [key, value] if key == "--expect-sha256" => Some(value.as_str()),
        [arg] if arg.starts_with("--expect-sha256=") => arg.strip_prefix("--expect-sha256="),
        _ => return Err(Error::Option(USAGE.into_text())),
    };
    let bytes = weavon::read_regular_nofollow_file(file.as_ref(), Some(MAX_BYTES))
        .map_err(|e| weavon::error::io_error(file, "readFile", &e))?;
    let hash = weavon::shared::sha256_hex(&bytes);
    if expected.is_some_and(|value| !hash.eq_ignore_ascii_case(value)) {
        return Err(Error::App(
            "The SHA-256 digest does not match the file.".into_text(),
        ));
    }
    let version = Version::from_header(&bytes)
        .ok_or_else(|| Error::App("The file has no PDF header.".into_text()))?;
    let pages = weavon_pdf::pdf_page_count(&bytes)?;
    let len = bytes.len();
    crate::write_stdout(
        format!("PDF {version}\nPages: {pages}\nBytes: {len}\nSHA-256: {hash}\n").as_bytes(),
    )?;
    Ok(0)
}
