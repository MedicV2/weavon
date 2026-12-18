use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use weavon::{Error, Result, byte_source::SliceSource, shared::sha256_hex};
use weavon_cos::{
    CosDoc, CosError, CosLimits, FillOptions, InfoKey, OptimizeOptions, PageRange, Placement, Rect,
    RedactOptions, RedactTarget, Rotation, Stamp, StampContent, StampFont, TextStamp, Turn,
    crop_pages, extract_pages, fill_form, merge_documents, optimize_pdf, redact_pdf, reorder_pages,
    repair_document, rotate_pages, set_info, stamp_pages,
};

use super::MAX_BYTES;
use super::flags::{Flags, usage};
use super::forms::{self, Setting};
use super::redact;

pub(super) enum Edit<'a> {
    Rotate(PageRange, Rotation),
    Crop(PageRange, Rect),
    Info(InfoKey, &'a str),
    Extract(PageRange),
    Reorder(PageRange),
    Merge,
    Repair,
    Fill { values: Vec<Setting>, flatten: bool },
    Stamp(PageRange, Box<Stamp>),
    Optimize,
    Redact(Vec<RedactTarget>),
}

enum Destination<'a> {
    Copy(PathBuf),
    Replace(&'a str),
}

struct Job<'a> {
    op: Edit<'a>,
    files: Vec<&'a str>,
    dest: Destination<'a>,
    expected: Option<&'a str>,
}

fn sentence(text: impl std::fmt::Display) -> String {
    let text = text.to_string();
    let mut chars = text.chars();
    let head: String = chars
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    let stop = if text.ends_with('.') { "" } else { "." };
    format!("{head}{}{stop}", chars.as_str())
}

pub(super) fn failed(error: impl std::fmt::Display) -> Error {
    Error::App(sentence(error).into())
}

pub(super) fn unopened(file: &str, error: CosError) -> Error {
    failed(format_args!("cannot open {file} because {error}"))
}

fn page_list(list: &str) -> Result<PageRange> {
    list.parse().map_err(|e| Error::Option(sentence(e).into()))
}

fn io(path: &Path, operation: &str) -> impl Fn(std::io::Error) -> Error {
    move |e| weavon::error::io_error(&path.to_string_lossy(), operation, &e)
}

pub(super) fn invalid() -> Error {
    failed("The edited PDF did not pass verification.")
}

fn allowed(command: &str) -> &'static [&'static str] {
    weavon::ast::match_name! { command,
        "rotate" | "crop" => &["--output", "--expect-sha256", "--in-place", "--pages"],
        "fill" => &[
            "--output",
            "--expect-sha256",
            "--in-place",
            "--set",
            "--data",
            "--flatten",
        ],
        "stamp" => &[
            "--output",
            "--expect-sha256",
            "--in-place",
            "--text",
            "--pages",
            "--position",
            "--opacity",
            "--size",
        ],
        "redact" => &[
            "--output",
            "--expect-sha256",
            "--in-place",
            "--term",
            "--rect",
        ],
        _ => &["--output", "--expect-sha256", "--in-place"],
    }
}

fn parse(args: &[String]) -> Result<Job<'_>> {
    let (command, rest) = args.split_first().ok_or_else(usage)?;
    let flags = Flags::parse(rest, allowed(command))?;
    let files = &flags.files;
    let &file = files.first().ok_or_else(usage)?;
    let expected = flags.one("--expect-sha256");
    let dest = match (flags.on("--in-place"), flags.one("--output"), expected) {
        (true, None, Some(hash)) => Destination::Replace(hash),
        (true, _, _) => {
            return Err(Error::Option(
                "Use --in-place with --expect-sha256 and without -o.".into(),
            ));
        }
        (false, Some(out), _) => Destination::Copy(out.into()),
        (false, None, _) => Destination::Copy(Path::new(file).with_extension("edited.pdf")),
    };
    let pages = match flags.one("--pages") {
        Some(list) => page_list(list)?,
        None => PageRange::all(),
    };
    let op = match (command.as_str(), &files[1..]) {
        ("rotate", [degrees]) => {
            let rotation = degrees
                .parse()
                .ok()
                .and_then(Rotation::from_degrees)
                .ok_or_else(usage)?;
            Edit::Rotate(pages, rotation)
        }
        ("crop", [x1, y1, x2, y2]) => {
            let rect =
                Rect::new(number(x1)?, number(y1)?, number(x2)?, number(y2)?).ok_or_else(usage)?;
            Edit::Crop(pages, rect)
        }
        ("set-info", [key, text]) => {
            let field = [
                InfoKey::Title,
                InfoKey::Author,
                InfoKey::Subject,
                InfoKey::Keywords,
                InfoKey::Creator,
                InfoKey::Producer,
            ]
            .into_iter()
            .find(|k| k.name().eq_ignore_ascii_case(key))
            .ok_or_else(usage)?;
            Edit::Info(field, text)
        }
        ("extract", [list]) => Edit::Extract(page_list(list)?),
        ("reorder", [list]) => Edit::Reorder(page_list(list)?),
        ("merge", [_, ..]) => Edit::Merge,
        ("repair", []) => Edit::Repair,
        ("fill", []) => Edit::Fill {
            values: forms::settings(&flags)?,
            flatten: flags.on("--flatten"),
        },
        ("stamp", []) => Edit::Stamp(pages, Box::new(stamp(&flags)?)),
        ("optimize", []) => Edit::Optimize,
        ("redact", []) => Edit::Redact(redact::targets(&flags)?),
        _ => return Err(usage()),
    };
    let files = match op {
        Edit::Merge => flags.files,
        _ => vec![file],
    };
    Ok(Job {
        op,
        files,
        dest,
        expected,
    })
}

fn number(text: &str) -> Result<f64> {
    text.parse().map_err(|_| usage())
}

fn stamp(flags: &Flags<'_>) -> Result<Stamp> {
    let text = flags.one("--text").ok_or_else(usage)?;
    let placement = match flags.one("--position").unwrap_or("center") {
        "center" => Placement::Center,
        "diagonal" => Placement::Diagonal,
        "header" => Placement::Header,
        "footer" => Placement::Footer,
        place => {
            let (x, y) = place.split_once(',').ok_or_else(usage)?;
            Placement::At {
                x: number(x)?,
                y: number(y)?,
            }
        }
    };
    let size = match flags.one("--size") {
        Some(size) => number(size)?,
        None if matches!(placement, Placement::Center | Placement::Diagonal) => 48.0,
        None => 12.0,
    };
    let font = StampFont::Embedded(super::font::arimo(text)?);
    let content = TextStamp::new(text, font, size);
    let mut stamp = Stamp::new(StampContent::Text(content));
    stamp.placement = placement;
    if let Some(opacity) = flags.one("--opacity") {
        stamp.opacity = number(opacity)?;
    }
    Ok(stamp)
}

pub(super) fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    weavon::read_regular_nofollow_file(path, Some(limit))
        .map_err(|err| weavon::error::io_error(&path.to_string_lossy(), "readFile", &err))
}

pub(super) fn limits(repair: bool) -> CosLimits {
    CosLimits {
        max_repair_len: if repair { MAX_BYTES as u64 } else { 0 },
        max_output_len: MAX_BYTES as u64,
        ..CosLimits::default()
    }
}

pub(super) fn run(args: &[String]) -> Result<i32> {
    let job = parse(args)?;
    let mut sources = Vec::new();
    let mut remaining = MAX_BYTES;
    for &file in &job.files {
        let bytes = read(Path::new(file), remaining)?;
        if sources.is_empty()
            && job
                .expected
                .is_some_and(|hash| !sha256_hex(&bytes).eq_ignore_ascii_case(hash))
        {
            return Err(failed("The SHA-256 digest does not match the file."));
        }
        remaining -= bytes.len();
        sources.push(SliceSource(bytes));
    }
    let docs = job
        .files
        .iter()
        .zip(&sources)
        .map(|(file, s)| {
            CosDoc::open(s, limits(matches!(job.op, Edit::Repair))).map_err(|e| unopened(file, e))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut bytes = Vec::new();
    write(&job.op, &docs, &mut bytes)?;
    let input = Path::new(job.files[0]);
    let dest = match &job.dest {
        Destination::Copy(path) => path.as_path(),
        Destination::Replace(_) => input,
    };
    let staged = TempFile::write(dest, &bytes)?;
    let saved = read(&staged.0, bytes.len())?;
    if saved != bytes {
        return Err(invalid());
    }
    drop(bytes);
    let result = SliceSource(saved);
    let output = CosDoc::open(&result, limits(false)).map_err(failed)?;
    super::verify::verify(&job.op, &docs, &output, &sources, &result.0)?;
    for (file, source) in job.files.iter().zip(&sources) {
        if read(Path::new(file), source.0.len())? != source.0 {
            return Err(failed("An input file changed during the edit."));
        }
    }
    match job.dest {
        Destination::Copy(_) => {
            #[cfg(unix)]
            super::super::copy_access_mode(input, &staged.0)
                .map_err(io(input, "setPermissions"))?;
            fs::hard_link(&staged.0, dest).map_err(io(dest, "createFileLink"))?
        }
        Destination::Replace(hash) => {
            let _lock = TempFile::lock(input)?;
            let undo =
                input.with_extension(weavon::ast::join_text!(hash.to_ascii_lowercase(), ".undo"));
            let backup = TempFile::write(&undo, &sources[0].0)?;
            if read(&backup.0, sources[0].0.len())? != sources[0].0 {
                return Err(invalid());
            }
            match fs::hard_link(&backup.0, &undo) {
                Ok(()) => {}
                Err(e)
                    if e.kind() == ErrorKind::AlreadyExists
                        && read(&undo, sources[0].0.len())? == sources[0].0 => {}
                Err(e) => return Err(io(&undo, "createFileLink")(e)),
            }
            sync_parent(&undo)?;
            if read(input, sources[0].0.len())? != sources[0].0 {
                return Err(failed("The source changed before replacement."));
            }
            #[cfg(unix)]
            super::super::copy_access_mode(input, &staged.0)
                .map_err(io(input, "setPermissions"))?;
            fs::rename(&staged.0, input).map_err(io(input, "renameFile"))?;
            sync_parent(input)?;
            if matches!(job.op, Edit::Redact(_)) {
                let note = weavon::ast::join_text!(
                    "The undo copy ",
                    undo.display(),
                    " keeps the removed text.\n"
                );
                let _ = crate::stderr::text(&note);
            }
        }
    }
    Ok(0)
}

fn write(op: &Edit<'_>, docs: &[CosDoc<'_>], out: &mut Vec<u8>) -> Result<()> {
    let doc = &docs[0];
    match op {
        Edit::Rotate(range, rotation) => rotate_pages(doc, range, Turn::To(*rotation), out),
        Edit::Crop(range, rect) => crop_pages(doc, range, *rect, out),
        Edit::Info(key, text) => set_info(doc, &[(*key, Some(text))], out),
        Edit::Extract(range) => extract_pages(doc, range, out),
        Edit::Reorder(range) => reorder_pages(doc, range, out),
        Edit::Merge => merge_documents(&docs.iter().collect::<Vec<_>>(), &limits(false), out),
        Edit::Repair => repair_document(doc, out),
        Edit::Fill { values, flatten } => {
            let values = forms::resolve(doc, values)?;
            let options = if *flatten {
                FillOptions::flatten()
            } else {
                FillOptions::default()
            };
            fill_form(doc, &values, &options, out)
        }
        Edit::Stamp(range, stamp) => stamp_pages(doc, range, stamp, out),
        Edit::Optimize => optimize_pdf(doc, &OptimizeOptions::default(), out).map(|_| ()),
        Edit::Redact(targets) => {
            let stats = redact_pdf(doc, targets, &RedactOptions::default(), out).map_err(failed)?;
            if stats.unchecked != 0 {
                let streams = match stats.unchecked {
                    1 => "1 stream".to_owned(),
                    n => weavon::ast::join_text!(n, " streams"),
                };
                return Err(failed(weavon::ast::join_text!(
                    "The redaction could not read ",
                    streams,
                    ", so a term can remain in the file. Nothing was written."
                )));
            }
            Ok(())
        }
    }
    .map_err(failed)
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(io(dir, "withFile"))
}

#[cfg(not(unix))]
fn sync_parent(_: &Path) -> Result<()> {
    Ok(())
}

struct TempFile(PathBuf);

impl TempFile {
    fn create(path: PathBuf) -> std::io::Result<(Self, fs::File)> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&path)?;
        Ok((Self(path), file))
    }

    fn write(dest: &Path, bytes: &[u8]) -> Result<Self> {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(failed)?;
        let path = dest.with_file_name(format!(".weavon-{:032x}.tmp", u128::from_ne_bytes(nonce)));
        let (temp, mut file) = Self::create(path).map_err(io(dest, "withBinaryFile"))?;
        file.write_all(bytes).map_err(io(dest, "withBinaryFile"))?;
        file.sync_all().map_err(io(dest, "withBinaryFile"))?;
        Ok(temp)
    }

    fn lock(input: &Path) -> Result<Self> {
        let mut name = OsString::from(".");
        name.push(input.file_name().ok_or_else(usage)?);
        name.push(".weavon.lock");
        let path = input.with_file_name(name);
        match Self::create(path.clone()) {
            Ok((lock, _)) => Ok(lock),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(failed(weavon::ast::join_text!(
                "Another in-place edit of ",
                input.display(),
                " is running. If no edit runs, delete ",
                path.display(),
                "."
            ))),
            Err(e) => Err(io(&path, "withFile")(e)),
        }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
