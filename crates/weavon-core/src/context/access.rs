//! The owner of an entry of a path, the other principals that can change
//! the entry, and the accounts of the system. The rule for a trusted
//! program of `weavon trust` reads these facts.

use weavon_ast::Text;

use super::PathKind;

/// The facts of one entry of a path. A query does not follow a final
/// symbolic link.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntryAccess {
    /// An entry on a Unix system.
    Unix(UnixEntry),
    /// An entry on Windows.
    Windows(WindowsEntry),
}

/// One entry of a path on a Unix system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnixEntry {
    /// The kind of the entry.
    pub kind: PathKind,
    /// The user ID of the owner.
    pub uid: u32,
    /// The name of the owner, or the user ID when the system has no name.
    pub owner_name: Text,
    /// The group ID of the entry.
    pub gid: u32,
    /// The name of the group, or the group ID when the system has no name.
    pub group_name: Text,
    /// The permission bits with the sticky bit, for example `0o1777`.
    pub mode: u32,
    /// `true` on a volume that shows each entry as owned by the user who
    /// looks at it (the macOS mount option `noowners`).
    pub ignores_owners: bool,
    /// Each principal that an entry of the access control list lets change
    /// the entry. A Linux entry counts only with the write bit of the mask.
    pub acl_writers: Vec<Principal>,
}

/// The principal of an entry of an access control list: a name, a decimal
/// ID or a UUID, as the system gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Principal {
    /// A user.
    User(Text),
    /// A group.
    Group(Text),
}

/// One entry of a path on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsEntry {
    /// The kind of the entry.
    pub kind: PathKind,
    /// The owner, which Windows lets change the permissions of the entry.
    pub owner: WindowsAccount,
    /// Each allow entry of the access control list that applies to the
    /// entry itself.
    pub grants: Vec<WindowsGrant>,
}

/// A Windows account or group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsAccount {
    /// The security identifier (SID), for example `S-1-5-18`.
    pub sid: Text,
    /// The name, for example `NT AUTHORITY\SYSTEM`, or empty when the
    /// system has no name for the SID.
    pub name: Text,
}

/// An allow entry of a Windows access control list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsGrant {
    /// The account that the entry gives the rights to.
    pub account: WindowsAccount,
    /// The access mask of the rights, for example `0x10000` for delete.
    pub rights: u32,
}

/// The accounts of the system that the rule for a trusted program needs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Accounts {
    /// The accounts of a Unix system.
    Unix(UnixAccounts),
    /// The account of the user on Windows.
    Windows(WindowsAccounts),
}

/// The accounts of a Unix system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnixAccounts {
    /// The effective user ID.
    pub uid: u32,
    /// The name of the user.
    pub name: Text,
    /// Each group whose members can become root with `sudo` in the default
    /// configuration of the system: `admin` on macOS, and `sudo`, `wheel`
    /// and `admin` on Linux.
    pub admin_groups: Vec<UnixGroup>,
    /// root and each listed member of an admin group.
    pub admins: Vec<u32>,
    /// The group that only the user has, when the system can prove it: the
    /// primary group of the user, with the name of the user, no other listed
    /// member, and no other account with it as the primary group.
    pub private_group: Option<UnixGroup>,
    /// `true` on macOS when no other login account exists and the Mac has
    /// no directory binding.
    pub sole_account: bool,
}

/// A group of a Unix system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnixGroup {
    /// The group ID.
    pub gid: u32,
    /// The name, which an entry of an access control list can give in
    /// place of the ID.
    pub name: Text,
}

/// The account of the user on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsAccounts {
    /// The SID of the user.
    pub user: Text,
}

mod windows;

#[cfg(unix)]
pub(super) use unix::{accounts, entry_access};
#[cfg(windows)]
pub(super) use windows::{accounts, entry_access};

#[cfg(unix)]
#[expect(clippy::unnecessary_wraps, reason = "the user ID exists only on Unix")]
pub(super) fn user_id() -> std::io::Result<u32> {
    Ok(nix::unistd::geteuid().as_raw())
}

#[cfg(not(unix))]
pub(super) fn user_id() -> std::io::Result<u32> {
    Err(super::files::not_available("the user ID"))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn entry_access(paths: &[&str]) -> std::io::Result<Vec<EntryAccess>> {
    Err(super::files::not_available(
        paths.first().copied().unwrap_or("a path"),
    ))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn accounts() -> std::io::Result<Accounts> {
    Err(super::files::not_available("the accounts of the system"))
}

#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "`NativeHost` reads the facts of the file system and the accounts here"
)]
mod unix {
    use std::io;
    use std::os::unix::fs::MetadataExt;

    use super::{Accounts, EntryAccess, PathKind, Principal, UnixAccounts, UnixEntry, UnixGroup};

    pub(crate) fn entry_access(paths: &[&str]) -> io::Result<Vec<EntryAccess>> {
        paths.iter().map(|path| entry(path)).collect()
    }

    fn entry(path: &str) -> io::Result<EntryAccess> {
        let meta = std::fs::symlink_metadata(path)?;
        let file_type = meta.file_type();
        let kind = if file_type.is_symlink() {
            PathKind::SymbolicLink
        } else if file_type.is_dir() {
            PathKind::Directory
        } else {
            PathKind::File
        };
        let link = kind == PathKind::SymbolicLink;
        let owner_name = nix::unistd::User::from_uid(nix::unistd::Uid::from_raw(meta.uid()))
            .ok()
            .flatten()
            .map_or_else(|| meta.uid().to_string(), |user| user.name);
        let group_name = nix::unistd::Group::from_gid(nix::unistd::Gid::from_raw(meta.gid()))
            .ok()
            .flatten()
            .map_or_else(|| meta.gid().to_string(), |group| group.name);
        let volume = if link { parent(path) } else { path };
        if network_volume(volume)? {
            return Err(io::Error::other(
                "the entry is on a network volume, and only its server knows who can change it",
            ));
        }
        let acl_writers = if link {
            Vec::new()
        } else {
            acl_writers(path, &group_name)?
        };
        Ok(EntryAccess::Unix(UnixEntry {
            kind,
            uid: meta.uid(),
            owner_name: owner_name.into(),
            gid: meta.gid(),
            group_name: group_name.into(),
            mode: meta.mode() & 0o7777,
            ignores_owners: ignores_owners(volume)?,
            acl_writers,
        }))
    }

    fn parent(path: &str) -> &str {
        match path.rfind('/') {
            Some(0) => "/",
            Some(end) => &path[..end],
            None => ".",
        }
    }

    #[cfg(target_os = "macos")]
    fn ignores_owners(path: &str) -> io::Result<bool> {
        let volume = nix::sys::statfs::statfs(path)?;
        Ok(volume
            .flags()
            .contains(nix::mount::MntFlags::MNT_IGNORE_OWNERSHIP))
    }

    #[cfg(not(target_os = "macos"))]
    fn ignores_owners(_path: &str) -> io::Result<bool> {
        Ok(false)
    }

    /// `true` for an entry on an SMB or CIFS mount of Linux. The owner and
    /// the mode that Linux shows there do not show the access rules of the
    /// server.
    #[cfg(target_os = "linux")]
    fn network_volume(path: &str) -> io::Result<bool> {
        const SMB: [u32; 3] = [0x517B, 0xFF53_4D42, 0xFE53_4D42];
        let volume = nix::sys::statfs::statfs(path)?;
        Ok(SMB.contains(&(volume.filesystem_type().0 as u32)))
    }

    #[cfg(target_os = "macos")]
    fn network_volume(path: &str) -> io::Result<bool> {
        let volume = nix::sys::statfs::statfs(path)?;
        Ok(!volume.flags().contains(nix::mount::MntFlags::MNT_LOCAL))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn network_volume(_path: &str) -> io::Result<bool> {
        Ok(false)
    }

    #[cfg(target_os = "macos")]
    fn acl_writers(path: &str, _group_name: &str) -> io::Result<Vec<Principal>> {
        use exacl::{AclEntryKind, AclOption, Flag, Perm};
        let change = Perm::WRITE
            | Perm::APPEND
            | Perm::DELETE
            | Perm::DELETE_CHILD
            | Perm::WRITEATTR
            | Perm::WRITEEXTATTR
            | Perm::WRITESECURITY
            | Perm::CHOWN;
        let entries = match exacl::getfacl(path, AclOption::empty()) {
            Ok(entries) => entries,
            Err(error) if no_acl_support(&error) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        Ok(entries
            .into_iter()
            .filter(|entry| {
                entry.allow
                    && entry.perms.intersects(change)
                    && !entry.flags.contains(Flag::ONLY_INHERIT)
            })
            .map(|entry| match entry.kind {
                AclEntryKind::Group => Principal::Group(entry.name.into()),
                _ => Principal::User(entry.name.into()),
            })
            .collect())
    }

    #[cfg(target_os = "linux")]
    fn acl_writers(path: &str, group_name: &str) -> io::Result<Vec<Principal>> {
        use nix::unistd::{Gid, Group, Uid, User};
        let unreadable = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                weavon_ast::join_text!(path, " has an access control list that Weavon cannot read"),
            )
        };
        let mut writers = match xattr(path, "system.nfs4_acl")? {
            Some(bytes) => super::nfs4_acl_writers(&bytes, group_name).ok_or_else(unreadable)?,
            None => Vec::new(),
        };
        let Some(bytes) = xattr(path, "system.posix_acl_access")? else {
            return Ok(writers);
        };
        let posix = super::posix_acl_writers(&bytes).ok_or_else(unreadable)?;
        writers.extend(posix.into_iter().map(|writer| {
            match writer {
                super::AclId::User(id) => Principal::User(
                    User::from_uid(Uid::from_raw(id))
                        .ok()
                        .flatten()
                        .map_or_else(|| id.to_string(), |user| user.name)
                        .into(),
                ),
                super::AclId::Group(id) => Principal::Group(
                    Group::from_gid(Gid::from_raw(id))
                        .ok()
                        .flatten()
                        .map_or_else(|| id.to_string(), |group| group.name)
                        .into(),
                ),
            }
        }));
        Ok(writers)
    }

    #[cfg(target_os = "linux")]
    fn xattr(path: &str, name: &str) -> io::Result<Option<Vec<u8>>> {
        let none = |error: rustix::io::Errno| {
            let error = io::Error::from(error);
            if error.raw_os_error() == Some(rustix::io::Errno::NODATA.raw_os_error())
                || no_acl_support(&error)
            {
                Ok(None)
            } else {
                Err(error)
            }
        };
        let mut empty: [u8; 0] = [];
        let size = match rustix::fs::lgetxattr(path, name, &mut empty[..]) {
            Ok(size) => size,
            Err(error) => return none(error),
        };
        let mut bytes = vec![0; size];
        let size = match rustix::fs::lgetxattr(path, name, &mut bytes[..]) {
            Ok(size) => size,
            Err(error) => return none(error),
        };
        bytes.truncate(size);
        Ok(Some(bytes))
    }

    /// A Unix system with no ACL support in this build gives an error, so
    /// the rule refuses each program.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn acl_writers(path: &str, _group_name: &str) -> io::Result<Vec<Principal>> {
        Err(super::super::files::not_available(path))
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn no_acl_support(error: &io::Error) -> bool {
        use nix::errno::Errno;
        error.kind() == io::ErrorKind::Unsupported
            || error.raw_os_error() == Some(Errno::EOPNOTSUPP as i32)
            || error.raw_os_error() == Some(Errno::ENOTSUP as i32)
    }

    #[cfg(all(test, target_os = "macos"))]
    #[test]
    fn an_entry_that_only_children_inherit_gives_no_writer_of_the_folder() {
        let folder =
            std::env::temp_dir().join(weavon_ast::join_text!("weavon-acl-", std::process::id()));
        std::fs::create_dir_all(&folder).expect("the folder is made");
        let path = folder.to_str().expect("the path is text");
        let writers = |entry: &str| {
            let chmod = std::process::Command::new("/bin/chmod")
                .args(["-N", path])
                .status()
                .and_then(|_| {
                    std::process::Command::new("/bin/chmod")
                        .args(["+a", entry, path])
                        .status()
                })
                .expect("chmod runs");
            assert!(chmod.success(), "{entry}");
            acl_writers(path, "staff").expect("the list is read")
        };
        let inherited = writers("everyone allow add_file,only_inherit,directory_inherit");
        let own = writers("everyone allow add_file");
        std::fs::remove_dir_all(&folder).expect("the folder is removed");
        assert_eq!(inherited, Vec::new());
        assert_eq!(own, vec![Principal::Group("everyone".into())]);
    }

    #[cfg(all(test, target_os = "macos"))]
    #[test]
    fn an_entry_on_a_volume_that_is_not_local_gives_no_facts() {
        assert!(entry_access(&["/"]).is_ok());
        let error = entry_access(&["/home/"]).expect_err("the automounter volume is not local");
        assert!(error.to_string().contains("network"), "{error}");
    }

    pub(crate) fn accounts() -> io::Result<Accounts> {
        use nix::unistd::{Group as NixGroup, User};
        let uid = nix::unistd::geteuid();
        let user = User::from_uid(uid)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "the user has no account entry")
        })?;
        let mut admin_groups = Vec::new();
        let mut admins = vec![0];
        for name in ADMIN_GROUPS {
            let Some(group) = NixGroup::from_name(name)? else {
                continue;
            };
            for member in &group.mem {
                if let Some(account) = User::from_name(member)? {
                    admins.push(account.uid.as_raw());
                }
            }
            admin_groups.push(UnixGroup {
                gid: group.gid.as_raw(),
                name: group.name.as_str().into(),
            });
        }
        let primary = NixGroup::from_gid(user.gid)?;
        let local = local_accounts()?;
        let private_group = primary
            .filter(|group| {
                group.name == user.name
                    && group.mem.iter().all(|member| *member == user.name)
                    && local.as_ref().is_some_and(|local| {
                        local
                            .primary_groups
                            .iter()
                            .all(|(name, gid)| *gid != group.gid.as_raw() || *name == user.name)
                    })
            })
            .map(|group| UnixGroup {
                gid: group.gid.as_raw(),
                name: group.name.as_str().into(),
            });
        Ok(Accounts::Unix(UnixAccounts {
            uid: uid.as_raw(),
            name: user.name.as_str().into(),
            admin_groups,
            admins,
            private_group,
            sole_account: local.is_some_and(|local| local.sole_account(uid.as_raw())),
        }))
    }

    #[cfg(target_os = "macos")]
    const ADMIN_GROUPS: &[&str] = &["admin"];
    #[cfg(not(target_os = "macos"))]
    const ADMIN_GROUPS: &[&str] = &["sudo", "wheel", "admin"];

    /// Each account of the system, from a source that lists each one.
    struct LocalAccounts {
        /// The name and the primary group ID of each account.
        primary_groups: Vec<(String, u32)>,
        /// The name and the user ID of each account.
        users: Vec<(String, u32)>,
    }

    impl LocalAccounts {
        /// `true` when no other account can log in. macOS gives login
        /// accounts the IDs from 500, and the Guest account the ID 201.
        fn sole_account(&self, uid: u32) -> bool {
            self.users
                .iter()
                .all(|(name, id)| *id == uid || (*id < 500 && *id != 201 && name != "Guest"))
        }
    }

    /// The accounts of the local directory, or `None` when the Mac has a
    /// directory binding, so another source can give more accounts.
    #[cfg(target_os = "macos")]
    fn local_accounts() -> io::Result<Option<LocalAccounts>> {
        let search = dscl(&["/Search", "-read", "/", "CSPSearchPath"])?;
        let bound = search
            .split_whitespace()
            .skip(1)
            .any(|node| node != "/Local/Default" && node != "/BSD/local");
        if bound {
            return Ok(None);
        }
        let column = |text: &str| -> Vec<(String, u32)> {
            text.lines()
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    let name = fields.next()?;
                    let id = fields.next()?.parse().ok()?;
                    Some((name.to_owned(), id))
                })
                .collect()
        };
        Ok(Some(LocalAccounts {
            primary_groups: column(&dscl(&[".", "-list", "/Users", "PrimaryGroupID"])?),
            users: column(&dscl(&[".", "-list", "/Users", "UniqueID"])?),
        }))
    }

    #[cfg(target_os = "macos")]
    fn dscl(arguments: &[&str]) -> io::Result<String> {
        let output = std::process::Command::new("/usr/bin/dscl")
            .args(arguments)
            .stdin(std::process::Stdio::null())
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(weavon_ast::join_text!(
                "dscl ",
                arguments.join(" "),
                " failed"
            )));
        }
        String::from_utf8(output.stdout).map_err(io::Error::other)
    }

    /// The accounts of `/etc/passwd`, or `None` when the name service
    /// switch also reads accounts from a source that can have more.
    #[cfg(not(target_os = "macos"))]
    fn local_accounts() -> io::Result<Option<LocalAccounts>> {
        match std::fs::read_to_string("/etc/nsswitch.conf") {
            Ok(text) if !super::local_name_service(&text) => return Ok(None),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let passwd = std::fs::read_to_string("/etc/passwd")?;
        let mut accounts = LocalAccounts {
            primary_groups: Vec::new(),
            users: Vec::new(),
        };
        for line in passwd.lines() {
            let fields: Vec<&str> = line.split(':').collect();
            if let [name, _, uid, gid, ..] = fields.as_slice()
                && let (Ok(uid), Ok(gid)) = (uid.parse::<u32>(), gid.parse::<u32>())
            {
                accounts.users.push(((*name).to_owned(), uid));
                accounts.primary_groups.push(((*name).to_owned(), gid));
            }
        }
        Ok(Some(accounts))
    }
}

/// The ID of a named entry of a Linux access control list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "tested on each system")
)]
enum AclId {
    User(u32),
    Group(u32),
}

/// Reads the value of the Linux extended attribute
/// `system.posix_acl_access`: the version 2 as a 32-bit word, then one
/// 64-bit entry for each rule: a 16-bit tag, 16-bit permissions and a
/// 32-bit ID, little-endian. Returns each named user and group with the
/// write permission that the mask keeps, or `None` for a value of another
/// form.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "tested on each system")
)]
fn posix_acl_writers(bytes: &[u8]) -> Option<Vec<AclId>> {
    const USER: u16 = 0x02;
    const GROUP: u16 = 0x08;
    const MASK: u16 = 0x10;
    const WRITE: u16 = 0x02;
    let (version, rest) = bytes.split_first_chunk::<4>()?;
    let (entries, tail) = rest.as_chunks::<8>();
    if u32::from_le_bytes(*version) != 2 || !tail.is_empty() {
        return None;
    }
    let entries: Vec<(u16, u16, u32)> = entries
        .iter()
        .map(|entry| {
            (
                u16::from_le_bytes([entry[0], entry[1]]),
                u16::from_le_bytes([entry[2], entry[3]]),
                u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]),
            )
        })
        .collect();
    let mask = entries
        .iter()
        .find(|(tag, _, _)| *tag == MASK)
        .map_or(WRITE, |(_, perm, _)| *perm);
    Some(
        entries
            .into_iter()
            .filter(|(_, perm, _)| perm & mask & WRITE != 0)
            .filter_map(|(tag, _, id)| match tag {
                USER => Some(AclId::User(id)),
                GROUP => Some(AclId::Group(id)),
                _ => None,
            })
            .collect(),
    )
}

/// Returns `true` when the name service switch, from the text of
/// `/etc/nsswitch.conf`, reads the accounts and the groups only from local
/// sources. The source `compat` reads the `+` and `-` lines of
/// `/etc/passwd` and `/etc/group` from NIS or another directory, so it is
/// not local. A clause in brackets, such as `[NOTFOUND=return]`, is an action
/// and not a source. A clause with no closing bracket counts as a remote
/// source. The FreeBSD parser continues a line that ends with a backslash
/// on the next line, so a text with such a line counts as remote.
#[cfg_attr(
    not(all(unix, not(target_os = "macos"))),
    allow(dead_code, reason = "tested on each system")
)]
fn local_name_service(nsswitch: &str) -> bool {
    const LOCAL: &[&str] = &["files", "systemd", "mymachines", "altfiles", "usrfiles"];
    if nsswitch.lines().any(|line| line.trim_end().ends_with('\\')) {
        return false;
    }
    nsswitch.lines().all(|line| {
        let line = line.split('#').next().unwrap_or_default();
        let Some((database, sources)) = line.split_once(':') else {
            return true;
        };
        if !weavon_ast::is_name!(
            database.trim(),
            "passwd" | "group" | "initgroups" | "passwd_compat" | "group_compat"
        ) {
            return true;
        }
        let mut plain = String::new();
        let mut in_clause = false;
        for c in sources.chars() {
            match c {
                '[' => in_clause = true,
                ']' => in_clause = false,
                c if !in_clause => plain.push(c),
                _ => {}
            }
        }
        !in_clause
            && plain
                .split_whitespace()
                .all(|source| LOCAL.contains(&source))
    })
}

/// Reads the value of the Linux extended attribute `system.nfs4_acl`. The
/// value is big-endian XDR, a sequence of 32-bit words. It holds the number
/// of entries, then for each entry its type, its flags, its access mask and
/// its principal. The principal is a length word, then the text, padded to
/// a whole number of words. Returns the principal of each allow entry with
/// a right to change the entry.
/// `OWNER@` is the owner, which the owner row checks, and `GROUP@` is the
/// group `group_name` of the entry. Returns `None` for a value of another
/// form.
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "tested on each system")
)]
fn nfs4_acl_writers(bytes: &[u8], group_name: &str) -> Option<Vec<Principal>> {
    const ALLOW: u32 = 0;
    const INHERIT_ONLY: u32 = 0x8;
    const IDENTIFIER_GROUP: u32 = 0x40;
    const WRITE_DATA: u32 = 0x2;
    const APPEND_DATA: u32 = 0x4;
    const DELETE_CHILD: u32 = 0x40;
    const DELETE: u32 = 0x1_0000;
    const WRITE_ACL: u32 = 0x4_0000;
    const WRITE_OWNER: u32 = 0x8_0000;
    const CHANGE: u32 = WRITE_DATA | APPEND_DATA | DELETE_CHILD | DELETE | WRITE_ACL | WRITE_OWNER;
    fn word(rest: &mut &[u8]) -> Option<u32> {
        let (value, tail) = rest.split_first_chunk::<4>()?;
        *rest = tail;
        Some(u32::from_be_bytes(*value))
    }
    let mut rest = bytes;
    let count = word(&mut rest)?;
    let mut writers = Vec::new();
    for _ in 0..count {
        let (kind, flags, mask) = (word(&mut rest)?, word(&mut rest)?, word(&mut rest)?);
        let length = usize::try_from(word(&mut rest)?).ok()?;
        let padded = length.checked_next_multiple_of(4)?;
        let who = std::str::from_utf8(rest.get(..length)?).ok()?;
        rest = rest.get(padded..)?;
        if kind != ALLOW || flags & INHERIT_ONLY != 0 || mask & CHANGE == 0 {
            continue;
        }
        writers.push(match who {
            "OWNER@" => continue,
            "GROUP@" => Principal::Group(group_name.into()),
            _ if flags & IDENTIFIER_GROUP != 0 || who == "EVERYONE@" => {
                Principal::Group(who.into())
            }
            _ => Principal::User(who.into()),
        });
    }
    rest.is_empty().then_some(writers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn posix_acl(entries: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut bytes = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in entries {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(perm.to_le_bytes());
            bytes.extend(id.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn the_linux_parse_keeps_each_named_writer_that_the_mask_keeps() {
        const ANY: u32 = u32::MAX;
        let base = [(0x01, 7, ANY), (0x04, 5, ANY), (0x20, 5, ANY)];
        assert_eq!(posix_acl_writers(&posix_acl(&base)), Some(Vec::new()));
        let named = [
            (0x01, 7, ANY),
            (0x02, 6, 1002),
            (0x02, 4, 1003),
            (0x04, 5, ANY),
            (0x08, 7, 20),
            (0x10, 7, ANY),
            (0x20, 5, ANY),
        ];
        assert_eq!(
            posix_acl_writers(&posix_acl(&named)),
            Some(vec![AclId::User(1002), AclId::Group(20)])
        );
        let mut masked = named;
        masked[5] = (0x10, 5, ANY);
        assert_eq!(posix_acl_writers(&posix_acl(&masked)), Some(Vec::new()));
        assert_eq!(posix_acl_writers(&[1, 0, 0, 0]), None);
        assert_eq!(posix_acl_writers(&posix_acl(&base)[..7]), None);
    }

    #[test]
    fn a_bracket_clause_of_the_name_service_switch_is_not_a_source() {
        let local = [
            "passwd: files systemd\ngroup: files [SUCCESS=merge] systemd\n",
            "passwd: files [SUCCESS=return NOTFOUND=continue] systemd\n",
            "hosts: files dns\n# passwd: ldap\npasswd:\tfiles\n",
            "passwd: files usrfiles\ngroup: usrfiles files\n",
            "",
        ];
        for text in local {
            assert!(local_name_service(text), "{text}");
        }
        let remote = [
            "passwd: files sss\n",
            "group: files [NOTFOUND=continue] ldap\n",
            "passwd: files [SUCCESS=return ldap\n",
            "passwd: files \\\n  ldap\n",
            "hosts: files \\\npasswd: files\n",
        ];
        for text in remote {
            assert!(!local_name_service(text), "{text}");
        }
    }

    #[test]
    fn compat_and_a_directory_source_of_initgroups_count_as_remote() {
        let remote = [
            "passwd: compat\n",
            "group: compat\n",
            "passwd: files\ngroup: files\npasswd_compat: ldap\n",
            "passwd: compat\npasswd_compat: ldap\n",
            "passwd: files\ngroup: files\ninitgroups: files ldap\n",
        ];
        for text in remote {
            assert!(!local_name_service(text), "{text}");
        }
        assert!(local_name_service(
            "passwd: files\ngroup: files\ninitgroups: files\n"
        ));
    }

    fn nfs4_acl(entries: &[(u32, u32, u32, &str)]) -> Vec<u8> {
        let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
        let mut bytes = count.to_be_bytes().to_vec();
        for (kind, flags, mask, who) in entries {
            for word in [*kind, *flags, *mask, u32::try_from(who.len()).unwrap_or(0)] {
                bytes.extend(word.to_be_bytes());
            }
            bytes.extend(who.as_bytes());
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        bytes
    }

    #[test]
    fn the_nfs4_parse_keeps_each_allow_entry_that_can_change_the_entry() {
        const READ: u32 = 0x1;
        const WRITE: u32 = 0x2;
        let acl = nfs4_acl(&[
            (0, 0, READ | WRITE, "OWNER@"),
            (0, 0, WRITE, "GROUP@"),
            (0, 0, READ, "EVERYONE@"),
            (1, 0, WRITE, "EVERYONE@"),
            (0, 0x8, WRITE, "bob@example.org"),
            (0, 0, 0x4_0000, "carol@example.org"),
            (0, 0x40, 0x40, "staff@example.org"),
            (0, 0, 0x1_0000, "EVERYONE@"),
        ]);
        assert_eq!(
            nfs4_acl_writers(&acl, "alice"),
            Some(vec![
                Principal::Group("alice".into()),
                Principal::User("carol@example.org".into()),
                Principal::Group("staff@example.org".into()),
                Principal::Group("EVERYONE@".into()),
            ])
        );
        assert_eq!(nfs4_acl_writers(&nfs4_acl(&[]), "alice"), Some(Vec::new()));
        assert_eq!(nfs4_acl_writers(&acl[..acl.len() - 1], "alice"), None);
        assert_eq!(nfs4_acl_writers(&[0, 0, 0, 9], "alice"), None);
        let mut extra = nfs4_acl(&[(0, 0, READ, "OWNER@")]);
        extra.push(0);
        assert_eq!(nfs4_acl_writers(&extra, "alice"), None);
    }
}
