//! The rule for a trusted program. Weavon records a program that the trust
//! record holds with a hash, and starts it, only when no person other than
//! the user and the administrators of the system can change the program or
//! an entry of its path. A program that a bare name finds on the `PATH` has
//! no hash, and the rule does not apply to it.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use weavon::ast::slicing::EditExt as _;
use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;

use weavon::{
    Accounts, EntryAccess, Host, PathKind, Principal, UnixAccounts, UnixEntry, WindowsAccount,
    WindowsAccounts, WindowsEntry,
};

use super::{PathStyle, Root};

/// The first entry of the path of a program that fails the rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Refusal {
    /// The entry: the program, a folder of its path, or a symbolic link.
    pub entry: String,
    /// Why another person can change the entry.
    pub cause: Cause,
}

/// Why another person can change an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cause {
    /// Another account owns the entry.
    Owner(String),
    /// Each user can write the entry.
    OtherUsers,
    /// The members of a group can write the entry.
    Group(String),
    /// An entry of the access control list lets another account write.
    Acl(String),
    /// The volume ignores the owners of its files, and another account can
    /// log in.
    IgnoredOwners,
    /// The system did not give the facts of the entry.
    Unknown(String),
    /// The path has more than [`MAX_LINKS`] symbolic links.
    Links,
}

/// The number of symbolic links that the check follows, as Linux does.
const MAX_LINKS: usize = 40;

/// The owner that Linux shows for an entry whose owner has no identity in
/// the user namespace of the process, for example `/` in the Nix build
/// sandbox.
const OVERFLOW_UID: u32 = 65534;

impl Refusal {
    pub(super) fn fact(&self) -> String {
        let entry = &self.entry;
        match &self.cause {
            Cause::Owner(owner) => weavon::ast::join_text!(entry, " is owned by ", owner),
            Cause::OtherUsers => weavon::ast::join_text!(entry, " is writable by all users"),
            Cause::Group(group) => weavon::ast::join_text!(entry, " is writable by group ", group),
            Cause::Acl(account) => {
                weavon::ast::join_text!(
                    entry,
                    " is writable by ",
                    account,
                    " through its access control list"
                )
            }
            Cause::IgnoredOwners => weavon::ast::join_text!(
                entry,
                " is on a volume that ignores the owners of files, and this computer has another login account or a directory binding"
            ),
            Cause::Unknown(error) => {
                weavon::ast::join_text!("Weavon cannot check who can change ", entry, ": ", error)
            }
            Cause::Links => weavon::ast::join_text!(
                entry,
                " has more than ",
                MAX_LINKS,
                " symbolic links in its path"
            ),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fix = match &self.cause {
            Cause::Owner(_) => {
                " Move the program to a folder that only you or an administrator can change."
            }
            Cause::OtherUsers => {
                " Remove that permission, for example with 'chmod o-w', or move the program."
            }
            Cause::Group(_) => {
                " Remove the write permission of the group, for example with 'chmod g-w', or move the program."
            }
            Cause::Acl(_) => " Remove that entry of the list, or move the program.",
            Cause::IgnoredOwners => " Move the program to a volume with owners.",
            Cause::Unknown(_) => return f.write_str(&self.fact()),
            Cause::Links => "",
        };
        write!(f, "{}.{fix}", self.fact())
    }
}

/// One row of the Unix rule: the check of one entry. A row gives the cause
/// when another person can change the entry.
type UnixRow = fn(&UnixEntry, &UnixAccounts) -> Option<Cause>;

/// The Unix rule. The rows run in this order on each entry that the system
/// visits to open the program, and the first cause stops the check.
const UNIX_RULE: [UnixRow; 4] = [owner, other_users, group, acl];

/// A volume that ignores owners shows each entry as an entry of the user
/// who looks at it, so the owner and the mode tell nothing. Such a volume
/// is safe only when no other account can log in.
const IGNORED_OWNERS_RULE: [UnixRow; 1] = [sole_account];

fn sole_account(_entry: &UnixEntry, accounts: &UnixAccounts) -> Option<Cause> {
    (!accounts.sole_account).then_some(Cause::IgnoredOwners)
}

/// The owner can change the entry and its mode.
fn owner(entry: &UnixEntry, accounts: &UnixAccounts) -> Option<Cause> {
    (entry.uid != accounts.uid && !accounts.admins.contains(&entry.uid))
        .then(|| Cause::Owner(entry.owner_name.to_string()))
}

/// A folder with the sticky bit lets a user remove or rename only the
/// entries of that user, for example `/tmp`. The mode of a symbolic link
/// has no effect.
fn mode_applies(entry: &UnixEntry) -> bool {
    match entry.kind {
        PathKind::SymbolicLink => false,
        PathKind::Directory => entry.mode & 0o1000 == 0,
        PathKind::File | PathKind::Missing => true,
    }
}

fn other_users(entry: &UnixEntry, _accounts: &UnixAccounts) -> Option<Cause> {
    (mode_applies(entry) && entry.mode & 0o002 != 0).then_some(Cause::OtherUsers)
}

/// The private group of the user and an admin group have no member that
/// is another person.
fn group(entry: &UnixEntry, accounts: &UnixAccounts) -> Option<Cause> {
    let trusted = accounts
        .private_group
        .iter()
        .chain(&accounts.admin_groups)
        .any(|group| group.gid == entry.gid);
    (mode_applies(entry) && entry.mode & 0o020 != 0 && !trusted)
        .then(|| Cause::Group(entry.group_name.to_string()))
}

fn acl(entry: &UnixEntry, accounts: &UnixAccounts) -> Option<Cause> {
    let trusted = |principal: &Principal| match principal {
        Principal::User(name) => {
            let name = name.as_str();
            name == accounts.name.as_str()
                || name == accounts.uid.to_string()
                || name == "root"
                || name == "0"
        }
        Principal::Group(name) => accounts
            .private_group
            .iter()
            .chain(&accounts.admin_groups)
            .any(|group| {
                group.name.as_str() == name.as_str() || name.as_str() == group.gid.to_string()
            }),
        _ => false,
    };
    entry
        .acl_writers
        .iter()
        .find(|principal| !trusted(principal))
        .map(|principal| {
            Cause::Acl(match principal {
                Principal::User(name) => weavon::ast::join_text!("user ", name),
                Principal::Group(name) => weavon::ast::join_text!("group ", name),
                _ => "an account".to_owned(),
            })
        })
}

/// The accounts that can change each file of the system: SYSTEM, the
/// Administrators group and TrustedInstaller. `CREATOR OWNER` and `OWNER
/// RIGHTS` stand for the owner, which the owner row checks.
const SYSTEM_ACCOUNTS: [&str; 5] = [
    "S-1-5-18",
    "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
    "S-1-3-0",
    "S-1-3-4",
];

/// The rights that let an account change a file: write data, append data,
/// delete, change the permissions, take ownership, and the generic all and
/// write rights.
const FILE_CHANGE: u32 = 0x2 | 0x4 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000 | 0x4000_0000;

/// The rights that let an account replace a folder or an entry in it:
/// delete a child, delete, change the permissions, take ownership, and the
/// generic all right. A right to add a file or a folder adds only a new
/// name.
const FOLDER_CHANGE: u32 = 0x40 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000;

/// The rights to add a file to a folder: add a file and the generic write
/// right. Windows loads a library from the folder of a program before the
/// folders of the system, so a new file in that folder changes the program.
const FOLDER_ADD_FILE: u32 = 0x2 | 0x4000_0000;

/// The rights that let another account change an entry of the path of a
/// program. A link has the rights of a file and of a folder, because a
/// file link and a folder link have the same kind.
fn change_rights(kind: PathKind, holds_program: bool) -> u32 {
    let rights = match kind {
        PathKind::File | PathKind::Missing => FILE_CHANGE,
        PathKind::Directory => FOLDER_CHANGE,
        PathKind::SymbolicLink => FILE_CHANGE | FOLDER_CHANGE,
    };
    if holds_program {
        rights | FOLDER_ADD_FILE
    } else {
        rights
    }
}

fn trusted_account(sid: &str, accounts: &WindowsAccounts) -> bool {
    sid == accounts.user.as_str() || SYSTEM_ACCOUNTS.contains(&sid)
}

fn shown(account: &WindowsAccount) -> String {
    if account.name.is_empty() {
        account.sid.to_string()
    } else {
        account.name.to_string()
    }
}

fn windows_owner(entry: &WindowsEntry, accounts: &WindowsAccounts) -> Option<Cause> {
    (!trusted_account(entry.owner.sid.as_str(), accounts))
        .then(|| Cause::Owner(shown(&entry.owner)))
}

fn windows_grants(entry: &WindowsEntry, accounts: &WindowsAccounts, change: u32) -> Option<Cause> {
    entry
        .grants
        .iter()
        .find(|grant| {
            grant.rights & change != 0 && !trusted_account(grant.account.sid.as_str(), accounts)
        })
        .map(|grant| Cause::Acl(shown(&grant.account)))
}

/// Checks the program `file` against the rule of the system, and returns
/// the first entry of its path that fails.
///
/// # Errors
///
/// The refusal names the entry and the cause.
pub(super) fn check(file: &str, host: &mut dyn Host) -> Result<(), Refusal> {
    let cwd = host
        .working_directory()
        .map_err(|error| unknown(file, &error))?;
    if let Ok(uid) = host.user_id() {
        let path = PathStyle::POSIX.joined(file, cwd.as_str());
        if check_unix(&path, &user_and_root(uid), host).is_ok() {
            return Ok(());
        }
    }
    let accounts = host.accounts().map_err(|error| unknown(file, &error))?;
    match accounts {
        Accounts::Unix(accounts) => check_unix(
            &PathStyle::POSIX.joined(file, cwd.as_str()),
            &accounts,
            host,
        ),
        Accounts::Windows(accounts) => check_windows(file, cwd.as_str(), &accounts, host),
        _ => Err(unknown(file, &io::ErrorKind::Unsupported.into())),
    }
}

/// The user and root, with no other account. Each account fact can only
/// let the rule pass more entries, so a path that passes with these accounts
/// passes with the accounts of the system, and the check needs no account
/// lookup for it. The lookup costs a start of `dscl` on macOS.
fn user_and_root(uid: u32) -> UnixAccounts {
    UnixAccounts {
        uid,
        name: uid.to_string().into_text(),
        admin_groups: Vec::new(),
        admins: vec![0],
        private_group: None,
        sole_account: false,
    }
}

fn unknown(entry: &str, error: &io::Error) -> Refusal {
    Refusal {
        entry: entry.to_owned(),
        cause: Cause::Unknown(error.to_string()),
    }
}

fn no_facts() -> io::Error {
    io::Error::other("the system gave no facts of the entry")
}

/// Checks each entry that the system visits to open `path`: each folder
/// from `/`, each symbolic link and each entry of its target, and the file.
/// A `..` part goes to the parent of the folder that the system is in,
/// after each link before it.
fn check_unix(path: &str, accounts: &UnixAccounts, host: &mut dyn Host) -> Result<(), Refusal> {
    let parts = |path: &str| -> VecDeque<String> {
        path.split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .map(str::to_owned)
            .collect()
    };
    // The owner of `/` can replace each entry of each path, so the rule
    // cannot protect a program from that owner. The mode and the access
    // control list of `/` still apply.
    let mut root = accounts.clone();
    root.admins.push(OVERFLOW_UID);
    unix_entry("/", &root, host)?;
    let mut todo = parts(path);
    let mut current = String::from("/");
    let mut links = 0;
    while let Some(part) = todo.pop_front() {
        if part == ".." {
            let end = current.rfind('/').unwrap_or(0);
            current.truncate_at(end.max(1));
            continue;
        }
        let next = if current == "/" {
            weavon::ast::join_text!("/", part)
        } else {
            weavon::ast::join_text!(current, "/", part)
        };
        if unix_entry(&next, accounts, host)? != PathKind::SymbolicLink {
            current = next;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return Err(Refusal {
                entry: path.to_owned(),
                cause: Cause::Links,
            });
        }
        let target = host
            .read_link(&next)
            .map_err(|error| unknown(&next, &error))?;
        if target.as_str().starts_with('/') {
            current = String::from("/");
        }
        for part in parts(target.as_str()).into_iter().rev() {
            todo.push_front(part);
        }
    }
    Ok(())
}

fn unix_entry(
    path: &str,
    accounts: &UnixAccounts,
    host: &mut dyn Host,
) -> Result<PathKind, Refusal> {
    let facts = host
        .entry_access(&[path])
        .map_err(|error| unknown(path, &error))?;
    let Some(EntryAccess::Unix(entry)) = facts.into_iter().next() else {
        return Err(unknown(path, &no_facts()));
    };
    let rule: &[UnixRow] = if entry.ignores_owners {
        &IGNORED_OWNERS_RULE
    } else {
        &UNIX_RULE
    };
    match rule.iter().find_map(|row| row(&entry, accounts)) {
        Some(cause) => Err(Refusal {
            entry: path.to_owned(),
            cause,
        }),
        None => Ok(entry.kind),
    }
}

fn check_windows(
    file: &str,
    cwd: &str,
    accounts: &WindowsAccounts,
    host: &mut dyn Host,
) -> Result<(), Refusal> {
    let style = PathStyle::WINDOWS;
    let mut path = style.absolute(file, cwd);
    let mut links = 0;
    'path: loop {
        let entries = windows_entries(&path);
        let paths: Vec<&str> = entries.iter().map(String::as_str).collect();
        let facts = host
            .entry_access(&paths)
            .map_err(|error| unknown(&path, &error))?;
        if entries.is_empty() || facts.len() != entries.len() {
            return Err(unknown(&path, &no_facts()));
        }
        for (index, (entry_path, fact)) in entries.iter().zip(facts).enumerate() {
            let EntryAccess::Windows(entry) = fact else {
                return Err(unknown(entry_path, &no_facts()));
            };
            let holds_program = index + 2 == entries.len();
            let change = change_rights(entry.kind, holds_program);
            if let Some(cause) =
                windows_owner(&entry, accounts).or_else(|| windows_grants(&entry, accounts, change))
            {
                return Err(Refusal {
                    entry: entry_path.clone(),
                    cause,
                });
            }
            if entry.kind != PathKind::SymbolicLink {
                continue;
            }
            links += 1;
            if links > MAX_LINKS {
                return Err(Refusal {
                    entry: style.plain(file),
                    cause: Cause::Links,
                });
            }
            let target = host
                .read_link(entry_path)
                .map_err(|error| unknown(entry_path, &error))?;
            let folder = entries.at(index.saturating_sub(1)).as_str();
            let rest = entries
                .last()
                .and_then(|last| last.strip_prefix(entry_path.as_str()))
                .unwrap_or_default();
            path = style.absolute(&format!("{}{rest}", style.plain(target.as_str())), folder);
            continue 'path;
        }
        return Ok(());
    }
}

/// Returns the root of an absolute Windows path and each entry after it:
/// `C:\a\b` gives `C:\`, `C:\a` and `C:\a\b`.
fn windows_entries(path: &str) -> Vec<String> {
    let (root, parts) = PathStyle::WINDOWS.split(path);
    let Root::Absolute(root) = root else {
        return Vec::new();
    };
    let mut current = weavon::ast::join_text!(root, "\\");
    let mut entries = vec![current.clone()];
    for part in parts {
        if !current.ends_with('\\') {
            current.push('\\');
        }
        current.push_str(&part);
        entries.push(current.clone());
    }
    entries
}

#[cfg(test)]
mod tests;
