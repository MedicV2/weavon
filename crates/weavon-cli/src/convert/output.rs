//! The writer of a conversion, the log and the output files.

use super::*;
use weavon::shared::IntoText;

use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// Pandoc writes the log after the conversion (so it reads its inputs first)
/// and before the output; a failure for warnings writes no output. In
/// native mode, a structured warning or error, for example
/// `W_PDF_GLYPH_MISSING`, also fails `--fail-if-warnings`.
pub(super) fn finalize_log_and_warnings(settings: &Settings, context: &Context) -> Result<()> {
    if let Some(path) = &settings.log_file {
        write_log(path, context.log()).map_err(|error| error.uncaught_io(settings.native.mode))?;
    }
    let logged_warning = context
        .log()
        .iter()
        .any(|message| message.level() <= Verbosity::Warning);
    let structured_warning = settings.native.mode.is_native()
        && context.diagnostics().iter().any(|diagnostic| {
            matches!(
                diagnostic.severity,
                weavon::Severity::Warning | weavon::Severity::Error
            )
        });
    if settings.fail_if_warnings && (logged_warning || structured_warning) {
        return Err(Error::FailOnWarning);
    }
    Ok(())
}

/// Creates missing parent directories of `path` matching Haskell's
/// `createDirectoryIfMissing True` on the normalized parent path (I-CLI-29).
pub(super) fn create_parent_dirs(path: &str) -> Result<()> {
    let Some(parent) = Path::new(path).parent() else {
        return Ok(());
    };
    let raw = parent.to_string_lossy();
    if raw.is_empty() {
        return Ok(());
    }
    let normalized = crate::defaults::collapse_separators(&raw);
    if normalized.is_empty() || normalized == "." || normalized == "/" {
        return Ok(());
    }
    create_dir_if_missing(&normalized)
}

fn create_dir_if_missing(dir: &str) -> Result<()> {
    if Path::new(dir).is_dir() {
        return Ok(());
    }
    match std::fs::create_dir(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = Path::new(dir).parent() {
                let parent_str = parent.to_string_lossy();
                if !parent_str.is_empty() && parent_str != dir {
                    create_dir_if_missing(&parent_str)?;
                    return std::fs::create_dir(dir).or_else(|retry_error| {
                        if Path::new(dir).is_dir() {
                            Ok(())
                        } else {
                            Err(io_error(dir, "createDirectory", &retry_error))
                        }
                    });
                }
            }
            Err(io_error(dir, "createDirectory", &error))
        }
        Err(_) if Path::new(dir).is_dir() => Ok(()),
        Err(error) => Err(io_error(dir, "createDirectory", &error)),
    }
}

/// Writes the output to a file or to standard output.
pub(super) fn write_output(output: Option<&str>, bytes: &[u8]) -> Result<()> {
    match output {
        // The output file is written also in sandbox mode, so it bypasses the host.
        Some(path) => {
            crate::memory::end_watch_before_output();
            crate::memory::child::record_output(Path::new(path));
            create_parent_dirs(path)?;
            std::fs::write(path, bytes).map_err(|error| write_error(path, "withFile", &error))
        }
        None => crate::write_stdout(bytes),
    }
}

/// Returns `true` when `path` has the extension `.zip` (any case).
pub(super) fn is_zip_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

/// Writes the files of the `chunkedhtml` archive `zip` into the new folder
/// `dir`, as Pandoc does. An existing `dir` is an error, so no file is
/// replaced. An entry with an absolute path or a `..` part is an error.
#[cold]
#[inline(never)]
pub(super) fn write_chunked_html_dir(dir: &str, zip: &[u8]) -> Result<()> {
    use weavon_archive::zip::{Archive, ArchiveLimits};
    crate::memory::end_watch_before_output();
    crate::memory::child::record_output(Path::new(dir));
    create_parent_dirs(dir)?;
    std::fs::create_dir(dir).map_err(|error| io_error(dir, "createDirectory", &error))?;
    let archive_error = |error: weavon_archive::zip::ArchiveError| {
        Error::Io(weavon_data::concat3(dir, ": ", &error.to_string()).into_text())
    };
    let mut archive = Archive::open(zip, ArchiveLimits::default()).map_err(archive_error)?;
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    for name in names {
        if name.ends_with('/') {
            continue;
        }
        let safe = !name.is_empty()
            && !name.starts_with('/')
            && !name.contains(['\\', ':'])
            && name
                .split('/')
                .all(|part| !weavon::ast::is_name!(part, "" | "." | ".."));
        if !safe {
            return Err(Error::Io(
                weavon_data::concat3(dir, ": unsafe path in the chunkedhtml archive: ", &name)
                    .into_text(),
            ));
        }
        let path = Path::new(dir).join(&name);
        let shown = path.to_string_lossy().into_owned();
        crate::memory::child::record_output(&path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| io_error(&parent.to_string_lossy(), "createDirectory", &error))?;
        }
        let contents = archive
            .read(&name)
            .map_err(archive_error)?
            .unwrap_or_default();
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| file.write_all(&contents))
            .map_err(|error| write_error(&shown, "withFile", &error))?;
    }
    Ok(())
}

/// Streams Pandoc JSON directly into a 64 KiB buffered writer without
/// materializing the full JSON string while the `Pandoc` AST is still live.
pub(super) fn stream_json_output(
    doc: &Pandoc,
    output: Option<&str>,
    standalone: bool,
    eol: Eol,
) -> Result<()> {
    const STREAM_BUF_BYTES: usize = 64 << 10;
    let trailer: &[u8] = if standalone {
        b""
    } else if eol.is_crlf() {
        b"\r\n"
    } else {
        b"\n"
    };
    crate::memory::end_watch_before_output();
    match output {
        Some(path) => {
            crate::memory::child::record_output(Path::new(path));
            create_parent_dirs(path)?;
            let file = std::fs::File::create(path)
                .map_err(|error| write_error(path, "withFile", &error))?;
            let mut writer = BufWriter::with_capacity(STREAM_BUF_BYTES, file);
            weavon::ast::json::to_json_writer(doc, &mut writer)
                .and_then(|()| writer.write_all(trailer))
                .and_then(|()| writer.flush())
                .map_err(|error| write_error(path, "withFile", &error))
        }
        None => {
            let stdout = std::io::stdout();
            let mut writer = BufWriter::with_capacity(STREAM_BUF_BYTES, stdout.lock());
            match weavon::ast::json::to_json_writer(doc, &mut writer)
                .and_then(|()| writer.write_all(trailer))
                .and_then(|()| writer.flush())
            {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
                Err(error) => Err(Error::Io(
                    weavon::ast::join_text!("<stdout>: ", error).into_text(),
                )),
            }
        }
    }
}

/// The writer of a conversion: a built-in writer, or a custom writer
/// script with its kind and the extension names that it sees.
pub(super) enum OutputWriter {
    Builtin(weavon::Writer),
    Script(crate::lua::CustomScript, ScriptKind, Vec<weavon::ast::Text>),
}

impl OutputWriter {
    /// `true` when the writer uses the template text. A custom writer gets
    /// the template in its options.
    pub(super) fn renders_template(&self) -> bool {
        match self {
            OutputWriter::Builtin(writer) => writer.renders_template(),
            OutputWriter::Script(..) => true,
        }
    }

    pub(super) fn lays_out_what_it_drops(&self) -> bool {
        matches!(self, OutputWriter::Builtin(_))
    }

    pub(super) fn write(
        &mut self,
        doc: &Pandoc,
        options: &WriterOptions,
        context: &mut Context,
    ) -> Result<Output> {
        match self {
            OutputWriter::Builtin(writer) => writer.write(doc, options, context),
            OutputWriter::Script(script, kind, names) => {
                script.write(*kind, doc, options, names, context)
            }
        }
    }
}

/// The temporary file stays in the output folder because a rename cannot
/// move a file to another file system.
fn temporary_path(output: &str) -> PathBuf {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let path = Path::new(output);
    let name = path
        .file_name()
        .map_or_else(|| "output".into(), |name| name.to_string_lossy());
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let random = RandomState::new().hash_one((std::process::id(), count, SystemTime::now()));
    path.with_file_name(format!(".{name}.weavon-{random:016x}.tmp"))
}

pub(crate) fn replace_atomically(output: &str, bytes: &[u8]) -> Result<()> {
    let temporary = stage(output, bytes)?;
    std::fs::rename(&temporary, output).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        weavon::error::io_error(output, "withFile", &error)
    })
}

fn stage(output: &str, bytes: &[u8]) -> Result<PathBuf> {
    let path = Path::new(output);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            weavon::error::io_error(&parent.to_string_lossy(), "createDirectory", &error)
        })?;
    }
    // `create_new` fails on each existing name, also on a symbolic link, so
    // the write cannot follow a link that another user made.
    let mut attempts = 0;
    let (temporary, mut file) = loop {
        let temporary = temporary_path(output);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempts < 8 => {
                attempts += 1;
            }
            Err(error) => return Err(weavon::error::io_error(output, "withFile", &error)),
        }
    };
    if let Err(error) = file.write_all(bytes) {
        drop(file);
        let _ = std::fs::remove_file(&temporary);
        return Err(weavon::error::io_error(output, "withFile", &error));
    }
    Ok(temporary)
}

pub(super) struct StagedMedia {
    dir: String,
    path: String,
    bytes: Vec<u8>,
}

pub(super) fn write_media(
    staged: Option<&mut Vec<StagedMedia>>,
    dir: &str,
    path: &str,
    bytes: Vec<u8>,
    context: &mut Context,
) -> std::io::Result<()> {
    if let Some(staged) = staged {
        staged.push(StagedMedia {
            dir: dir.to_owned(),
            path: path.to_owned(),
            bytes,
        });
        return Ok(());
    }
    crate::memory::child::record_output(&Path::new(dir).join(path));
    context.host().write_media_file(dir, path, &bytes)
}

pub(super) fn envelope(
    converted: Converted,
    digest: Option<Sha256Digest>,
    inputs: &[String],
) -> Result<Converted> {
    let digest = digest
        .ok_or_else(|| crate::opt_err("weavon: --envelope needs the conversion of an input."))?;
    let source = match inputs {
        [input] if input != "-" => Some(input.as_str()),
        _ => None,
    };
    let wrap = |converted| {
        let text = match converted {
            Converted::Bytes(bytes) => String::from_utf8(bytes).ok(),
            _ => None,
        };
        let text = text.ok_or_else(|| {
            crate::opt_err(
                "weavon: --envelope needs text output, and this output is not UTF-8 text.",
            )
        })?;
        Ok(Converted::Bytes(
            crate::envelope::wrap(&text, digest, source)?.into_bytes(),
        ))
    };
    match converted {
        Converted::Targets { outputs, media } => Ok(Converted::Targets {
            outputs: outputs
                .into_iter()
                .map(|(path, output)| Ok((path, wrap(output)?)))
                .collect::<Result<_>>()?,
            media,
        }),
        converted => wrap(converted),
    }
}

pub(super) fn commit(
    outputs: Vec<(String, Converted)>,
    media: Vec<StagedMedia>,
    context: &mut Context,
) -> Result<()> {
    crate::memory::end_watch_before_output();
    let mut staged = Vec::with_capacity(outputs.len());
    let write = || -> Result<()> {
        let mut folders = Vec::new();
        for (path, converted) in outputs {
            crate::memory::child::record_output(Path::new(&path));
            match converted {
                Converted::ChunkedHtml(zip) if !is_zip_path(&path) => folders.push((path, zip)),
                Converted::Bytes(bytes) | Converted::ChunkedHtml(bytes) => {
                    staged.push((stage(&path, &bytes)?, path));
                }
                Converted::Streamed | Converted::Targets { .. } => {}
            }
        }
        if let Some((dir, _)) = folders
            .iter()
            .find(|(dir, _)| std::fs::symlink_metadata(dir).is_ok())
        {
            let exists = std::io::ErrorKind::AlreadyExists.into();
            return Err(io_error(dir, "createDirectory", &exists));
        }
        for StagedMedia { dir, path, bytes } in media {
            write_media(None, &dir, &path, bytes, context)
                .map_err(|error| write_error(&path, "withBinaryFile", &error))?;
        }
        folders
            .iter()
            .try_for_each(|(dir, zip)| write_chunked_html_dir(dir, zip))
    };
    let result = write().and_then(|()| {
        staged.iter().try_for_each(|(temporary, path)| {
            std::fs::rename(temporary, path).map_err(|error| write_error(path, "withFile", &error))
        })
    });
    if result.is_err() {
        for (temporary, _) in &staged {
            let _ = std::fs::remove_file(temporary);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_output_is_replaced_by_a_rename() {
        let dir = std::env::temp_dir().join(format!("weavon-replace-{}", std::process::id()));
        let output = dir.join("sub/out.html");
        let output = output.to_string_lossy();
        replace_atomically(&output, b"one").unwrap();
        replace_atomically(&output, b"two").unwrap();
        assert_eq!(std::fs::read(&*output).unwrap(), b"two");
        let names: Vec<_> = std::fs::read_dir(dir.join("sub"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with("._"))
            .collect();
        assert_eq!(names, ["out.html"]);
        assert_ne!(temporary_path(&output), temporary_path(&output));
        let temp = temporary_path("x/out.html");
        assert_eq!(temp.parent(), Some(std::path::Path::new("x")));
        assert!(
            temp.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".out.html.weavon-"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
