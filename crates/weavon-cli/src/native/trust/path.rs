use weavon::Host;
use weavon::ast::slicing::SliceExt as _;

#[derive(Debug)]
pub(super) enum Root {
    Relative,
    /// A Windows path from the top of the current drive, such as `\a\b`.
    CurrentDrive,
    /// A Windows path from the current folder of a drive, such as `C:a\b`.
    DriveRelative(String),
    Absolute(String),
}

impl Root {
    fn text(&self) -> &str {
        match self {
            Root::Relative => "",
            Root::CurrentDrive => r"\",
            Root::DriveRelative(drive) | Root::Absolute(drive) => drive,
        }
    }
}

/// The rules of the paths of one operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathStyle {
    windows: bool,
    fold_case: bool,
}

impl PathStyle {
    /// Linux and the other Unix systems: `/` and letter case.
    pub const POSIX: PathStyle = PathStyle {
        windows: false,
        fold_case: false,
    };
    /// macOS: `/`, and a usual volume ignores letter case.
    pub const MACOS: PathStyle = PathStyle {
        windows: false,
        fold_case: true,
    };
    /// Windows: `\` and `/`, drive letters, and no letter case.
    pub const WINDOWS: PathStyle = PathStyle {
        windows: true,
        fold_case: true,
    };
    /// The style of this system.
    pub const HOST: PathStyle = if cfg!(windows) {
        PathStyle::WINDOWS
    } else if cfg!(target_os = "macos") {
        PathStyle::MACOS
    } else {
        PathStyle::POSIX
    };

    pub(super) fn is_separator(self, c: char) -> bool {
        c == '/' || (self.windows && c == '\\')
    }

    pub(super) fn separator(self) -> char {
        if self.windows { '\\' } else { '/' }
    }

    /// Returns the path without the Windows prefix `\\?\`, for a message:
    /// `\\?\C:\p` gives `C:\p`, and `\\?\UNC\server\share` gives
    /// `\\server\share`.
    pub fn plain(self, path: &str) -> String {
        if !self.windows {
            return path.to_owned();
        }
        if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }

    pub(super) fn split(self, path: &str) -> (Root, Vec<String>) {
        let path = self.plain(path);
        let (root, rest) = if self.windows {
            let bytes = path.as_bytes();
            if path.starts_with(r"\\") || path.starts_with("//") {
                let mut parts = path.at(2..).splitn(3, |c: char| self.is_separator(c));
                let server = parts.next().unwrap_or_default();
                let share = parts.next().unwrap_or_default();
                (
                    Root::Absolute(format!(r"\\{server}\{share}")),
                    parts.next().unwrap_or_default().to_owned(),
                )
            } else if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
                let drive = path.at(..2).to_owned();
                if path.at(2..).starts_with(['\\', '/']) {
                    (Root::Absolute(drive), path.at(2..).to_owned())
                } else {
                    (Root::DriveRelative(drive), path.at(2..).to_owned())
                }
            } else if path.starts_with(['\\', '/']) {
                (Root::CurrentDrive, path.clone())
            } else {
                (Root::Relative, path.clone())
            }
        } else if path.starts_with('/') {
            (Root::Absolute("/".to_owned()), path.clone())
        } else {
            (Root::Relative, path.clone())
        };
        let parts = rest
            .split(|c: char| self.is_separator(c))
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        (root, parts)
    }

    /// Returns the absolute form of `path` from the folder `cwd`, with each
    /// `.` and `..` part resolved by text.
    pub fn absolute(self, path: &str, cwd: &str) -> String {
        let (root, parts) = self.split(path);
        let (root, mut out) = match root {
            Root::Relative => self.split(cwd),
            Root::CurrentDrive => (self.split(cwd).0, Vec::new()),
            Root::DriveRelative(drive) => {
                let (cwd_root, cwd_parts) = self.split(cwd);
                if cwd_root.text().eq_ignore_ascii_case(&drive) {
                    (cwd_root, cwd_parts)
                } else {
                    let parts = self.split(&drive_folder(&drive)).1;
                    (Root::Absolute(drive), parts)
                }
            }
            Root::Absolute(_) => (root, Vec::new()),
        };
        for part in parts {
            match part.as_str() {
                "." => {}
                ".." => {
                    out.pop();
                }
                _ => out.push(part),
            }
        }
        let separator = self.separator().to_string();
        let mut text = root.text().to_owned();
        if !text.ends_with(['/', '\\']) {
            text.push_str(&separator);
        }
        text.push_str(&out.join(&separator));
        text
    }

    /// Returns `path` from the folder `cwd` with each `.` and `..` part
    /// kept, as the system gets it. On Unix, the system resolves a `..`
    /// after the link before it, so `link/..` is the parent of the target of
    /// `link`.
    pub(super) fn joined(self, path: &str, cwd: &str) -> String {
        match self.split(path).0 {
            Root::Absolute(_) => path.to_owned(),
            Root::Relative => {
                let cwd = cwd.trim_end_matches(|c: char| self.is_separator(c));
                format!("{cwd}{}{path}", self.separator())
            }
            Root::CurrentDrive => format!("{}{path}", self.split(cwd).0.text()),
            Root::DriveRelative(drive) => {
                let cwd_root = self.split(cwd).0;
                if cwd_root.text().eq_ignore_ascii_case(&drive) {
                    let cwd = cwd.trim_end_matches(|c: char| self.is_separator(c));
                    format!("{cwd}{}{}", self.separator(), &path[drive.len()..])
                } else {
                    path.to_owned()
                }
            }
        }
    }

    /// Returns `true` when the absolute path `path` is the folder `root` or
    /// is inside it.
    pub fn is_inside(self, path: &str, root: &str) -> bool {
        let same = |a: &str, b: &str| {
            if self.fold_case {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        };
        let (Root::Absolute(path_root), path_parts) = self.split(path) else {
            return false;
        };
        let (Root::Absolute(root_root), root_parts) = self.split(root) else {
            return false;
        };
        same(&path_root, &root_root)
            && path_parts.len() >= root_parts.len()
            && root_parts.iter().zip(&path_parts).all(|(a, b)| same(a, b))
    }

    pub(super) fn parent(self, path: &str) -> (&str, &str) {
        match path.rfind(|c: char| self.is_separator(c)) {
            Some(0) => (path.at(..1), path.at(1..)),
            Some(at) => (path.at(..at), path.at(at + 1..)),
            None => (".", path),
        }
    }

    /// Returns `path` from the folder `cwd` when it is inside it, else the
    /// plain absolute path.
    pub fn shown(self, path: &str, cwd: &str) -> String {
        let absolute = self.absolute(path, cwd);
        let parts = self.split(&absolute).1;
        let cwd_parts = self.split(cwd).1;
        if self.is_inside(&absolute, cwd) && parts.len() > cwd_parts.len() {
            return parts
                .at(cwd_parts.len()..)
                .join(&self.separator().to_string());
        }
        self.plain(&absolute)
    }

    /// Returns `path` relative to `cwd`, resolving aliases on `cwd` and the
    /// parent folder without following a final symbolic link.
    pub fn shown_on(self, path: &str, cwd: &str, host: &mut dyn Host) -> String {
        let absolute = self.absolute(path, cwd);
        let plain = self.plain(&absolute);
        let direct = self.shown(&absolute, cwd);
        if direct != plain {
            return direct;
        }
        let resolved_cwd = host.canonical_path(cwd).ok();
        let cwd_ref = resolved_cwd.as_ref().map_or(cwd, weavon::ast::Text::as_str);
        let (folder, name) = self.parent(&absolute);
        let resolved = weavon::ast::match_name! { name,
            "" | "." | ".." => host.canonical_path(&absolute).ok().map(String::from),
            _ => host.canonical_path(folder).ok().map(|p| {
                let dir = p.as_str().trim_end_matches(|c| self.is_separator(c));
                format!("{dir}{}{name}", self.separator())
            }),
        };
        let target = resolved.as_deref().unwrap_or(&absolute);
        let relative = self.shown(target, cwd_ref);
        if relative != self.plain(target) {
            relative
        } else {
            plain
        }
    }
}

/// Returns the current folder of `drive`, which Windows keeps for each
/// drive, for example `D:\work` for `D:`.
#[cfg(windows)]
fn drive_folder(drive: &str) -> String {
    std::path::absolute(drive)
        .ok()
        .and_then(|folder| folder.to_str().map(str::to_owned))
        .unwrap_or_else(|| weavon::ast::join_text!(drive, "\\"))
}

/// Another system has no current folder for a drive, so a drive-relative
/// path starts at the root of the drive.
#[cfg(not(windows))]
fn drive_folder(drive: &str) -> String {
    weavon::ast::join_text!(drive, "\\")
}
