#![expect(
    clippy::disallowed_methods,
    reason = "these functions are the native file system adapter of the conversion context and name its temporary files with the process id"
)]

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::Text;

use super::{Host, PathKind, Timestamp};

pub(super) fn too_large(max_bytes: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        weavon_ast::join_text!("the file is larger than ", max_bytes, " bytes"),
    )
}

/// Returns `true` if `name` is one plain file name on each platform: not
/// empty, not `.` or `..`, and without a separator, a drive prefix, `:` or
/// an ASCII control character.
pub(super) fn is_plain_file_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    !weavon_ast::is_name!(name, "" | "." | "..")
        && !name
            .bytes()
            .any(|b| matches!(b, b'/' | b'\\' | b':') || b.is_ascii_control())
        && matches!(
            (components.next(), components.next()),
            (Some(Component::Normal(_)), None)
        )
}

/// Returns `true` if `segment` is a safe file or directory name for one
/// part of a media path on each platform.
///
/// The segment must be a plain file name. It must not end with `.` or a
/// space, and its part before the first `.` must not be a Windows device
/// name (`CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9`, `LPT1` to `LPT9`, and
/// `COM` or `LPT` with a superscript 1, 2 or 3).
pub fn is_safe_media_segment(segment: &str) -> bool {
    is_plain_file_name(segment)
        && !segment.ends_with(['.', ' '])
        && !is_windows_device_name(segment)
}

pub(super) fn is_windows_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    let port_number = |rest: &str| {
        weavon_ast::is_name!(
            rest,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"
        )
    };
    weavon_ast::is_name!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(port_number)
}

pub(super) fn validate_relative_media_path(rel_path: &str) -> io::Result<(&str, Vec<&str>)> {
    let mut segments = rel_path.rsplit('/');
    let filename = segments.next().unwrap_or_default();
    let dirs: Vec<_> = segments.rev().collect();
    if !std::iter::once(filename)
        .chain(dirs.iter().copied())
        .all(is_safe_media_segment)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!("unsafe media extraction path: ", rel_path),
        ));
    }
    Ok((filename, dirs))
}

/// The path separators of the platform.
pub(super) const SEPARATORS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

/// Removes the trailing separators and `.` components of `root_dir`, so that
/// the last component names the folder and `O_NOFOLLOW` checks it. The root
/// `/` stays. On Windows, a root such as `C:/` also stays, because `C:` alone
/// is the current folder of drive C.
pub(super) fn media_root(root_dir: &str) -> io::Result<&str> {
    match Path::new(root_dir).components().as_path().to_str() {
        Some(root) if !root.is_empty() => Ok(root),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty media extraction directory",
        )),
    }
}

/// Writes `contents` to `rel_path` inside `root_dir` on the real filesystem,
/// refusing to traverse or overwrite symbolic links in `root_dir`, any
/// intermediate subdirectory, or the target file.
pub fn write_real_media_file(root_dir: &str, rel_path: &str, contents: &[u8]) -> io::Result<()> {
    let (filename, dirs) = validate_relative_media_path(rel_path)?;
    let root = media_root(root_dir)?;

    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::fcntl::{OFlag, open, openat};
        use nix::sys::stat::{Mode, SFlag, fstatat, mkdirat};
        use nix::unistd::{UnlinkatFlags, unlinkat};
        use std::io::Write;

        let dir_flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let mut dir_fd = match open(root, dir_flags, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::ENOENT) => {
                std::fs::create_dir_all(root)?;
                open(root, dir_flags, Mode::empty()).map_err(io::Error::from)?
            }
            Err(err) => return Err(io::Error::from(err)),
        };

        for seg in dirs {
            match mkdirat(&dir_fd, seg, Mode::from_bits_truncate(0o755)) {
                Ok(()) | Err(Errno::EEXIST) => {}
                Err(err) => return Err(io::Error::from(err)),
            }
            dir_fd = openat(&dir_fd, seg, dir_flags, Mode::empty()).map_err(io::Error::from)?;
        }

        match fstatat(&dir_fd, filename, nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(stat)
                if SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT == SFlag::S_IFREG =>
            {
                match unlinkat(&dir_fd, filename, UnlinkatFlags::NoRemoveDir) {
                    Ok(()) | Err(Errno::ENOENT) => {}
                    Err(err) => return Err(io::Error::from(err)),
                }
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "media destination is not a regular file",
                ));
            }
            Err(Errno::ENOENT) => {}
            Err(err) => return Err(io::Error::from(err)),
        }
        let file_flags =
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let file_fd = openat(
            &dir_fd,
            filename,
            file_flags,
            Mode::from_bits_truncate(0o666),
        )
        .map_err(io::Error::from)?;
        let mut file = std::fs::File::from(file_fd);
        file.write_all(contents)?;
        Ok(())
    }

    #[cfg(not(unix))]
    {
        use std::io::Write;
        let root_path = Path::new(root);
        match std::fs::symlink_metadata(root_path) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    weavon_ast::join_text!(root, ": refuses to follow symlink or non-directory"),
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                std::fs::create_dir_all(root_path)?;
            }
            Err(err) => return Err(err),
        }
        let mut cur = root_path.to_path_buf();
        for seg in dirs {
            cur.push(seg);
            match std::fs::symlink_metadata(&cur) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        weavon_ast::join_text!(
                            cur.display(),
                            ": refuses to follow symlink or non-directory"
                        ),
                    ));
                }
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    std::fs::create_dir(&cur)?;
                }
                Err(err) => return Err(err),
            }
        }
        cur.push(filename);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.is_file() => match std::fs::remove_file(&cur) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            },
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "media destination is not a regular file",
                ));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cur)?;
        file.write_all(contents)?;
        Ok(())
    }
}

#[cfg(any(not(any(unix, windows)), test))]
pub(super) fn check_nofollow_symlink_metadata(
    path: &Path,
    sym_meta: &std::fs::Metadata,
) -> io::Result<()> {
    if sym_meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(path.display(), ": not a regular file"),
        ));
    }
    if sym_meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            weavon_ast::join_text!(path.display(), ": is a directory"),
        ));
    }
    if !sym_meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(path.display(), ": not a regular file"),
        ));
    }
    Ok(())
}

/// Opens a regular file without following a final symbolic link and without
/// blocking on FIFOs or devices.
///
/// On Unix, opens with `O_NOFOLLOW | O_NONBLOCK` (with macOS APFS `ENOATTR`
/// retry/fallback for confirmed non-symlink regular files) and checks
/// `file.metadata()?.is_file()` on the opened descriptor before returning it.
/// On Windows, opens a final reparse point itself with
/// `FILE_FLAG_OPEN_REPARSE_POINT` and refuses the handle when it has
/// `FILE_ATTRIBUTE_REPARSE_POINT`, so a link swapped in after a check is never
/// followed. Elsewhere, verifies `symlink_metadata(path)` is a non-symlink
/// regular file before the open. Each platform then re-verifies
/// `file.metadata()?.is_file()` on the opened handle.
pub fn open_regular_nofollow(path: &Path) -> io::Result<std::fs::File> {
    #[cfg(unix)]
    let file = open_nonblock_unix(path, true)?;
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|error| map_windows_open_error(path, error))?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                weavon_ast::join_text!(path.display(), ": not a regular file"),
            ));
        }
        file
    };
    #[cfg(not(any(unix, windows)))]
    let file = {
        let sym_meta = std::fs::symlink_metadata(path)?;
        check_nofollow_symlink_metadata(path, &sym_meta)?;
        std::fs::File::open(path)?
    };
    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            weavon_ast::join_text!(path.display(), ": is a directory"),
        ));
    }
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            weavon_ast::join_text!(path.display(), ": not a regular file"),
        ));
    }
    Ok(file)
}

/// Reads a regular file without following a final symbolic link and without
/// blocking on FIFOs or devices.
pub fn read_regular_nofollow_file(path: &Path, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut file = open_regular_nofollow(path)?;
    let mut bytes = Vec::new();
    match max_bytes {
        Some(max) => {
            let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
            file.take(limit).read_to_end(&mut bytes)?;
            if bytes.len() > max {
                return Err(too_large(max));
            }
        }
        None => {
            file.read_to_end(&mut bytes)?;
        }
    }
    Ok(bytes)
}

/// Reads a real regular file without blocking on FIFOs or devices.
///
/// Opens with `O_NONBLOCK` on Unix and verifies `file.metadata()?.is_file()` on
/// the opened handle BEFORE reading (never clearing `O_NONBLOCK` on a
/// non-regular file).
pub(super) fn read_real_regular_file(path: &str, max_bytes: Option<usize>) -> io::Result<Vec<u8>> {
    use std::io::Read;
    #[cfg(unix)]
    let file = open_nonblock_unix(Path::new(path), false)?;
    #[cfg(not(unix))]
    let file = std::fs::File::open(path).map_err(|error| map_windows_open_error(path, error))?;
    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            weavon_ast::join_text!(path, ": is a directory"),
        ));
    }
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            weavon_ast::join_text!(path, ": not a regular file"),
        ));
    }
    let mut bytes = Vec::new();
    match max_bytes {
        Some(max) => {
            let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
            file.take(limit).read_to_end(&mut bytes)?;
            if bytes.len() > max {
                return Err(too_large(max));
            }
        }
        None => {
            let mut file = file;
            file.read_to_end(&mut bytes)?;
        }
    }
    Ok(bytes)
}

/// Reads at most `max_bytes` bytes of a real file and stops the read after
/// one more byte, so that a large file or an endless stream does not fill
/// the memory. On Unix, the open of a FIFO without a writer does not wait.
pub fn read_real_file_limited(path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let file = open_without_waiting(path)?;
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(too_large(max_bytes));
    }
    Ok(bytes)
}

/// Opens a file with `O_NONBLOCK` on Unix so a FIFO without a writer never
/// stalls the caller. When `nofollow` is `true`, also sets `O_NOFOLLOW`.
///
/// On macOS APFS, opening a freshly copied `UF_COMPRESSED` (`decmpfs`) regular
/// file with `O_NONBLOCK` can transiently return `ENOATTR` (errno 93). Retry
/// once with `O_NONBLOCK`, and if that still returns `ENOATTR` for a confirmed
/// non-symlink regular file, fall back to a blocking open (still preserving
/// `O_NOFOLLOW` when requested).
#[cfg(unix)]
fn open_nonblock_unix(path: &Path, nofollow: bool) -> io::Result<std::fs::File> {
    use nix::fcntl::OFlag;
    use std::os::unix::fs::OpenOptionsExt;
    let base_flags = if nofollow {
        OFlag::O_NOFOLLOW
    } else {
        OFlag::empty()
    };
    let open_nb = || {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags((base_flags | OFlag::O_NONBLOCK).bits())
            .open(path)
    };
    match open_nb() {
        Ok(file) => Ok(file),
        #[cfg(target_os = "macos")]
        Err(err) if err.raw_os_error() == Some(nix::errno::Errno::ENOATTR as i32) => {
            match open_nb() {
                Ok(file) => Ok(file),
                Err(err2)
                    if err2.raw_os_error() == Some(nix::errno::Errno::ENOATTR as i32)
                        && std::fs::symlink_metadata(path)
                            .is_ok_and(|meta| meta.file_type().is_file()) =>
                {
                    let mut opts = std::fs::OpenOptions::new();
                    opts.read(true);
                    if !base_flags.is_empty() {
                        opts.custom_flags(base_flags.bits());
                    }
                    opts.open(path)
                }
                Err(err2) => Err(err2),
            }
        }
        Err(err) => Err(err),
    }
}

/// Canonicalizes `path` as [`std::fs::canonicalize`] does, but without the
/// `\\?\` prefix that it adds on Windows when the plain form names the same
/// file. A message to a user and a path joined with `/` then keep the form
/// that Windows programs accept.
pub fn canonicalize_real_path(path: &Path) -> io::Result<std::path::PathBuf> {
    let canonical = std::fs::canonicalize(path)?;
    Ok(canonical
        .to_str()
        .and_then(without_verbatim_prefix)
        .map_or(canonical, std::path::PathBuf::from))
}

pub(super) fn without_verbatim_prefix(path: &str) -> Option<String> {
    const MAX_PATH: usize = 260;
    let rest = path.strip_prefix(r"\\?\")?;
    let (plain, parts) = if let Some(unc) = rest.strip_prefix(r"UNC\") {
        let mut names = unc.split('\\');
        let server = names.next().unwrap_or_default();
        let share = names.next().unwrap_or_default();
        if weavon_ast::is_name!(server, "" | "." | "?") || share.is_empty() {
            return None;
        }
        (format!(r"\\{unc}"), unc)
    } else {
        let bytes = rest.as_bytes();
        let has_drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\';
        if !has_drive {
            return None;
        }
        if rest.len() == 3 {
            return Some(rest.to_owned());
        }
        (rest.to_owned(), rest.at(3..))
    };
    let changes_meaning = |part: &str| {
        part.is_empty()
            || part.contains('/')
            || part.ends_with(['.', ' '])
            || is_windows_device_name(part)
    };
    let fits = plain.len() < MAX_PATH && !parts.split('\\').any(changes_meaning);
    fits.then_some(plain)
}

/// On Windows, opening a directory returns `PermissionDenied` and traversing
/// through a non-directory file (`a/x` when `a` is a file) returns `NotFound`;
/// map both to POSIX/GHC `IsADirectory` and `NotADirectory`.
pub(super) fn map_windows_open_error(path: impl AsRef<Path>, error: io::Error) -> io::Error {
    let path = path.as_ref();
    if cfg!(windows) {
        if error.kind() == io::ErrorKind::PermissionDenied && path.is_dir() {
            return io::Error::new(io::ErrorKind::IsADirectory, "Is a directory");
        }
        if error.kind() == io::ErrorKind::NotFound
            && path.ancestors().skip(1).any(|ancestor| {
                !ancestor.as_os_str().is_empty()
                    && std::fs::metadata(ancestor).is_ok_and(|meta| !meta.is_dir())
            })
        {
            return io::Error::new(io::ErrorKind::NotADirectory, "Not a directory");
        }
    }
    error
}

/// Opens a file to read. On Unix the open uses `O_NONBLOCK`, so that it
/// does not wait for the writer of a FIFO; a file that is not regular then
/// goes back to blocking reads.
fn open_without_waiting(path: &str) -> io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use nix::fcntl::{FcntlArg, OFlag, fcntl};
        let file = open_nonblock_unix(Path::new(path), false)?;
        if !file.metadata()?.is_file() {
            fcntl(&file, FcntlArg::F_SETFL(OFlag::empty())).map_err(io::Error::from)?;
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    std::fs::File::open(path).map_err(|error| map_windows_open_error(path, error))
}

pub(super) fn unsupported(path: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        weavon_ast::join_text!(path, ": file access is not available"),
    )
}

pub(super) fn not_available(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        weavon_ast::join_text!(what, ": system access is not available"),
    )
}

pub(super) fn copy_real_file(from: &str, to: &str) -> io::Result<()> {
    let destination = Path::new(to);
    if destination.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            weavon_ast::join_text!(to, ": the destination has no file name"),
        ));
    }
    let folder = match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let (temporary, file) = new_copy_file(folder)?;
    let copied = (|| {
        {
            let mut file = file;
            let mut input = std::fs::File::open(from)?;
            let metadata = input.metadata()?;
            if metadata.is_dir() {
                return Err(io::Error::from(io::ErrorKind::IsADirectory));
            }
            io::copy(&mut input, &mut file)?;
            // A file system without permissions (exFAT) refuses the change;
            // the copy is still correct.
            let _ = file.set_permissions(metadata.permissions());
        }
        std::fs::rename(&temporary, to)
    })();
    if copied.is_err() {
        remove_copy_file(&temporary);
    }
    copied
}

/// Makes a new temporary file in `folder` with a name that other users
/// cannot guess.
fn new_copy_file(folder: &Path) -> io::Result<(PathBuf, std::fs::File)> {
    use std::hash::{BuildHasher, RandomState};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNT: AtomicU64 = AtomicU64::new(0);
    let seed = RandomState::new();
    let process = std::process::id();
    let mut last_error = io::Error::from(io::ErrorKind::AlreadyExists);
    for _ in 0..100 {
        let suffix = seed.hash_one((process, COUNT.fetch_add(1, Ordering::Relaxed)));
        let path = folder.join(format!(".copyFile{process}-{suffix:016x}.tmp"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last_error = error,
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

/// Removes a temporary copy. Windows refuses to remove a read-only file, and
/// the copy has the permissions of its source.
fn remove_copy_file(path: &Path) {
    #[cfg(windows)]
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        #[allow(
            clippy::permissions_set_readonly_false,
            reason = "Windows has no mode bits; the flag only blocks the removal"
        )]
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(path, permissions);
    }
    let _ = std::fs::remove_file(path);
}

pub(super) fn list_real_directory(path: &str) -> io::Result<Vec<Text>> {
    std::fs::read_dir(path)?
        .map(|entry| {
            let name = entry?.file_name();
            name.into_string().map(Text::from).map_err(|name| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    weavon_ast::join_text!(name.display(), ": the name is not UTF-8"),
                )
            })
        })
        .collect()
}

pub(super) fn real_path_kind(path: &str, follow_links: bool) -> io::Result<PathKind> {
    let metadata = if follow_links {
        std::fs::metadata(path)
    } else {
        std::fs::symlink_metadata(path)
    };
    match metadata {
        Ok(metadata) if metadata.is_dir() => Ok(PathKind::Directory),
        Ok(metadata) if metadata.is_symlink() => Ok(PathKind::SymbolicLink),
        Ok(_) => Ok(PathKind::File),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(PathKind::Missing),
        Err(error) => Err(error),
    }
}

/// A host that has no access to the system.
///
/// Files come from a map in memory. The clock is fixed. Use this host for
/// tests, for the server and for WebAssembly.
///
/// The host is not in sandbox mode by default, because it models the pure
/// Pandoc monad, and Pandoc gives other messages in `--sandbox` mode. Use
/// [`PureHost::sandboxed`] for a host that models `--sandbox`.
#[derive(Debug, Default)]
pub struct PureHost {
    /// The files that the conversion can read, by path.
    pub files: BTreeMap<Text, Vec<u8>>,
    /// The time that [`Host::current_time`] returns.
    pub time: Timestamp,
    /// The environment variables.
    pub environment: BTreeMap<Text, Text>,
    /// The value that [`Host::is_sandboxed`] returns.
    pub sandboxed: bool,
}

impl PureHost {
    /// Makes an empty host in sandbox mode.
    pub fn sandboxed() -> Self {
        PureHost::default().with_sandboxed(true)
    }

    /// Sets the sandbox mode of the host.
    pub fn with_sandboxed(mut self, sandboxed: bool) -> Self {
        self.sandboxed = sandboxed;
        self
    }

    /// Returns the names under directory `path`: each file name and the
    /// first part of each longer path. `/` is the root of the absolute
    /// paths, and `.` or the empty path is the root of the relative paths.
    fn directory_entries<'a>(&'a self, path: &str) -> impl Iterator<Item = &'a str> {
        let prefix = match path.trim_end_matches('/') {
            "" if path.starts_with('/') => crate::shared::text_from("/"),
            "" | "." => Text::default(),
            directory => crate::shared::text_owned(weavon_ast::join_text!(directory, "/")),
        };
        self.files
            .range::<str, _>((
                std::ops::Bound::Included(prefix.as_str()),
                std::ops::Bound::Unbounded,
            ))
            .map_while(move |(key, _)| key.strip_prefix(prefix.as_str()))
            .filter_map(|rest| rest.split('/').next())
            .filter(|name| !name.is_empty())
    }
}

impl PureHost {
    fn lookup(&self, path: &str) -> Option<&Vec<u8>> {
        self.files.get(path).or_else(|| {
            if path.contains('\\') {
                self.files.get(path.replace('\\', "/").as_str())
            } else {
                None
            }
        })
    }
}

impl Host for PureHost {
    fn is_sandboxed(&self) -> bool {
        self.sandboxed
    }

    /// The host has no network, so it follows no redirect.
    fn supports_single_hop_fetch(&self) -> bool {
        true
    }

    fn read_file(&mut self, path: &str) -> io::Result<Vec<u8>> {
        self.lookup(path).cloned().ok_or_else(|| not_found(path))
    }

    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let bytes = self.lookup(path).ok_or_else(|| not_found(path))?;
        if bytes.len() > max_bytes {
            return Err(too_large(max_bytes));
        }
        Ok(bytes.clone())
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.lookup(path).is_some()
    }

    fn write_file(&mut self, path: &str, contents: &[u8]) -> io::Result<()> {
        self.files
            .insert(crate::shared::text_from(path), contents.to_vec());
        Ok(())
    }

    fn current_time(&mut self) -> Timestamp {
        self.time
    }

    fn environment_variable(&mut self, name: &str) -> Option<Text> {
        self.environment.get(name).cloned()
    }

    /// Lists the files of the map under `path` and the first part of each
    /// longer path. A map without such a file has no directory `path`.
    fn list_directory(&mut self, path: &str) -> io::Result<Vec<Text>> {
        let mut names: Vec<Text> = self
            .directory_entries(path)
            .map(crate::shared::text_from)
            .collect();
        names.sort_cold();
        names.dedup();
        if names.is_empty() {
            return Err(not_found(path));
        }
        Ok(names)
    }

    fn remove_file(&mut self, path: &str) -> io::Result<()> {
        self.files
            .remove(path)
            .map(drop)
            .ok_or_else(|| not_found(path))
    }

    /// Renames a file of the map.
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let contents = self.files.remove(from).ok_or_else(|| not_found(from))?;
        self.files.insert(crate::shared::text_from(to), contents);
        Ok(())
    }

    fn copy_file(&mut self, from: &str, to: &str) -> io::Result<()> {
        let contents = self
            .files
            .get(from)
            .cloned()
            .ok_or_else(|| not_found(from))?;
        self.files.insert(crate::shared::text_from(to), contents);
        Ok(())
    }

    /// A path of the map is a file. A path with entries in
    /// [`Host::list_directory`] is a directory. The map has no links.
    fn path_kind(&mut self, path: &str, _follow_links: bool) -> io::Result<PathKind> {
        Ok(if self.lookup(path).is_some() {
            PathKind::File
        } else if self.directory_entries(path).next().is_some() {
            PathKind::Directory
        } else {
            PathKind::Missing
        })
    }

    fn environment(&mut self) -> io::Result<Vec<(Text, Text)>> {
        Ok(self
            .environment
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect())
    }

    fn set_environment_variable(&mut self, name: &str, value: Option<&str>) -> io::Result<()> {
        match value {
            Some(value) => self.environment.insert(
                crate::shared::text_from(name),
                crate::shared::text_from(value),
            ),
            None => self.environment.remove(name),
        };
        Ok(())
    }
}

fn not_found(path: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        weavon_ast::join_text!(path, ": does not exist"),
    )
}
