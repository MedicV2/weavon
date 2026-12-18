//! The trust records on the disk: their text form, their folder, and the
//! permissions that keep other users from changing them.

use weavon::Host;
use weavon::ast::SortCold as _;
use weavon::config::ProjectFile;
use weavon::shared::sha256_hex;

use super::{MAX_SCRIPT_BYTES, Sha256, rule};

const HEADER: &str = "weavon-trust 1";

const MAX_RECORD_BYTES: usize = 1 << 20;

const EXTENSION: &str = ".trust";

/// One file of a record: its canonical path and the digest of its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The canonical path.
    pub path: String,
    /// The digest of the bytes.
    pub sha256: Sha256,
}

/// The trust record of one project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The project file.
    pub config: Entry,
    /// Each local script that the file or a profile of the file names.
    pub scripts: Vec<Entry>,
    /// Each Lua file that the code loaders of a script can reach in a
    /// guarded folder.
    pub lua: Vec<Entry>,
}

/// A record compared with the files on the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordState {
    /// Each file has the recorded bytes.
    Same,
    /// The project file, a script or a Lua file differs from the record, or
    /// a script or a Lua file cannot be read.
    Changed,
    /// The project file cannot be read.
    Missing,
}

impl Record {
    /// Compares each file of the record with the file on the disk.
    pub fn state(&self, host: &mut dyn Host) -> RecordState {
        let Ok(file) = ProjectFile::read(&self.config.path, host) else {
            return RecordState::Missing;
        };
        let same = |entry: &Entry, host: &mut dyn Host| {
            host.read_regular_file(&entry.path, Some(MAX_SCRIPT_BYTES))
                .is_ok_and(|bytes| Sha256::of(&bytes) == entry.sha256)
        };
        let unchanged = Sha256::of(&file.bytes) == self.config.sha256
            && self
                .scripts
                .iter()
                .chain(&self.lua)
                .all(|entry| same(entry, host));
        if unchanged {
            RecordState::Same
        } else {
            RecordState::Changed
        }
    }

    pub(super) fn to_text(&self) -> String {
        let mut text = weavon::ast::join_text!(HEADER, "\n");
        let lines = std::iter::once(("config", &self.config))
            .chain(self.scripts.iter().map(|entry| ("script", entry)))
            .chain(self.lua.iter().map(|entry| ("lua", entry)));
        for (word, entry) in lines {
            text.push_str(&format!("{word} {} {}\n", entry.sha256.0, entry.path));
        }
        text
    }

    pub(super) fn parse(bytes: &[u8]) -> Option<Record> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.strip_suffix('\n')?.split('\n');
        if lines.next()? != HEADER {
            return None;
        }
        let ("config", config) = parse_line(lines.next()?)? else {
            return None;
        };
        let mut scripts = Vec::new();
        let mut lua = Vec::new();
        for line in lines {
            match parse_line(line)? {
                ("script", entry) if lua.is_empty() => scripts.push(entry),
                ("lua", entry) => lua.push(entry),
                _ => return None,
            }
        }
        Some(Record {
            config,
            scripts,
            lua,
        })
    }
}

fn parse_line(line: &str) -> Option<(&str, Entry)> {
    let (word, rest) = line.split_once(' ')?;
    let (digest, path) = rest.split_once(' ')?;
    (!path.is_empty()).then_some(())?;
    Some((
        word,
        Entry {
            path: path.to_owned(),
            sha256: Sha256::parse(digest)?,
        },
    ))
}

/// The trust folder of the user: `$XDG_STATE_HOME/weavon/trust`, else
/// `$HOME/.local/state/weavon/trust`, and `%LOCALAPPDATA%\weavon\trust` on
/// Windows.
#[derive(Debug, Clone)]
pub struct Store {
    dir: String,
}

/// The result of a look for the record of one project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// The trust folder has no record of the file.
    Missing,
    /// The record file is damaged, or other users can change it. The text
    /// tells why Weavon ignores it.
    Ignored(String),
    /// A record that parses, that names the file, and that other users
    /// cannot change.
    Found(Record),
}

impl Store {
    /// Finds the trust folder.
    ///
    /// # Errors
    ///
    /// An error names the variable to set when the environment has no
    /// home folder.
    pub fn open(host: &mut dyn Host) -> Result<Store, String> {
        let mut variable = |name: &str| {
            host.environment_variable(name)
                .map(|value| value.as_str().to_owned())
                .filter(|value| !value.is_empty())
        };
        let dir = if cfg!(windows) {
            variable("LOCALAPPDATA").map(|dir| weavon::ast::join_text!(dir, "\\weavon\\trust"))
        } else {
            variable("XDG_STATE_HOME")
                .filter(|dir| dir.starts_with('/'))
                .map(|dir| weavon::ast::join_text!(dir.trim_end_matches('/'), "/weavon/trust"))
                .or_else(|| {
                    variable("HOME").map(|home| {
                        weavon::ast::join_text!(
                            home.trim_end_matches('/'),
                            "/.local/state/weavon/trust"
                        )
                    })
                })
        };
        dir.map(|dir| Store { dir }).ok_or_else(|| {
            let name = if cfg!(windows) {
                "LOCALAPPDATA"
            } else {
                "HOME"
            };
            weavon::ast::join_text!(
                "Weavon cannot find the folder for trust records. Set ",
                name,
                "."
            )
        })
    }

    fn file(&self, config: &str) -> String {
        let separator = if cfg!(windows) { '\\' } else { '/' };
        format!("{}{separator}{}", self.dir, record_name(config))
    }

    /// Returns the record of the project file with the canonical path
    /// `config`.
    pub fn get(&self, config: &str) -> Lookup {
        let file = self.file(config);
        match self.read(&record_name(config)) {
            Ok(record) if record.config.path == config => Lookup::Found(record),
            Ok(_) => Lookup::Ignored(damaged(&file)),
            Err(Unread::Missing) => Lookup::Missing,
            Err(Unread::Ignored(message)) => Lookup::Ignored(message),
        }
    }

    fn read(&self, name: &str) -> Result<Record, Unread> {
        use std::io::Read;
        let separator = if cfg!(windows) { '\\' } else { '/' };
        let file = format!("{}{separator}{name}", self.dir);
        let opened = weavon::open_regular_nofollow(std::path::Path::new(&file))
            .map_err(|_| Unread::Missing)?;
        rule::check(&file, &mut weavon::NativeHost).map_err(|refusal| {
            Unread::Ignored(format!(
                "the trust record {file} is not safe, because {}, so Weavon ignores the record. Run 'weavon trust' to write it again.",
                refusal.fact()
            ))
        })?;
        let mut bytes = Vec::new();
        let limit = u64::try_from(MAX_RECORD_BYTES).unwrap_or(u64::MAX);
        opened
            .take(limit)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                Unread::Ignored(weavon::ast::join_text!("cannot read ", file, ": ", error))
            })?;
        Record::parse(&bytes).ok_or_else(|| Unread::Ignored(damaged(&file)))
    }

    /// Writes a record and returns the path of its file. A reader never sees
    /// a part of a record.
    ///
    /// # Errors
    ///
    /// A folder or a file that cannot be written gives an error message.
    pub fn put(&self, record: &Record, host: &mut dyn Host) -> Result<String, String> {
        let file = self.file(&record.config.path);
        let failed =
            |error: std::io::Error| weavon::ast::join_text!("cannot write ", file, ": ", error);
        owner_only::create_folder(&self.dir, host).map_err(failed)?;
        rule::check(&self.dir, host)
            .map_err(|refusal| format!("cannot write {file}, because {}", refusal.fact()))?;
        let suffix: String = host
            .random_bytes(8)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let temporary = weavon::ast::join_text!(file, ".", suffix, ".tmp");
        owner_only::write_file(&temporary, record.to_text().as_bytes(), host).map_err(failed)?;
        if let Err(refusal) = rule::check(&temporary, host) {
            let canonical = host
                .canonical_path(&temporary)
                .ok()
                .map(|path| path.as_str().to_owned());
            let _ = host.remove_file(&temporary);
            return Err(unsafe_record(
                &file,
                &temporary,
                canonical.as_deref(),
                &self.dir,
                &refusal,
            ));
        }
        if let Err(error) = host.rename(&temporary, &file) {
            let _ = host.remove_file(&temporary);
            return Err(failed(error));
        }
        Ok(file)
    }

    /// Removes the record of the project file with the canonical path
    /// `config`. Returns `false` when no record exists.
    ///
    /// # Errors
    ///
    /// A record file that cannot be removed gives an error message.
    pub fn remove(&self, config: &str, host: &mut dyn Host) -> Result<bool, String> {
        let file = self.file(config);
        if host
            .read_regular_file(&file, Some(MAX_RECORD_BYTES))
            .is_err()
        {
            return Ok(false);
        }
        host.remove_file(&file)
            .map(|()| true)
            .map_err(|error| weavon::ast::join_text!("cannot remove ", file, ": ", error))
    }

    /// Returns each record, by the path of the project file. A record file
    /// that Weavon ignores gives the reason and no record.
    pub fn all(&self, host: &mut dyn Host) -> Vec<Result<Record, String>> {
        let separator = if cfg!(windows) { '\\' } else { '/' };
        let mut names = host.list_directory(&self.dir).unwrap_or_default();
        names.sort_cold_by(|a, b| a.as_str().cmp(b.as_str()));
        let mut records: Vec<Result<Record, String>> = names
            .iter()
            .filter(|name| name.as_str().ends_with(EXTENSION))
            .map(|name| {
                let file = format!("{}{separator}{}", self.dir, name.as_str());
                self.read(name.as_str()).map_err(|unread| match unread {
                    Unread::Missing => damaged(&file),
                    Unread::Ignored(message) => message,
                })
            })
            .collect();
        records.sort_cold_by(|a, b| match (a, b) {
            (Ok(a), Ok(b)) => a.config.path.cmp(&b.config.path),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(a), Err(b)) => a.cmp(b),
        });
        records
    }
}

fn record_name(config: &str) -> String {
    format!("{}{EXTENSION}", sha256_hex(config.as_bytes()))
}

fn same_entry(a: &str, b: &str) -> bool {
    let style = super::PathStyle::HOST;
    style.is_inside(a, b) && style.is_inside(b, a)
}

fn unsafe_record(
    file: &str,
    written: &str,
    canonical: Option<&str>,
    dir: &str,
    refusal: &rule::Refusal,
) -> String {
    let is_written = same_entry(&refusal.entry, written)
        || canonical.is_some_and(|path| same_entry(&refusal.entry, path));
    match &refusal.cause {
        rule::Cause::Acl(account) if is_written => {
            let example = if cfg!(target_os = "macos") {
                weavon::ast::join_text!(", for example with 'chmod -N ", dir, "',")
            } else if cfg!(target_os = "linux") {
                weavon::ast::join_text!(", for example with 'setfacl -k ", dir, "',")
            } else {
                String::new()
            };
            format!(
                "cannot write {file}, because the trust folder {dir} gives each new file an entry of its access control list that lets {account} write the file. Remove that entry from the folder{example} and run 'weavon trust' again."
            )
        }
        _ => format!("cannot write {file}, because {}", refusal.fact()),
    }
}

fn damaged(file: &str) -> String {
    weavon::ast::join_text!(
        "the trust record ",
        file,
        " is damaged, so Weavon ignores it. Run 'weavon trust' to write it again."
    )
}

enum Unread {
    Missing,
    Ignored(String),
}

mod owner_only {
    use weavon::Host;

    #[cfg(unix)]
    pub(super) fn create_folder(dir: &str, _host: &mut dyn Host) -> std::io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }

    #[cfg(not(unix))]
    pub(super) fn create_folder(dir: &str, host: &mut dyn Host) -> std::io::Result<()> {
        host.create_directory(dir, true)
    }

    #[cfg(unix)]
    pub(super) fn write_file(
        path: &str,
        bytes: &[u8],
        _host: &mut dyn Host,
    ) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?
            .write_all(bytes)
    }

    #[cfg(not(unix))]
    pub(super) fn write_file(path: &str, bytes: &[u8], host: &mut dyn Host) -> std::io::Result<()> {
        host.write_file(path, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_record_matches_the_canonical_written_file_and_not_its_folder() {
        let dir = if cfg!(windows) {
            r"C:\state\weavon\trust"
        } else {
            "/var/folders/state/weavon/trust"
        };
        let file = if cfg!(windows) {
            r"C:\state\weavon\trust\rec.trust"
        } else {
            "/var/folders/state/weavon/trust/rec.trust"
        };
        let written = format!("{file}.1234.tmp");
        let canonical = if cfg!(windows) {
            r"\\?\C:\real\weavon\trust\rec.trust.1234.tmp"
        } else {
            "/private/var/folders/state/weavon/trust/rec.trust.1234.tmp"
        };
        let acl_on_file = rule::Refusal {
            entry: if cfg!(windows) {
                r"C:\real\weavon\trust\rec.trust.1234.tmp".to_owned()
            } else {
                canonical.to_owned()
            },
            cause: rule::Cause::Acl("group everyone".to_owned()),
        };
        let message = unsafe_record(file, &written, Some(canonical), dir, &acl_on_file);
        assert!(
            message.contains("gives each new file an entry of its access control list"),
            "{message}"
        );
        let acl_on_folder = rule::Refusal {
            entry: dir.to_owned(),
            cause: rule::Cause::Acl("group everyone".to_owned()),
        };
        let folder_message = unsafe_record(file, &written, Some(canonical), dir, &acl_on_folder);
        assert!(
            !folder_message.contains("gives each new file"),
            "{folder_message}"
        );
    }
}
