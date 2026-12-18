use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use weavon::Result;

use super::args::Destination;
use super::{app, read};

pub(super) fn publish(
    input: &Path,
    source: &[u8],
    bytes: &[u8],
    dest: &Destination<'_>,
    verify: impl Fn(&[u8]) -> Result<()>,
) -> Result<()> {
    let target = match dest {
        Destination::Copy(path) => path.as_path(),
        Destination::Replace(_) => input,
    };
    let staged = TempFile::write(target, bytes)?;
    let saved = read(&staged.0, bytes.len())?;
    if saved != bytes {
        return Err(app("The edited file did not save correctly."));
    }
    verify(&saved)?;
    if read(input, source.len())? != source {
        return Err(app("The input file changed during the edit."));
    }
    match dest {
        Destination::Copy(path) => {
            #[cfg(unix)]
            super::super::copy_access_mode(input, &staged.0).map_err(app)?;
            fs::hard_link(&staged.0, path).map_err(|error| match error.kind() {
                ErrorKind::AlreadyExists => app(format!(
                    "{} exists. Use -o to select a new file.",
                    path.display()
                )),
                _ => app(error),
            })
        }
        Destination::Replace(hash) => replace(input, source, hash, &staged),
    }
}

fn replace(input: &Path, source: &[u8], hash: &str, staged: &TempFile) -> Result<()> {
    let _lock = TempFile::lock(input)?;
    let undo = input.with_extension(format!("{}.undo", hash.to_ascii_lowercase()));
    let backup = TempFile::write(&undo, source)?;
    if read(&backup.0, source.len())? != source {
        return Err(app("The undo copy did not save correctly."));
    }
    match fs::hard_link(&backup.0, &undo) {
        Ok(()) => {}
        Err(error)
            if error.kind() == ErrorKind::AlreadyExists && read(&undo, source.len())? == source => {
        }
        Err(error) => return Err(app(error)),
    }
    sync_parent(&undo)?;
    if read(input, source.len())? != source {
        return Err(app("The input file changed before the replacement."));
    }
    #[cfg(unix)]
    super::super::copy_access_mode(input, &staged.0).map_err(app)?;
    fs::rename(&staged.0, input).map_err(app)?;
    sync_parent(input)
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(app)
}

#[cfg(not(unix))]
fn sync_parent(_: &Path) -> Result<()> {
    Ok(())
}

struct TempFile(PathBuf);

impl TempFile {
    fn create(path: PathBuf) -> std::io::Result<(Self, fs::File)> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path)?;
        Ok((Self(path), file))
    }

    fn write(dest: &Path, bytes: &[u8]) -> Result<Self> {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(app)?;
        let path = dest.with_file_name(format!(".weavon-{:032x}.tmp", u128::from_ne_bytes(nonce)));
        let (temp, mut file) = Self::create(path).map_err(app)?;
        file.write_all(bytes).map_err(app)?;
        file.sync_all().map_err(app)?;
        Ok(temp)
    }

    fn lock(input: &Path) -> Result<Self> {
        let mut name = OsString::from(".");
        name.push(input.file_name().unwrap_or_default());
        name.push(".weavon.lock");
        let path = input.with_file_name(name);
        match Self::create(path.clone()) {
            Ok((lock, _)) => Ok(lock),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(app(format!(
                "Another in-place edit of {} is running. If no edit runs, delete {}.",
                input.display(),
                path.display()
            ))),
            Err(error) => Err(app(error)),
        }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
