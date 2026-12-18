//! `weavon setup pandoc`: the `pandoc` link to Weavon.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use weavon::ast::slicing::SliceExt as _;

use weavon::Result;

use super::super::doctor::{
    Pandoc, find_program, folder_of, is_this_file, is_this_program, path_dirs,
};
use super::{quote, row};

/// The file name of the link.
#[cfg(not(windows))]
const PANDOC_FILE: &str = "pandoc";
#[cfg(windows)]
const PANDOC_FILE: &str = "pandoc.exe";

/// The file name that keeps another program while the link has its name.
#[cfg(not(windows))]
const SAVED_FILE: &str = "pandoc.weavon-saved";
#[cfg(windows)]
const SAVED_FILE: &str = "pandoc.exe.weavon-saved";

/// What a folder holds under the name of the link.
#[derive(Debug, PartialEq, Eq)]
enum Existing {
    /// Nothing.
    Missing,
    /// A link, a hard link or a copy that runs this program.
    ThisProgram,
    /// A link to a program named `weavon` that is not this one, for example
    /// an older version or a removed one.
    OtherWeavon,
    /// Another program, or a file or a folder that is not a program.
    Other,
}

/// The spelling of the command. The old spelling keeps the folder and the
/// refusals of `weavon setup --as-pandoc` and `--unlink`, so old scripts
/// work as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spelling {
    /// `weavon setup pandoc` and `weavon setup pandoc --undo`.
    New,
    /// `weavon setup --as-pandoc` and `weavon setup --unlink`. With `force`,
    /// `--as-pandoc` saves another program in place of a refusal.
    Old { force: bool },
}

/// Runs `weavon setup pandoc` or `weavon setup --as-pandoc`.
pub(super) fn make(dir: Option<PathBuf>, spelling: Spelling) -> Result<String> {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let program = weavon_program(&path_var)?;
    let dir = match (dir, spelling) {
        (Some(dir), _) => dir,
        (None, Spelling::New) => {
            let dir = link_dir(&program, &path_var)?;
            let undo = "weavon setup pandoc --undo";
            return link(&program, &dir, &path_var, undo, spelling);
        }
        (None, Spelling::Old { .. }) => made(known_own_dir(&program)?)?,
    };
    let undo = weavon_data::concat2("weavon setup pandoc --undo --dir ", &quote(&dir));
    link(&program, &dir, &path_var, &undo, spelling)
}

/// Runs `weavon setup pandoc --undo` or `weavon setup --unlink`.
pub(super) fn undo(dir: Option<PathBuf>, spelling: Spelling) -> Result<String> {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let mut out = match (dir, spelling) {
        (Some(dir), _) => undo_in(&dir, spelling)?,
        (None, Spelling::New) => {
            let program = weavon_program(&path_var)?;
            undo_each(&undo_dirs(&program, &path_var))?
        }
        (None, Spelling::Old { .. }) => {
            undo_in(&known_own_dir(&weavon_program(&path_var)?)?, spelling)?
        }
    };
    let _ = writeln!(out, "{}", undo_note(&path_var));
    Ok(out)
}

/// Returns the `weavon` program that a link points to. A `weavon` on the
/// PATH that resolves to this program comes first: a package manager such
/// as Homebrew keeps that path across upgrades, while the file it points to
/// changes with each version. A copy with the same bytes does not count,
/// because anyone who can write a folder of the PATH can change a copy.
pub(super) fn weavon_program(path_var: &OsStr) -> Result<PathBuf> {
    if let Some(found) = find_program("weavon", path_var)
        && is_this_file(&found)
    {
        return Ok(absolute(&program_file(found)));
    }
    std::env::current_exe()
        .map(|path| absolute(&path))
        .map_err(|error| weavon::error::io_error("weavon", "getExecutablePath", &error))
}

/// Returns the file of a program that the PATH search found. On Windows
/// the search gives the name without `.exe`.
fn program_file(path: PathBuf) -> PathBuf {
    if path.is_file() {
        path
    } else {
        path.with_extension("exe")
    }
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Returns the folder of weavon when the user can write to it, else the
/// per-user program folder.
fn own_dir(program: &Path) -> Option<PathBuf> {
    let folder = folder_of(program);
    if is_writable(folder) {
        Some(folder.to_path_buf())
    } else {
        user_bin_dir()
    }
}

/// Returns the folder of a new link, and makes the per-user program folder
/// when the link goes there.
fn link_dir(program: &Path, path_var: &OsStr) -> Result<PathBuf> {
    let own = known_own_dir(program)?;
    let dir = match Pandoc::find(path_var) {
        Pandoc::Weavon(found) => folder_of(&found).to_path_buf(),
        Pandoc::Other(found)
            if !comes_before(&own, folder_of(&found), path_var)
                && is_writable(folder_of(&found)) =>
        {
            folder_of(&found).to_path_buf()
        }
        Pandoc::Other(_) | Pandoc::Missing => own,
    };
    made(dir)
}

/// Returns [`own_dir`], or an error when the home folder is not known.
fn known_own_dir(program: &Path) -> Result<PathBuf> {
    own_dir(program).ok_or_else(|| {
        crate::app_err_fmt(format_args!(
            "weavon setup: {} is not writable and the home folder is not known.\n\
             Use --dir DIR to choose the folder of the link.",
            folder_of(program).display()
        ))
    })
}

fn made(dir: PathBuf) -> Result<PathBuf> {
    std::fs::create_dir_all(&dir).map_err(|error| {
        weavon::error::io_error(&dir.to_string_lossy(), "createDirectory", &error)
    })?;
    Ok(dir)
}

/// Returns the folders that hold a link to weavon or a saved pandoc.
fn undo_dirs(program: &Path, path_var: &OsStr) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let candidates = path_dirs(path_var).chain(own_dir(program));
    for dir in candidates {
        if dirs.iter().any(|seen| same_dir(seen, &dir)) {
            continue;
        }
        let linked = matches!(
            classify(&dir.join(PANDOC_FILE)),
            Existing::ThisProgram | Existing::OtherWeavon
        );
        if linked || exists(&dir.join(SAVED_FILE)) {
            dirs.push(dir);
        }
    }
    dirs
}

fn comes_before(a: &Path, b: &Path, path_var: &OsStr) -> bool {
    let place = |dir: &Path| path_dirs(path_var).position(|entry| same_dir(&entry, dir));
    matches!((place(a), place(b)), (Some(a), Some(b)) if a < b)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Returns whether anything, also a broken link, has the name `path`.
fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Returns the per-user program folder, the folder that the installers use.
#[cfg(not(windows))]
fn user_bin_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".local").join("bin"))
}

#[cfg(windows)]
fn user_bin_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|dir| !dir.is_empty())
        .map(|dir| {
            PathBuf::from(dir)
                .join("Programs")
                .join("Weavon")
                .join("bin")
        })
}

/// Returns whether the user can make a file in `dir`. The check makes and
/// removes a probe file, because the permission bits do not show an
/// access control list or a read-only file system.
fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(weavon::ast::join_text!(
        ".weavon-setup-probe-",
        std::process::id()
    ));
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if made {
        let _ = std::fs::remove_file(&probe);
    }
    made
}

/// Returns whether `path` has the exact file name of the Weavon binary
/// (`weavon` on Unix, `weavon.exe` case-insensitively on Windows), rejecting
/// unrelated scripts such as `weavon.sh`.
#[cfg(not(windows))]
fn is_weavon_binary_name(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new("weavon"))
}

#[cfg(windows)]
fn is_weavon_binary_name(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.eq_ignore_ascii_case("weavon.exe"))
}

/// Embedded ASCII marker present in every debug and stripped `weavon` binary.
const WEAVON_BINARY_MARKER: &[u8] = b"weavon setup --as-pandoc";

/// Upper bound on bytes scanned when verifying a native `weavon` binary.
const MAX_IDENTITY_SCAN_BYTES: u64 = 256 * 1024 * 1024;

/// Returns whether `header` begins with a native executable binary header
/// (ELF, Mach-O / fat Mach-O, or Windows PE `MZ`).
fn has_native_executable_magic(header: &[u8]) -> bool {
    if header.len() >= 2 && header[0] == b'M' && header[1] == b'Z' {
        return true;
    }
    let Some(magic) = header.get(..4) else {
        return false;
    };
    matches!(
        magic,
        [0x7f, b'E', b'L', b'F']
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xcf, 0xfa, 0xed, 0xfe]
            | [0xfe, 0xed, 0xfa, 0xce]
            | [0xce, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe]
            | [0xbe, 0xba, 0xfe, 0xca]
            | [0xca, 0xfe, 0xba, 0xbf]
            | [0xbf, 0xba, 0xfe, 0xca]
    )
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else {
        return true;
    };
    let mut offset = 0usize;
    while let Some(pos) = haystack.at(offset..).iter().position(|&b| b == first) {
        let after = offset + pos + 1;
        if haystack.get(after..after + rest.len()) == Some(rest) {
            return true;
        }
        offset = after;
    }
    false
}

/// Returns whether `path` is a native executable binary (ELF, Mach-O / fat
/// Mach-O, or Windows PE `MZ`) that contains Weavon's embedded identity bytes.
///
/// Rejects `#!` scripts, plain text files, and unrelated native executables
/// without executing them, using a bounded streaming chunk scan.
fn is_weavon_binary(path: &Path) -> bool {
    use std::io::Read;

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_IDENTITY_SCAN_BYTES {
        return false;
    }

    const CHUNK_SIZE: usize = 64 * 1024;
    let overlap = WEAVON_BINARY_MARKER.len().saturating_sub(1);
    let mut buf = vec![0u8; overlap + CHUNK_SIZE];
    let mut carry = 0usize;
    let mut checked_magic = false;
    let mut total_read = 0u64;

    loop {
        if total_read >= MAX_IDENTITY_SCAN_BYTES {
            return false;
        }
        let remaining = usize::try_from(MAX_IDENTITY_SCAN_BYTES - total_read)
            .unwrap_or(CHUNK_SIZE)
            .min(CHUNK_SIZE);
        let n = match file.read(buf.at_mut(carry..carry + remaining)) {
            Ok(0) => return false,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        };
        total_read = total_read.saturating_add(n as u64);
        let window_len = carry + n;
        let window = buf.at(..window_len);
        if !checked_magic {
            if window_len < 4 && !has_native_executable_magic(window) {
                carry = window_len;
                continue;
            }
            if !has_native_executable_magic(window) {
                return false;
            }
            checked_magic = true;
        }
        if contains_subslice(window, WEAVON_BINARY_MARKER) {
            return true;
        }
        if window_len >= overlap {
            buf.copy_within(window_len - overlap..window_len, 0);
            carry = overlap;
        } else {
            carry = window_len;
        }
    }
}

/// Returns what `path` is, without following a link for the check of its
/// existence.
fn classify(path: &Path) -> Existing {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Existing::Missing;
    };
    if is_this_program(path) {
        return Existing::ThisProgram;
    }
    let names_weavon = if meta.is_symlink() {
        match std::fs::canonicalize(path) {
            Ok(resolved) => {
                resolved.is_file()
                    && is_weavon_binary_name(&resolved)
                    && is_weavon_binary(&resolved)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => std::fs::read_link(path)
                .is_ok_and(|target| {
                    !target.to_string_lossy().ends_with(['/', '\\'])
                        && is_weavon_binary_name(&target)
                }),
            Err(_) => false,
        }
    } else if meta.is_file() {
        // A regular file (for example a Windows hard link or copy left behind
        // after `weavon.exe` was upgraded) is still Weavon-owned when it has
        // native executable magic and Weavon's embedded identity marker.
        is_weavon_binary(path)
    } else {
        false
    };
    if names_weavon {
        Existing::OtherWeavon
    } else {
        Existing::Other
    }
}

/// Returns the target of a new link in `dir`. A link next to the program
/// uses the bare file name, as `install.sh` does, so the pair can move as
/// one folder.
#[cfg(any(not(windows), test))]
fn link_target(program: &Path, dir: &Path) -> PathBuf {
    match program.file_name() {
        Some(name) if same_dir(folder_of(program), dir) => PathBuf::from(name),
        _ => program.to_path_buf(),
    }
}

#[cfg(not(windows))]
fn make_link(program: &Path, dir: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(link_target(program, dir), link)
}

/// Windows needs a special right for a symbolic link, so the command makes
/// a hard link, or a copy when the link is on another drive.
#[cfg(windows)]
fn make_link(program: &Path, _dir: &Path, link: &Path) -> std::io::Result<()> {
    std::fs::hard_link(program, link).or_else(|_| std::fs::copy(program, link).map(|_| ()))
}

/// Returns the first writable folder of the PATH that comes before the
/// folder of `found`.
fn earlier_writable_path_dir(found: &Path, path_var: &OsStr) -> Option<PathBuf> {
    path_dirs(path_var)
        .take_while(|dir| !same_dir(dir, folder_of(found)))
        .find(|dir| dir.is_dir() && is_writable(dir))
}

/// Makes `DIR/pandoc` run `program`.
fn link(
    program: &Path,
    dir: &Path,
    path_var: &OsStr,
    undo: &str,
    spelling: Spelling,
) -> Result<String> {
    let link = dir.join(PANDOC_FILE);
    let saved = dir.join(SAVED_FILE);
    let io = |path: &Path, operation: &str, error: std::io::Error| {
        weavon::error::io_error(&path.to_string_lossy(), operation, &error)
    };
    if std::fs::symlink_metadata(&link).is_ok_and(|meta| meta.is_dir()) {
        return Err(crate::app_err_fmt(format_args!(
            "weavon setup: {} is a folder, so weavon setup changed nothing.\n\
             Move the folder, or use --dir DIR to make the link in another folder.",
            link.display()
        )));
    }
    remove_aside_links(dir);
    let mut out = String::new();
    let existing = classify(&link);
    if existing == Existing::Other && spelling == (Spelling::Old { force: false }) {
        return Err(old_refusal(&link, dir, path_var));
    }
    if existing == Existing::ThisProgram {
        let _ = writeln!(
            out,
            "{} already runs weavon. Nothing changed.",
            link.display()
        );
    } else {
        if !dir.is_dir() {
            return Err(crate::app_err_fmt(format_args!(
                "weavon setup: {} is not a folder.",
                dir.display()
            )));
        }
        match existing {
            Existing::Other if exists(&saved) => {
                return Err(crate::app_err_fmt(format_args!(
                    "weavon setup: {} is another program, and {} already exists, so weavon setup changed nothing.\n\
                     Move {} to another folder, then run 'weavon setup pandoc' again.",
                    link.display(),
                    saved.display(),
                    saved.display()
                )));
            }
            Existing::Other => {
                std::fs::rename(&link, &saved).map_err(|error| io(&link, "renameFile", error))?;
                let _ = writeln!(
                    out,
                    "Saved the old {} as {}.",
                    link.display(),
                    saved.display()
                );
            }
            Existing::OtherWeavon => {
                remove_link(&link).map_err(|error| io(&link, "removeFile", error))?;
            }
            Existing::Missing | Existing::ThisProgram => {}
        }
        if let Err(error) = make_link(program, dir, &link) {
            if existing == Existing::Other && !exists(&link) {
                let _ = std::fs::rename(&saved, &link);
            }
            return Err(io(&link, "createLink", error));
        }
        let _ = writeln!(
            out,
            "Created {}, which runs weavon as pandoc.",
            link.display()
        );
    }
    let _ = writeln!(out, "{}", path_note(dir, path_var));
    let _ = writeln!(
        out,
        "PDF note: 'pandoc notes.md -o notes.pdf' keeps Pandoc's pdflatex default; run 'weavon notes.md -o notes.pdf' to use the built-in PDF engine with no TeX."
    );
    let _ = writeln!(out, "To undo, run '{undo}'.");
    Ok(out)
}

/// Returns the error of `weavon setup --as-pandoc` without `--force` when
/// another program has the name of the link.
fn old_refusal(link: &Path, dir: &Path, path_var: &OsStr) -> weavon::Error {
    let mut text = format!(
        "weavon setup: {} is another program, so weavon setup left it in place.\n\
         Run 'weavon setup pandoc --dir {}' to move it to {} and make the link.",
        link.display(),
        quote(dir),
        SAVED_FILE
    );
    if let Some(earlier) = earlier_writable_path_dir(link, path_var) {
        let _ = write!(
            text,
            "\nOr run 'weavon setup pandoc --dir {}' to make the link earlier on the PATH.",
            quote(&earlier)
        );
    }
    crate::app_err(&text)
}

/// Removes `link`, a link to weavon. Windows cannot remove a running program
/// or a hard link to one, but it can rename it. So on Windows the link moves
/// aside, and [`remove_aside_links`] removes it on a later run.
fn remove_link(link: &Path) -> std::io::Result<()> {
    let Err(error) = std::fs::remove_file(link) else {
        return Ok(());
    };
    if !cfg!(windows) {
        return Err(error);
    }
    let free = (0..100)
        .map(|n| link.with_file_name(format!("{}{}-{n}", aside_prefix(), std::process::id())))
        .find(|path| !exists(path));
    let Some(aside) = free else {
        return Err(error);
    };
    std::fs::rename(link, &aside).map_err(|_| error)
}

/// Removes each link to weavon in `dir` that [`remove_link`] moved aside.
fn remove_aside_links(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = aside_prefix();
    for entry in entries.flatten() {
        let path = entry.path();
        let aside = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&prefix));
        if aside
            && matches!(
                classify(&path),
                Existing::ThisProgram | Existing::OtherWeavon
            )
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn aside_prefix() -> String {
    weavon::ast::join_text!(PANDOC_FILE, ".weavon-old-")
}

/// Returns one line that says whether the PATH finds the link.
fn path_note(dir: &Path, path_var: &OsStr) -> String {
    match Pandoc::find(path_var) {
        Pandoc::Weavon(found) if same_dir(folder_of(&found), dir) => weavon::ast::join_text!(
            "Drop-in mode is on. The command pandoc now runs Weavon in Pandoc ",
            weavon::PANDOC_VERSION,
            " mode."
        ),
        Pandoc::Weavon(found) => weavon::ast::join_text!(
            "Drop-in mode is on, through the link ",
            found.display(),
            " that comes first on the PATH."
        ),
        Pandoc::Other(found) => {
            let mut note = format!(
                "The PATH finds {} first. Put {} before {} on the PATH to turn drop-in mode on",
                found.display(),
                dir.display(),
                folder_of(&found).display()
            );
            if let Some(earlier) = earlier_writable_path_dir(&found, path_var) {
                let _ = write!(
                    note,
                    ", or run 'weavon setup pandoc --dir {}'",
                    quote(&earlier)
                );
            }
            note.push('.');
            note
        }
        Pandoc::Missing => weavon::ast::join_text!(
            dir.display(),
            " is not on the PATH. Add it to the PATH to turn drop-in mode on."
        ),
    }
}

fn undo_each(dirs: &[PathBuf]) -> Result<String> {
    if dirs.is_empty() {
        return Ok("Found no pandoc link to weavon. Nothing changed.\n".to_owned());
    }
    let blocked = dirs.iter().find(|dir| {
        classify(&dir.join(PANDOC_FILE)) == Existing::Other && exists(&dir.join(SAVED_FILE))
    });
    if let Some(dir) = blocked {
        return Err(undo_refusal(dir));
    }
    dirs.iter().map(|dir| undo_in(dir, Spelling::New)).collect()
}

/// Returns the error of `--undo` in a folder where another program has the
/// name of the link and a saved program also exists.
fn undo_refusal(dir: &Path) -> weavon::Error {
    let link = dir.join(PANDOC_FILE);
    let saved = dir.join(SAVED_FILE);
    crate::app_err_fmt(format_args!(
        "weavon setup: {} is another program, and {} also exists, so weavon setup changed nothing.\n\
         Remove {} and run 'weavon setup pandoc --undo' again to put back the saved program, or remove {} to keep {}.",
        link.display(),
        saved.display(),
        link.display(),
        saved.display(),
        link.display()
    ))
}

/// Removes a link to weavon at `DIR/pandoc` and moves
/// `DIR/pandoc.weavon-saved` back to `DIR/pandoc`.
fn undo_in(dir: &Path, spelling: Spelling) -> Result<String> {
    let link = dir.join(PANDOC_FILE);
    let saved = dir.join(SAVED_FILE);
    let io = |path: &Path, operation: &str, error: std::io::Error| {
        weavon::error::io_error(&path.to_string_lossy(), operation, &error)
    };
    remove_aside_links(dir);
    match (classify(&link), exists(&saved)) {
        (Existing::Missing, false) => Ok(weavon::ast::join_text!(
            dir.display(),
            " has no pandoc link. Nothing changed.\n"
        )),
        (Existing::Other, false) if spelling == Spelling::New => Ok(weavon::ast::join_text!(
            link.display(),
            " is another program. Nothing changed.\n"
        )),
        (Existing::Other, false) => Err(crate::app_err_fmt(format_args!(
            "weavon setup: {} is another program, so weavon setup left it in place.",
            link.display()
        ))),
        (Existing::Other, true) => Err(undo_refusal(dir)),
        (Existing::ThisProgram | Existing::OtherWeavon, false) => {
            remove_link(&link).map_err(|error| io(&link, "removeFile", error))?;
            Ok(weavon::ast::join_text!(
                "Removed ",
                link.display(),
                ". Drop-in mode is off in ",
                dir.display(),
                ".\n"
            ))
        }
        (existing, true) => {
            if existing != Existing::Missing {
                remove_link(&link).map_err(|error| io(&link, "removeFile", error))?;
            }
            std::fs::rename(&saved, &link).map_err(|error| io(&saved, "renameFile", error))?;
            Ok(weavon::ast::join_text!(
                "Restored ",
                link.display(),
                " from ",
                saved.display(),
                ".\n"
            ))
        }
    }
}

/// Returns one line that names the program that the command pandoc runs
/// after the undo.
fn undo_note(path_var: &OsStr) -> String {
    match Pandoc::find(path_var) {
        Pandoc::Missing => "Drop-in mode is off. No pandoc is on the PATH.".to_owned(),
        Pandoc::Other(found) => weavon::ast::join_text!(
            "Drop-in mode is off. The command pandoc now runs ",
            found.display(),
            "."
        ),
        Pandoc::Weavon(found) => weavon::ast::join_text!(
            "Drop-in mode is still on, through ",
            found.display(),
            ". Run 'weavon setup pandoc --undo' to remove that link."
        ),
    }
}

/// Writes the drop-in lines of `weavon setup` without an option.
pub(super) fn status(out: &mut String, path_var: &OsStr) {
    match Pandoc::find(path_var) {
        Pandoc::Weavon(found) => {
            let _ = writeln!(
                out,
                "Drop-in mode is on. The pandoc at {} runs weavon.",
                found.display()
            );
            row(out, "Turn it off", "weavon setup pandoc --undo");
        }
        Pandoc::Other(found) => {
            let _ = writeln!(
                out,
                "Drop-in mode is off. The pandoc at {} is another program.",
                found.display()
            );
            row(out, "Turn it on", "weavon setup pandoc");
        }
        Pandoc::Missing => {
            out.push_str("Drop-in mode is off. No pandoc is on the PATH.\n");
            row(out, "Turn it on", "weavon setup pandoc");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::Dir;
    use super::*;
    use weavon::Error;

    fn this() -> PathBuf {
        std::env::current_exe().unwrap_or_default()
    }

    fn link_here(dir: &Path) -> Result<String> {
        link(
            &this(),
            dir,
            OsStr::new(""),
            "weavon setup pandoc --undo",
            Spelling::New,
        )
    }

    /// Writes a program that the PATH search finds.
    fn write_program(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[cfg(unix)]
    fn path_of(dirs: &[&Path]) -> std::ffi::OsString {
        std::env::join_paths(dirs).unwrap()
    }

    #[test]
    fn a_link_next_to_the_program_uses_the_bare_name() {
        let dir = Dir::new("target");
        let program = dir.0.join("weavon");
        std::fs::write(&program, "x").unwrap_or_default();
        assert_eq!(link_target(&program, &dir.0), PathBuf::from("weavon"));
        let other = dir.0.join("other");
        std::fs::create_dir_all(&other).unwrap_or_default();
        assert_eq!(link_target(&program, &other), program);
    }

    #[cfg(unix)]
    #[test]
    fn classify_tells_a_weavon_link_from_another_program() {
        let dir = Dir::new("classify");
        let pandoc = dir.0.join("pandoc");
        assert_eq!(classify(&pandoc), Existing::Missing);
        std::os::unix::fs::symlink("/nowhere/weavon", &pandoc).unwrap_or_default();
        assert_eq!(classify(&pandoc), Existing::OtherWeavon);
        std::fs::remove_file(&pandoc).unwrap_or_default();
        std::os::unix::fs::symlink("/nowhere/weavon.sh", &pandoc).unwrap_or_default();
        assert_eq!(classify(&pandoc), Existing::Other);
        std::fs::remove_file(&pandoc).unwrap_or_default();
        let other_program = dir.0.join("other-tool");
        std::fs::write(&other_program, "#!/bin/sh\n").unwrap_or_default();
        std::os::unix::fs::symlink(&other_program, &pandoc).unwrap_or_default();
        assert_eq!(classify(&pandoc), Existing::Other);
        std::fs::remove_file(&pandoc).unwrap_or_default();
        std::fs::write(&pandoc, "#!/bin/sh\n").unwrap_or_default();
        assert_eq!(classify(&pandoc), Existing::Other);
        std::fs::remove_file(&pandoc).unwrap_or_default();
        std::os::unix::fs::symlink(this(), &pandoc).unwrap_or_default();
        assert_eq!(classify(&pandoc), Existing::ThisProgram);
    }

    #[test]
    fn link_saves_another_program_and_undo_puts_back_the_same_bytes() {
        let dir = Dir::new("save");
        let pandoc = dir.0.join(PANDOC_FILE);
        let saved = dir.0.join(SAVED_FILE);
        let old = b"#!/bin/sh\necho pandoc 3.14\n";
        write_program(&pandoc, old);

        let out = link_here(&dir.0).unwrap();
        assert!(
            out.starts_with(&format!(
                "Saved the old {} as {}.\nCreated {}, which runs weavon as pandoc.\n",
                pandoc.display(),
                saved.display(),
                pandoc.display()
            )),
            "{out}"
        );
        assert!(
            out.ends_with("To undo, run 'weavon setup pandoc --undo'.\n"),
            "{out}"
        );
        assert_eq!(classify(&pandoc), Existing::ThisProgram);
        assert_eq!(std::fs::read(&saved).unwrap(), old);

        let again = link_here(&dir.0).unwrap();
        assert!(
            again.contains("already runs weavon. Nothing changed."),
            "{again}"
        );
        assert_eq!(std::fs::read(&saved).unwrap(), old);

        assert_eq!(
            undo_in(&dir.0, Spelling::New).unwrap(),
            format!("Restored {} from {}.\n", pandoc.display(), saved.display())
        );
        assert_eq!(std::fs::read(&pandoc).unwrap(), old);
        assert!(!exists(&saved));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&pandoc).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        assert_eq!(
            undo_in(&dir.0, Spelling::New).unwrap(),
            format!(
                "{} is another program. Nothing changed.\n",
                pandoc.display()
            )
        );
        assert_eq!(std::fs::read(&pandoc).unwrap(), old);
    }

    #[test]
    fn two_other_programs_at_both_names_change_nothing() {
        let dir = Dir::new("both");
        let pandoc = dir.0.join(PANDOC_FILE);
        let saved = dir.0.join(SAVED_FILE);
        write_program(&pandoc, b"new pandoc");
        write_program(&saved, b"old pandoc");

        let err = link_here(&dir.0).unwrap_err();
        assert!(matches!(err, Error::App(_)), "{err}");
        assert!(
            err.to_string()
                .contains("then run 'weavon setup pandoc' again"),
            "{err}"
        );
        let err = undo_in(&dir.0, Spelling::New).unwrap_err();
        assert!(matches!(err, Error::App(_)), "{err}");
        assert!(
            err.to_string()
                .contains("run 'weavon setup pandoc --undo' again"),
            "{err}"
        );
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"new pandoc");
        assert_eq!(std::fs::read(&saved).unwrap(), b"old pandoc");
    }

    #[test]
    fn a_saved_program_with_no_link_converges_both_ways() {
        let dir = Dir::new("converge");
        let pandoc = dir.0.join(PANDOC_FILE);
        let saved = dir.0.join(SAVED_FILE);
        write_program(&saved, b"old pandoc");
        assert_eq!(
            undo_in(&dir.0, Spelling::New).unwrap(),
            format!("Restored {} from {}.\n", pandoc.display(), saved.display())
        );
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"old pandoc");

        std::fs::rename(&pandoc, &saved).unwrap();
        let out = link_here(&dir.0).unwrap();
        assert!(out.starts_with("Created "), "{out}");
        assert_eq!(classify(&pandoc), Existing::ThisProgram);
        assert_eq!(std::fs::read(&saved).unwrap(), b"old pandoc");
        undo_in(&dir.0, Spelling::New).unwrap();
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"old pandoc");
        assert!(!exists(&saved));
    }

    #[cfg(unix)]
    #[test]
    fn a_script_or_a_foreign_binary_named_weavon_is_saved_and_put_back() {
        let dir = Dir::new("named-weavon");
        let other_bin = dir.0.join("other");
        std::fs::create_dir_all(&other_bin).unwrap();
        let fake_weavon = other_bin.join("weavon");
        let script = dir.0.join("weavon.sh");
        let pandoc = dir.0.join(PANDOC_FILE);
        let saved = dir.0.join(SAVED_FILE);
        for (target, bytes) in [
            (&script, &b"#!/bin/sh\necho custom\n"[..]),
            (
                &fake_weavon,
                &b"#!/bin/sh\necho 'weavon setup --as-pandoc'\n"[..],
            ),
            (
                &fake_weavon,
                &b"\x7fELF\x02\x01\x01\x00unrelated binary"[..],
            ),
            (
                &fake_weavon,
                &b"\xcf\xfa\xed\xfe\x00\x00\x00\x00unrelated binary"[..],
            ),
            (&fake_weavon, &b"MZ\x90\x00unrelated binary"[..]),
        ] {
            std::fs::write(target, bytes).unwrap();
            std::os::unix::fs::symlink(target, &pandoc).unwrap();
            assert_eq!(classify(&pandoc), Existing::Other);
            assert!(
                undo_in(&dir.0, Spelling::New)
                    .unwrap()
                    .ends_with("is another program. Nothing changed.\n")
            );
            link_here(&dir.0).unwrap();
            assert_eq!(classify(&pandoc), Existing::ThisProgram);
            assert_eq!(std::fs::read_link(&saved).ok().as_ref(), Some(target));
            undo_in(&dir.0, Spelling::New).unwrap();
            assert_eq!(std::fs::read_link(&pandoc).ok().as_ref(), Some(target));
            assert!(!exists(&saved));
            std::fs::remove_file(&pandoc).unwrap();
        }

        for magic in [
            &b"\x7fELF\x02\x01\x01\x00"[..],
            &b"\xcf\xfa\xed\xfe\x00\x00\x00\x00"[..],
            &b"MZ\x90\x00"[..],
        ] {
            let mut bytes = Vec::with_capacity(64 * 1024 + 64);
            bytes.extend_from_slice(magic);
            bytes.resize(64 * 1024 - 5, 0);
            bytes.extend_from_slice(WEAVON_BINARY_MARKER);
            std::fs::write(&fake_weavon, &bytes).unwrap();
            std::os::unix::fs::symlink(&fake_weavon, &pandoc).unwrap();
            assert_eq!(classify(&pandoc), Existing::OtherWeavon);
            link_here(&dir.0).unwrap();
            assert_eq!(classify(&pandoc), Existing::ThisProgram);
            assert!(!exists(&saved));
            undo_in(&dir.0, Spelling::New).unwrap();
            assert_eq!(classify(&pandoc), Existing::Missing);
        }
        assert!(is_weavon_binary(&this()));
    }

    #[test]
    fn a_regular_file_is_weavon_only_with_native_magic_and_the_marker() {
        let dir = Dir::new("regular-file-weavon");
        let pandoc = dir.0.join(PANDOC_FILE);
        for other in [
            &b"#!/bin/sh\necho 'weavon setup --as-pandoc'\n"[..],
            &b"\x7fELF\x02\x01\x01\x00unrelated pandoc"[..],
            &b"\xcf\xfa\xed\xfe\x00\x00\x00\x00unrelated pandoc"[..],
            &b"MZ\x90\x00unrelated pandoc"[..],
        ] {
            std::fs::write(&pandoc, other).unwrap();
            assert_eq!(classify(&pandoc), Existing::Other);
        }
        std::fs::remove_file(&pandoc).unwrap();
        for magic in [
            &b"\x7fELF\x02\x01\x01\x00"[..],
            &b"\xcf\xfa\xed\xfe\x00\x00\x00\x00"[..],
            &b"MZ\x90\x00"[..],
        ] {
            let mut old_weavon = magic.to_vec();
            old_weavon.extend_from_slice(b"older weavon build\0");
            old_weavon.extend_from_slice(WEAVON_BINARY_MARKER);
            std::fs::write(&pandoc, &old_weavon).unwrap();
            assert_eq!(classify(&pandoc), Existing::OtherWeavon);
            link_here(&dir.0).unwrap();
            assert_eq!(classify(&pandoc), Existing::ThisProgram);
            assert!(!exists(&dir.0.join(SAVED_FILE)));
            undo_in(&dir.0, Spelling::New).unwrap();
            assert_eq!(classify(&pandoc), Existing::Missing);
        }
    }

    #[test]
    fn undo_leaves_another_program_in_place() {
        let dir = Dir::new("unlink");
        let pandoc = dir.0.join(PANDOC_FILE);
        std::fs::write(&pandoc, "not weavon").unwrap();
        assert!(
            undo_in(&dir.0, Spelling::New)
                .unwrap()
                .ends_with("is another program. Nothing changed.\n")
        );
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"not weavon");
        let empty = Dir::new("unlink-empty");
        assert!(
            undo_in(&empty.0, Spelling::New)
                .unwrap()
                .ends_with("has no pandoc link. Nothing changed.\n")
        );
    }

    #[test]
    fn a_probe_tells_a_writable_folder() {
        let dir = Dir::new("probe");
        assert!(is_writable(&dir.0));
        assert!(!is_writable(&dir.0.join("missing")));
        assert_eq!(std::fs::read_dir(&dir.0).map(Iterator::count).ok(), Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn the_link_goes_next_to_weavon_or_next_to_the_pandoc_that_comes_first() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = Dir::new("link-dir");
        let own = root.0.join("own");
        let theirs = root.0.join("theirs");
        let earlier = root.0.join("earlier");
        for dir in [&own, &theirs, &earlier] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let program = own.join("weavon");
        write_program(&theirs.join(PANDOC_FILE), b"#!/bin/sh\n");

        assert_eq!(link_dir(&program, &path_of(&[&own])).unwrap(), own);
        assert_eq!(link_dir(&program, &path_of(&[&own, &theirs])).unwrap(), own);
        assert_eq!(
            link_dir(&program, &path_of(&[&theirs, &own])).unwrap(),
            theirs
        );
        assert_eq!(link_dir(&program, &path_of(&[&theirs])).unwrap(), theirs);

        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o555)).unwrap();
        if !is_writable(&theirs) {
            let path = path_of(&[&earlier, &theirs, &own]);
            assert_eq!(link_dir(&program, &path).unwrap(), own);
            let note = path_note(&own, &path);
            assert!(
                note.starts_with(&format!(
                    "The PATH finds {} first. Put {} before {} on the PATH",
                    theirs.join(PANDOC_FILE).display(),
                    own.display(),
                    theirs.display()
                )) && note.ends_with(&format!(
                    ", or run 'weavon setup pandoc --dir {}'.",
                    quote(&earlier)
                )),
                "{note}"
            );
        }
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o755)).unwrap();

        let linked = root.0.join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(this(), linked.join(PANDOC_FILE)).unwrap();
        assert_eq!(
            link_dir(&program, &path_of(&[&linked, &theirs])).unwrap(),
            linked
        );
    }

    #[cfg(unix)]
    #[test]
    fn undo_visits_each_folder_with_a_link_or_a_saved_program() {
        let root = Dir::new("undo-dirs");
        let [linked, other, saved_only, empty, own] =
            ["linked", "other", "saved", "empty", "own"].map(|name| root.0.join(name));
        for dir in [&linked, &other, &saved_only, &empty, &own] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::os::unix::fs::symlink(this(), linked.join(PANDOC_FILE)).unwrap();
        write_program(&other.join(PANDOC_FILE), b"other pandoc");
        write_program(&saved_only.join(SAVED_FILE), b"old pandoc");
        std::os::unix::fs::symlink("/removed/weavon", own.join(PANDOC_FILE)).unwrap();
        let program = own.join("weavon");
        let path = path_of(&[
            &linked,
            &other,
            &linked,
            &saved_only,
            &empty,
            Path::new("relative"),
        ]);

        let dirs = undo_dirs(&program, &path);
        assert_eq!(dirs, [linked.clone(), saved_only.clone(), own.clone()]);
        undo_each(&dirs).unwrap();
        assert!(!exists(&linked.join(PANDOC_FILE)));
        assert!(!exists(&own.join(PANDOC_FILE)));
        assert_eq!(
            std::fs::read(saved_only.join(PANDOC_FILE)).unwrap(),
            b"old pandoc"
        );
        assert_eq!(
            std::fs::read(other.join(PANDOC_FILE)).unwrap(),
            b"other pandoc"
        );
        assert!(undo_dirs(&program, &path).is_empty());
        assert_eq!(
            undo_each(&[]).unwrap(),
            "Found no pandoc link to weavon. Nothing changed.\n"
        );

        std::os::unix::fs::symlink(this(), linked.join(PANDOC_FILE)).unwrap();
        write_program(&other.join(SAVED_FILE), b"old pandoc");
        let refused = undo_each(&[linked.clone(), other.clone()]).unwrap_err();
        assert!(refused.to_string().contains("changed nothing"), "{refused}");
        assert_eq!(classify(&linked.join(PANDOC_FILE)), Existing::ThisProgram);
        assert_eq!(
            std::fs::read(other.join(PANDOC_FILE)).unwrap(),
            b"other pandoc"
        );
        assert_eq!(
            std::fs::read(other.join(SAVED_FILE)).unwrap(),
            b"old pandoc"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_link_into_a_package_folder_keeps_its_target() {
        let root = Dir::new("keg");
        let cellar = root.0.join("Cellar/pandoc/3.14/bin");
        let bin = root.0.join("bin");
        std::fs::create_dir_all(&cellar).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let keg = cellar.join("pandoc");
        let keg_bytes = b"#!/bin/sh\necho pandoc 3.14\n";
        write_program(&keg, keg_bytes);
        let target = Path::new("../Cellar/pandoc/3.14/bin/pandoc");
        std::os::unix::fs::symlink(target, bin.join(PANDOC_FILE)).unwrap();
        let path = path_of(&[&bin]);

        let dir = link_dir(&this(), &path).unwrap();
        assert_eq!(dir, bin);
        let out = link(
            &this(),
            &dir,
            &path,
            "weavon setup pandoc --undo",
            Spelling::New,
        )
        .unwrap();
        assert!(
            out.contains("Drop-in mode is on. The command pandoc now runs Weavon"),
            "{out}"
        );
        let saved = bin.join(SAVED_FILE);
        assert_eq!(std::fs::read_link(&saved).unwrap(), target);
        assert_eq!(std::fs::read(&saved).unwrap(), keg_bytes);

        undo_in(&bin, Spelling::New).unwrap();
        assert_eq!(std::fs::read_link(bin.join(PANDOC_FILE)).unwrap(), target);
        assert_eq!(std::fs::read(&keg).unwrap(), keg_bytes);
        assert_eq!(
            undo_note(&path),
            format!(
                "Drop-in mode is off. The command pandoc now runs {}.",
                bin.join(PANDOC_FILE).display()
            )
        );
    }

    #[test]
    fn the_old_spelling_refuses_another_program_unless_forced() {
        let dir = Dir::new("old-spelling");
        let pandoc = dir.0.join(PANDOC_FILE);
        let saved = dir.0.join(SAVED_FILE);
        write_program(&pandoc, b"old pandoc");
        let old = |force| {
            link(
                &this(),
                &dir.0,
                OsStr::new(""),
                "weavon setup pandoc --undo",
                Spelling::Old { force },
            )
        };

        let refused = old(false).unwrap_err().to_string();
        assert!(refused.contains("left it in place"), "{refused}");
        assert!(refused.contains("weavon setup pandoc --dir"), "{refused}");
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"old pandoc");
        assert!(!exists(&saved));

        old(true).unwrap();
        assert_eq!(classify(&pandoc), Existing::ThisProgram);
        assert_eq!(std::fs::read(&saved).unwrap(), b"old pandoc");
        undo_in(&dir.0, Spelling::Old { force: false }).unwrap();
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"old pandoc");
        assert!(!exists(&saved));

        let unlink = undo_in(&dir.0, Spelling::Old { force: false }).unwrap_err();
        assert!(matches!(unlink, Error::App(_)), "{unlink}");
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"old pandoc");
    }

    #[test]
    fn a_folder_at_the_link_name_changes_nothing() {
        let dir = Dir::new("folder-at-link");
        let pandoc = dir.0.join(PANDOC_FILE);
        std::fs::create_dir(&pandoc).unwrap();
        std::fs::write(pandoc.join("keep.txt"), "data").unwrap();
        for spelling in [Spelling::New, Spelling::Old { force: true }] {
            let err = link(
                &this(),
                &dir.0,
                OsStr::new(""),
                "weavon setup pandoc --undo",
                spelling,
            )
            .unwrap_err();
            assert!(matches!(err, Error::App(_)), "{err}");
            assert_eq!(std::fs::read(pandoc.join("keep.txt")).unwrap(), b"data");
            assert!(!exists(&dir.0.join(SAVED_FILE)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_link_puts_the_saved_program_back() {
        let dir = Dir::new("rollback");
        let pandoc = dir.0.join(PANDOC_FILE);
        write_program(&pandoc, b"old pandoc");
        let too_long = Path::new("/").join("w".repeat(5000)).join("weavon");
        let failed = link(
            &too_long,
            &dir.0,
            OsStr::new(""),
            "weavon setup pandoc --undo",
            Spelling::New,
        );
        assert!(failed.is_err());
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"old pandoc");
        assert!(!exists(&dir.0.join(SAVED_FILE)));
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_changes_nothing() {
        use std::os::unix::fs::PermissionsExt as _;
        let other = Dir::new("read-only-other");
        let linked = Dir::new("read-only-linked");
        write_program(&other.0.join(PANDOC_FILE), b"old pandoc");
        link_here(&linked.0).unwrap();
        let mode = |dir: &Path, mode| {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(&other.0, 0o555);
        mode(&linked.0, 0o555);
        if !is_writable(&other.0) {
            assert!(link_here(&other.0).is_err());
            assert!(undo_in(&linked.0, Spelling::New).is_err());
        }
        mode(&other.0, 0o755);
        mode(&linked.0, 0o755);
        assert_eq!(
            std::fs::read(other.0.join(PANDOC_FILE)).unwrap(),
            b"old pandoc"
        );
        assert!(!exists(&other.0.join(SAVED_FILE)));
        assert_eq!(classify(&linked.0.join(PANDOC_FILE)), Existing::ThisProgram);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_moved_aside_goes_and_another_file_stays() {
        let dir = Dir::new("aside");
        let aside = dir.0.join(format!("{}1", aside_prefix()));
        let unrelated = dir.0.join(format!("{}2", aside_prefix()));
        std::os::unix::fs::symlink(this(), &aside).unwrap();
        write_program(&unrelated, b"not weavon");
        undo_in(&dir.0, Spelling::New).unwrap();
        assert!(!exists(&aside));
        assert_eq!(std::fs::read(&unrelated).unwrap(), b"not weavon");
    }

    /// A hard link to the running program is the link that `--undo`
    /// removes on Windows. The link must sit on the drive of the program,
    /// so it goes in a new folder next to the test program.
    #[cfg(windows)]
    #[test]
    fn a_hard_link_to_the_running_program_goes() {
        let folder = folder_of(&this()).join(format!("weavon-setup-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let pandoc = folder.join(PANDOC_FILE);
        std::fs::hard_link(this(), &pandoc).unwrap();
        assert_eq!(classify(&pandoc), Existing::ThisProgram);
        undo_in(&folder, Spelling::New).unwrap();
        assert!(!exists(&pandoc));
        let saved = folder.join(SAVED_FILE);
        write_program(&saved, b"old pandoc");
        std::fs::hard_link(this(), &pandoc).unwrap();
        undo_in(&folder, Spelling::New).unwrap();
        assert_eq!(std::fs::read(&pandoc).unwrap(), b"old pandoc");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
