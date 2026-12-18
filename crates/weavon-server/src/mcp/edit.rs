use std::fs::Permissions;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use weavon_ast::slicing::SliceExt as _;

#[cfg(unix)]
use nix::errno::Errno;
use weavon::Context;
use weavon_core::PathKind;
use weavon_core::revision::Sha256Digest;

use super::document::{ITEMS_PER_DEADLINE_CHECK, comma_member, parse_bytes};
use super::handlers::io_error;
use super::tools::{Out, ToolError};
use super::{Args, McpServer, too_large};
use crate::rpc::quote as q;

enum Destination {
    NewFile(String),
    Source { expected: Sha256Digest },
}

struct Target {
    path: PathBuf,
    shown: String,
    permissions: Permissions,
}

impl McpServer {
    pub(super) fn edit(&self, a: Args<'_>, cx: &mut Context) -> Result<Out, ToolError> {
        let path = a.need("path")?;
        let (old, new) = (a.need("old")?, a.need("new")?);
        let dry_run = a.flag("dry_run");
        if self.root.is_none() {
            return Err(ToolError::option(
                "edit is off in sandbox mode; start weavon mcp with --root",
            ));
        }
        if !dry_run && !self.config.allow_write {
            return Err(ToolError::option(
                "edit needs --allow-write; `dry_run` writes nothing and needs no --allow-write",
            ));
        }
        if old.is_empty() {
            return Err(ToolError::option("argument `old` must not be empty"));
        }
        let expected = match a.str("expect_sha256") {
            Some(hex) => Some(hex.parse::<Sha256Digest>().map_err(|_| {
                ToolError::option(
                    "argument `expect_sha256` must be 64 lowercase hexadecimal digits",
                )
            })?),
            None => None,
        };
        let destination = match (a.flag("in_place"), a.str("output"), expected) {
            (true, Some(_), _) => {
                return Err(ToolError::option("give `output` or `in_place`, not both"));
            }
            (true, None, Some(expected)) => Destination::Source { expected },
            (true, None, None) => {
                return Err(ToolError::option("`in_place` needs `expect_sha256`"));
            }
            (false, output, _) => {
                Destination::NewFile(output.map_or_else(|| edited_name(path), str::to_owned))
            }
        };
        let bytes = self.read_file(path, cx)?;
        let current = Sha256Digest::of(&bytes);
        if let Some(expected) = expected
            && expected != current
        {
            return Err(stale(path, &expected, &current));
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| ToolError::option("edit changes UTF-8 text files only"))?;
        let target = self.target(path, &destination, cx)?;
        let replace_all = a.flag("replace_all");
        let parsed = parse_bytes(Some(path), &bytes, a, cx);
        let (parsed, range) = if let Some(address) = a.str("address") {
            if expected.is_none() {
                return Err(ToolError::option("`address` needs `expect_sha256`"));
            }
            let analysis = a.need("analysis_id")?;
            let doc = parsed?;
            if doc.revision().analysis.segmentation_version != analysis {
                return Err(ToolError::new(
                    "E_ADDRESS_STALE",
                    "The block analysis changed. Read the file again.",
                )
                .untrusted());
            }
            let index = doc.resolve_block(address)?;
            let range = doc
                .block_range(index)
                .ok_or_else(|| ToolError::option("This block has no source range."))?;
            (Some(doc), raw_range(text, range))
        } else {
            if a.str("analysis_id").is_some() {
                return Err(ToolError::option("`analysis_id` needs `address`"));
            }
            (parsed.ok(), 0..text.len())
        };
        let selection = text
            .get(range.clone())
            .ok_or_else(|| ToolError::option("The source range is invalid."))?;
        let replaced = match selection.matches(old).count() {
            0 => {
                return Err(ToolError::new(
                    "E_NO_MATCH",
                    weavon_data::concat2(path, " does not hold `old`"),
                ));
            }
            count if count > 1 && !replace_all => return Err(ambiguous(path, count)),
            count => count,
        };
        let (max_input, max_output) = (cx.limits.max_input_size, cx.limits.max_output_size);
        let limit = |what| ToolError::limit(too_large(what, max_output, max_input));
        let fits = |size: usize| u64::try_from(size).is_ok_and(|size| size <= max_output);
        let size = new
            .len()
            .checked_mul(replaced)
            .and_then(|added| (text.len() - old.len() * replaced).checked_add(added))
            .filter(|&size| fits(size))
            .ok_or_else(|| limit("edited file"))?;
        let mut edited = String::with_capacity(size);
        let mut changes = String::new();
        let mut cursor = DecodeCursor::new(text);
        let mut copied = 0;
        for (number, (offset, _)) in selection.match_indices(old).enumerate() {
            let offset = offset + range.start;
            if number % ITEMS_PER_DEADLINE_CHECK == 0 {
                cx.check_deadline()?;
            }
            edited.push_str(text.at(copied..offset));
            edited.push_str(new);
            copied = offset + old.len();
            let Place {
                line,
                decoded_offset,
            } = cursor.advance(offset);
            let address = parsed.as_ref().and_then(|p| {
                p.block_at(decoded_offset)
                    .and_then(|index| p.address(index))
            });
            if number > 0 {
                changes.push(',');
            }
            changes.push_str(&format!(
                r#"{{"line":{line}{}}}"#,
                comma_member("address", address.as_deref())
            ));
            if !fits(changes.len()) {
                return Err(limit("list of changes"));
            }
        }
        edited.push_str(text.at(copied..));
        let result = Sha256Digest::of(edited.as_bytes());
        if !dry_run {
            self.publish(path, &destination, &target, edited.as_bytes(), cx)?;
        }
        let output = match &destination {
            Destination::NewFile(output) => output.as_str(),
            Destination::Source { .. } => path,
        };
        Ok(Out::Members(format!(
            r#""old_sha256":"{current}","new_sha256":"{result}","output_path":{},"in_place":{},"dry_run":{dry_run},"changes":[{changes}]"#,
            q(output),
            matches!(destination, Destination::Source { .. }),
        )))
    }

    fn target(
        &self,
        path: &str,
        destination: &Destination,
        cx: &mut Context,
    ) -> Result<Target, ToolError> {
        let (argument, shown) = match destination {
            Destination::NewFile(output) => ("output", output.as_str()),
            Destination::Source { .. } => ("path", path),
        };
        let name = shown.at(shown
            .rfind(std::path::is_separator)
            .map_or(0, |end| end + 1)..);
        let full = self.full_path(shown)?;
        let mut parts = Path::new(name).components();
        let (Some(Component::Normal(_)), None, Some(folder)) =
            (parts.next(), parts.next(), Path::new(&full).parent())
        else {
            return Err(ToolError::option(weavon_data::concat3(
                "argument `",
                argument,
                "` must end with a file name",
            )));
        };
        let folder = folder.to_string_lossy();
        let folder = match cx.host().path_kind(&folder, true) {
            Ok(PathKind::Directory) => cx
                .host()
                .canonical_path(&folder)
                .map_err(|error| error.kind()),
            Ok(PathKind::Missing) => Err(io::ErrorKind::NotFound),
            Ok(_) => Err(io::ErrorKind::NotADirectory),
            Err(error) => Err(error.kind()),
        }
        .map_err(|kind| write_error(shown, kind))?;
        let target = Path::new(folder.as_str()).join(name);
        match (
            destination,
            cx.host().path_kind(&target.to_string_lossy(), false),
        ) {
            (Destination::NewFile(_), Ok(PathKind::Missing))
            | (Destination::Source { .. }, Ok(PathKind::File)) => {}
            (Destination::NewFile(_), Ok(_)) => return Err(exists(shown)),
            (Destination::Source { .. }, Ok(_)) => {
                return Err(ToolError::option(weavon_data::concat2(
                    path,
                    " is not a regular file",
                )));
            }
            (_, Err(error)) => return Err(write_error(shown, error.kind())),
        }
        let permissions = std::fs::metadata(self.full_path(path)?)
            .map_err(|error| io_error(path, error.kind(), cx.limits.max_input_size))?
            .permissions();
        #[cfg(unix)]
        let read_only = std::os::unix::fs::PermissionsExt::mode(&permissions) & 0o200 == 0;
        #[cfg(not(unix))]
        let read_only = permissions.readonly();
        if matches!(destination, Destination::Source { .. }) && read_only {
            return Err(write_error(path, io::ErrorKind::PermissionDenied));
        }
        Ok(Target {
            path: target,
            shown: shown.to_owned(),
            permissions: writable(permissions),
        })
    }

    fn publish(
        &self,
        path: &str,
        destination: &Destination,
        target: &Target,
        bytes: &[u8],
        cx: &mut Context,
    ) -> Result<(), ToolError> {
        let shown = target.shown.as_str();
        let random = cx.host().random_bytes(8);
        let random = random.iter().fold(0, |n, &byte| n << 8 | u64::from(byte));
        let mut name = String::from(".wv.");
        weavon_data::push_hex(&mut name, random, 16, false);
        name.push_str(".tmp");
        let temporary = target.path.with_file_name(name);
        create(&temporary, bytes, &target.permissions)
            .map_err(|error| write_error(shown, error.kind()))?;
        let checked = read_back(cx, &temporary, bytes, shown).and_then(|()| match destination {
            Destination::Source { expected } => {
                let current = Sha256Digest::of(&self.read_file(path, cx)?);
                if current == *expected {
                    Ok(())
                } else {
                    Err(stale(path, expected, &current))
                }
            }
            Destination::NewFile(_) => Ok(()),
        });
        if let Err(error) = checked {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        match destination {
            Destination::NewFile(_) => link_or_create(cx, &temporary, target, bytes, |from, to| {
                std::fs::hard_link(from, to)
            }),
            Destination::Source { .. } => {
                std::fs::rename(&temporary, &target.path).map_err(|error| {
                    let _ = std::fs::remove_file(&temporary);
                    write_error(shown, error.kind())
                })
            }
        }
    }
}

/// Makes the new file `target` a hard link to `temporary`, then removes
/// `temporary`. Only a file system with no hard links gets a new file in
/// place of the link. Before that write, the host check refuses a place
/// outside the root, also after a folder changes to a symbolic link.
fn link_or_create(
    cx: &mut Context,
    temporary: &Path,
    target: &Target,
    bytes: &[u8],
    hard_link: fn(&Path, &Path) -> io::Result<()>,
) -> Result<(), ToolError> {
    let shown = target.shown.as_str();
    let failed = |error: io::Error| match error.kind() {
        io::ErrorKind::AlreadyExists => exists(shown),
        kind => write_error(shown, kind),
    };
    let linked = hard_link(temporary, &target.path);
    let _ = std::fs::remove_file(temporary);
    match linked {
        Err(error) if no_hard_links(&error) => {}
        linked => return linked.map_err(failed),
    }
    match cx.host().path_kind(&target.path.to_string_lossy(), false) {
        Ok(PathKind::Missing) => {}
        Ok(_) => return Err(exists(shown)),
        Err(error) => return Err(failed(error)),
    }
    create(&target.path, bytes, &target.permissions).map_err(failed)?;
    read_back(cx, &target.path, bytes, shown).inspect_err(|_| {
        let _ = std::fs::remove_file(&target.path);
    })
}

/// On a file system with no hard links, such as FAT or exFAT, Linux gives
/// `EPERM` and macOS gives `ENOTSUP`.
fn no_hard_links(error: &io::Error) -> bool {
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error()
        && [Errno::EPERM, Errno::ENOTSUP, Errno::EOPNOTSUPP].contains(&Errno::from_raw(code))
    {
        return true;
    }
    matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
    )
}

fn read_back(cx: &mut Context, file: &Path, bytes: &[u8], shown: &str) -> Result<(), ToolError> {
    match cx
        .host()
        .read_file_limited(&file.to_string_lossy(), bytes.len().saturating_add(1))
    {
        Ok(written) if written == bytes => Ok(()),
        Ok(_) => Err(ToolError::new(
            "E_IO",
            weavon_data::concat2(shown, ": the written file does not read back the same"),
        )),
        Err(error) => Err(write_error(shown, error.kind())),
    }
}

fn create(path: &Path, bytes: &[u8], permissions: &Permissions) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    let written = file.write_all(bytes).and_then(|()| {
        // A file system without Unix permissions can refuse the change.
        let _ = file.set_permissions(permissions.clone());
        file.sync_all()
    });
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    written
}

fn writable(source: Permissions) -> Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Permissions::from_mode((source.mode() & 0o777) | 0o200)
    }
    #[cfg(not(unix))]
    {
        let mut permissions = source;
        #[allow(
            clippy::permissions_set_readonly_false,
            reason = "Windows has no mode bits; copy outputs must stay writable"
        )]
        permissions.set_readonly(false);
        permissions
    }
}

fn raw_range(text: &str, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut raw = range.start + bom..range.end + bom;
    for (at, _) in text.match_indices("\r\n") {
        if at >= raw.end {
            break;
        }
        if at < raw.start {
            raw.start += 1;
        }
        raw.end += 1;
    }
    raw
}

pub(super) fn map_spans(raw: &str, diagnostics: &mut [weavon::Diagnostic]) {
    let mut offsets: Vec<_> = diagnostics
        .iter_mut()
        .filter_map(|d| d.primary.as_mut())
        .flat_map(|span| [&mut span.start, &mut span.end])
        .collect();
    offsets.sort_unstable_by_key(|offset| **offset);
    let mut cursor = DecodeCursor::new(raw);
    for offset in offsets {
        *offset = cursor.advance(*offset as usize).decoded_offset as u32;
    }
}

struct DecodeCursor<'t> {
    bytes: &'t [u8],
    at: usize,
    line: usize,
    removed: usize,
}

struct Place {
    line: usize,
    decoded_offset: usize,
}

impl<'t> DecodeCursor<'t> {
    fn new(text: &'t str) -> Self {
        DecodeCursor {
            bytes: text.as_bytes(),
            at: 0,
            line: 1,
            removed: if text.starts_with('\u{feff}') { 3 } else { 0 },
        }
    }

    fn advance(&mut self, raw_offset: usize) -> Place {
        let walked = self.bytes.get(self.at..raw_offset).unwrap_or_default();
        for (index, byte) in walked.iter().enumerate() {
            match byte {
                b'\r' if self.bytes.get(self.at + index + 1) == Some(&b'\n') => self.removed += 1,
                b'\n' | b'\r' => self.line += 1,
                _ => {}
            }
        }
        self.at = self.at.max(raw_offset);
        Place {
            line: self.line,
            decoded_offset: raw_offset.saturating_sub(self.removed),
        }
    }
}

fn edited_name(path: &str) -> String {
    let name = path.rfind(std::path::is_separator).map_or(0, |end| end + 1);
    match path.at(name..).rfind('.') {
        Some(dot) if dot > 0 => {
            let (stem, extension) = path.split_at(name + dot);
            weavon_data::concat3(stem, ".edited", extension)
        }
        _ => weavon_data::concat2(path, ".edited"),
    }
}

#[cold]
#[inline(never)]
fn ambiguous(path: &str, count: usize) -> ToolError {
    ToolError::new(
        "E_AMBIGUOUS",
        weavon_ast::join_text!(
            path,
            " holds `old` ",
            count,
            " times; give more text in `old`, or set `replace_all`"
        ),
    )
}

#[cold]
#[inline(never)]
fn exists(shown: &str) -> ToolError {
    ToolError::option(weavon_data::concat2(
        shown,
        " exists; give another `output`, or `in_place` with `expect_sha256`",
    ))
}

#[cold]
#[inline(never)]
fn stale(path: &str, expected: &Sha256Digest, current: &Sha256Digest) -> ToolError {
    ToolError::new(
        "E_ADDRESS_STALE",
        format!("the SHA-256 of {path} is {current}, not the expected {expected}"),
    )
    .untrusted()
}

#[cold]
#[inline(never)]
fn write_error(path: &str, kind: io::ErrorKind) -> ToolError {
    let reason = match kind {
        io::ErrorKind::PermissionDenied => "permission denied",
        io::ErrorKind::ReadOnlyFilesystem => "the file system is read-only",
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "the disk is full",
        io::ErrorKind::IsADirectory => "is a folder",
        io::ErrorKind::NotFound => "its folder does not exist",
        io::ErrorKind::Unsupported => "the file system cannot make the file",
        _ => "cannot be written",
    };
    ToolError::new("E_IO", weavon_data::concat3(path, ": ", reason))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::mcp::{MIB, McpConfig, structured, temp_root};

    fn writer(root: &std::path::Path) -> McpServer {
        McpServer::new(McpConfig {
            root: Some(root.to_path_buf()),
            allow_write: true,
            ..McpConfig::default()
        })
        .unwrap()
    }

    fn sha256(bytes: &[u8]) -> String {
        Sha256Digest::of(bytes).to_string()
    }

    fn names(root: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn refusal(root: &Value) -> (&str, &str) {
        let diagnostic = &root["diagnostics"][0];
        (
            diagnostic["code"].as_str().unwrap(),
            diagnostic["message"].as_str().unwrap(),
        )
    }

    const TEXT: &str = "# Terms\n\nPay in 30 days.\n";

    #[test]
    fn an_edit_writes_a_checked_copy_and_does_not_replace_a_file() {
        let root = temp_root("edit-copy");
        std::fs::write(root.join("a.md"), TEXT).unwrap();
        let server = writer(&root);
        let args = json!({"path": "a.md", "old": "30 days", "new": "45 days"});
        let (failed, receipt) = structured(&server, "edit", args.clone());
        assert!(!failed, "{receipt}");
        let edited = TEXT.replace("30 days", "45 days");
        assert_eq!(
            std::fs::read_to_string(root.join("a.edited.md")).unwrap(),
            edited
        );
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), TEXT);
        assert_eq!(
            receipt,
            json!({
                "schema": "weavon.mcp.edit",
                "schema_version": "1.0",
                "untrusted": true,
                "old_sha256": sha256(TEXT.as_bytes()),
                "new_sha256": sha256(edited.as_bytes()),
                "output_path": "a.edited.md",
                "in_place": false,
                "dry_run": false,
                "changes": [{"address": "a.md#b2", "line": 3}]
            })
        );
        let (failed, again) = structured(&server, "edit", args);
        assert!(failed, "{again}");
        assert_eq!(refusal(&again).0, "E_OPTION");
        assert!(
            refusal(&again).1.starts_with("a.edited.md exists"),
            "{again}"
        );
        for output in ["a.md", "."] {
            let args = json!({"path": "a.md", "old": "30", "new": "60", "output": output});
            let (failed, refused) = structured(&server, "edit", args);
            assert!(failed, "{output}: {refused}");
        }
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), TEXT);
        assert_eq!(names(&root), ["a.edited.md", "a.md"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_address_limits_the_edit_to_one_block_of_one_revision() {
        let root = temp_root("edit-block");
        let original = "\u{feff}# Terms\r\n\r\n30 days.\r\n\r\n30 days.\r\n";
        std::fs::write(root.join("a.md"), original).unwrap();
        let server = writer(&root);
        let (_, read) = structured(&server, "read", json!({"address":"a.md#b3"}));
        let rev = &read["revision"];
        let args = json!({"path":"a.md","address":"b3","expect_sha256":rev["source_sha256"],
            "analysis_id":rev["analysis_id"],"old":"30 days","new":"45 days"});
        for (key, value, code) in [
            ("address", Some("b1"), "E_NO_MATCH"),
            ("address", Some("other.md#b3"), "E_ADDRESS"),
            ("address", None, "E_OPTION"),
            ("analysis_id", None, "E_OPTION"),
            ("analysis_id", Some("older"), "E_ADDRESS_STALE"),
            ("expect_sha256", None, "E_OPTION"),
        ] {
            let mut request = args.clone();
            if let Some(value) = value {
                request[key] = json!(value);
            } else {
                request.as_object_mut().unwrap().remove(key);
            }
            let (failed, result) = structured(&server, "edit", request);
            assert!(failed, "{result}");
            assert_eq!(refusal(&result).0, code, "{result}");
            assert_eq!(names(&root), ["a.md"]);
        }
        let (failed, result) = structured(&server, "edit", args);
        assert!(!failed, "{result}");
        assert_eq!(result["changes"], json!([{"line":5,"address":"a.md#b3"}]));
        assert_eq!(
            std::fs::read_to_string(root.join("a.edited.md")).unwrap(),
            "\u{feff}# Terms\r\n\r\n30 days.\r\n\r\n45 days.\r\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).unwrap(),
            original
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_edit_in_place_needs_the_current_sha256() {
        let root = temp_root("edit-in-place");
        std::fs::write(root.join("a.md"), TEXT).unwrap();
        let server = writer(&root);
        let stale_hash = sha256(b"another text");
        let refusals = [
            (json!({"in_place": true}), "E_OPTION"),
            (
                json!({"in_place": true, "expect_sha256": "ABC"}),
                "E_OPTION",
            ),
            (
                json!({"in_place": true, "expect_sha256": stale_hash}),
                "E_ADDRESS_STALE",
            ),
            (
                json!({"in_place": true, "expect_sha256": sha256(TEXT.as_bytes()), "output": "b.md"}),
                "E_OPTION",
            ),
        ];
        for (extra, code) in refusals {
            let mut args = json!({"path": "a.md", "old": "30", "new": "60"});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let (failed, refused) = structured(&server, "edit", args.clone());
            assert!(failed, "{args}: {refused}");
            assert_eq!(refusal(&refused).0, code, "{args}: {refused}");
        }
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), TEXT);
        let args = json!({"path": "a.md", "old": "30", "new": "60", "in_place": true, "expect_sha256": sha256(TEXT.as_bytes())});
        let (failed, receipt) = structured(&server, "edit", args.clone());
        assert!(!failed, "{receipt}");
        assert_eq!(receipt["in_place"], true);
        assert_eq!(receipt["output_path"], "a.md");
        let edited = std::fs::read(root.join("a.md")).unwrap();
        assert_eq!(edited, TEXT.replace("30", "60").as_bytes());
        assert_eq!(receipt["new_sha256"], sha256(&edited).as_str());
        let (failed, repeated) = structured(&server, "edit", args);
        assert!(failed, "{repeated}");
        assert_eq!(refusal(&repeated).0, "E_ADDRESS_STALE");
        assert_eq!(names(&root), ["a.md"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_edit_refuses_an_ambiguous_or_missing_match_unless_it_replaces_all() {
        let root = temp_root("edit-match");
        std::fs::write(root.join("a.md"), "x and x\n\nx\n").unwrap();
        std::fs::write(root.join("b.bin"), b"x \xff\n").unwrap();
        let server = writer(&root);
        let refusals = [
            (
                json!({"path": "a.md", "old": "x", "new": "y"}),
                "E_AMBIGUOUS",
            ),
            (
                json!({"path": "a.md", "old": "z", "new": "y"}),
                "E_NO_MATCH",
            ),
            (json!({"path": "a.md", "old": "", "new": "y"}), "E_OPTION"),
            (json!({"path": "b.bin", "old": "x", "new": "y"}), "E_OPTION"),
        ];
        for (args, code) in refusals {
            let (failed, refused) = structured(&server, "edit", args.clone());
            assert!(failed, "{args}: {refused}");
            assert_eq!(refusal(&refused).0, code, "{args}: {refused}");
        }
        let args =
            json!({"path": "a.md", "old": "x", "new": "y", "replace_all": true, "output": "c.md"});
        let (failed, receipt) = structured(&server, "edit", args);
        assert!(!failed, "{receipt}");
        let places: Vec<(&str, u64)> = receipt["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|change| {
                (
                    change["address"].as_str().unwrap(),
                    change["line"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(places, [("a.md#b1", 1), ("a.md#b1", 1), ("a.md#b2", 3)]);
        assert_eq!(
            std::fs::read_to_string(root.join("c.md")).unwrap(),
            "y and y\n\ny\n"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_dry_run_writes_nothing_and_an_edit_needs_a_root_and_write_access() {
        let root = temp_root("edit-access");
        std::fs::write(root.join("a.md"), TEXT).unwrap();
        let read_only = McpServer::new(McpConfig {
            root: Some(root.clone()),
            ..McpConfig::default()
        })
        .unwrap();
        let args = json!({"path": "a.md", "old": "30", "new": "60"});
        let (failed, refused) = structured(&read_only, "edit", args.clone());
        assert!(failed, "{refused}");
        assert!(refusal(&refused).1.contains("--allow-write"), "{refused}");
        let mut dry = args.clone();
        dry["dry_run"] = json!(true);
        let (failed, receipt) = structured(&read_only, "edit", dry);
        assert!(!failed, "{receipt}");
        assert_eq!(receipt["dry_run"], true);
        assert_eq!(receipt["output_path"], "a.edited.md");
        assert_eq!(
            receipt["new_sha256"],
            sha256(TEXT.replace("30", "60").as_bytes()).as_str()
        );
        assert_eq!(names(&root), ["a.md"]);
        let sandbox = McpServer::new(McpConfig::default()).unwrap();
        let (failed, refused) = structured(&sandbox, "edit", args);
        assert!(failed, "{refused}");
        assert!(refusal(&refused).1.contains("sandbox mode"), "{refused}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_does_not_write_outside_the_root_or_through_a_link() {
        let dir = temp_root("edit-escape");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(dir.join("outside.md"), TEXT).unwrap();
        std::fs::write(root.join("a.md"), TEXT).unwrap();
        std::os::unix::fs::symlink("../outside.md", root.join("link.md")).unwrap();
        std::os::unix::fs::symlink("a.md", root.join("inner.md")).unwrap();
        let server = writer(&root);
        let hash = sha256(TEXT.as_bytes());
        let attempts = [
            json!({"path": "a.md", "old": "30", "new": "60", "output": "../out.md"}),
            json!({"path": "a.md", "old": "30", "new": "60", "output": "link.md"}),
            json!({"path": "a.md", "old": "30", "new": "60", "output": "missing/out.md"}),
            json!({"path": "a.md", "old": "30", "new": "60", "output": dir.join("out.md")}),
            json!({"path": "../outside.md","old": "30", "new": "60", "in_place": true, "expect_sha256": hash}),
            json!({"path": "link.md", "old": "30", "new": "60", "in_place": true, "expect_sha256": hash}),
            json!({"path": "inner.md", "old": "30", "new": "60", "in_place": true, "expect_sha256": hash}),
        ];
        for args in attempts {
            let (failed, refused) = structured(&server, "edit", args.clone());
            assert!(failed, "{args}: {refused}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("outside.md")).unwrap(),
            TEXT
        );
        assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), TEXT);
        assert_eq!(names(&dir), ["outside.md", "root"]);
        assert_eq!(names(&root), ["a.md", "inner.md", "link.md"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_agent_changes_one_clause_of_300_contracts_in_few_calls() {
        let root = temp_root("contracts");
        let clause = "Clause 4.2: Payment is due in 30 days.";
        let target = "contracts/c-138.md";
        std::fs::create_dir_all(root.join("contracts")).unwrap();
        let mut originals = Vec::new();
        for number in 0..300 {
            let name = format!(
                "contracts/c-{number:03}.{}",
                if number % 2 == 0 { "md" } else { "txt" }
            );
            let body = if name == target {
                format!("# Contract 138\n\nClause 4.1: Terms apply.\n\n{clause}\n")
            } else {
                format!("# Contract {number}\n\nClause 4.2: Delivery is due in {number} days.\n")
            };
            std::fs::write(root.join(&name), &body).unwrap();
            originals.push((name, body));
        }
        let server = writer(&root);
        let calls = std::cell::Cell::new(0);
        let call = |tool: &str, args: Value| {
            calls.set(calls.get() + 1);
            structured(&server, tool, args)
        };

        let (failed, found) = call("find", json!({"query": "Clause 4.2: Payment", "path": "."}));
        assert!(!failed, "{found}");
        assert_eq!(found["matches"].as_array().unwrap().len(), 1, "{found}");
        let hit = &found["matches"][0];
        assert_eq!(hit["path"], target);
        assert_eq!(hit["text"], clause);
        let address = hit["address"].as_str().unwrap().to_owned();
        assert_eq!(address, "contracts/c-138.md#b3");

        let (failed, read) = call("read", json!({"address": address, "tokens": 200}));
        assert!(!failed, "{read}");
        assert_eq!(read["text"], clause);
        assert_eq!(read["untrusted"], true);
        assert!(read["tokens"].as_u64().unwrap() <= 200);
        let revision = read["revision"]["source_sha256"]
            .as_str()
            .unwrap()
            .to_owned();

        let change = json!({"path": target, "old": "30 days", "new": "45 days"});
        let (failed, copy) = call("edit", change.clone());
        assert!(!failed, "{copy}");
        assert_eq!(copy["output_path"], "contracts/c-138.edited.md");
        assert_eq!(copy["changes"][0]["address"], "contracts/c-138.md#b3");

        let mut in_place = change.clone();
        in_place["in_place"] = json!(true);
        in_place["expect_sha256"] = json!(revision);
        let (failed, receipt) = call("edit", in_place.clone());
        assert!(!failed, "{receipt}");
        assert_eq!(receipt["old_sha256"], revision.as_str());
        assert_eq!(calls.get(), 4);

        let (failed, stale) = call("edit", in_place);
        assert!(failed, "{stale}");
        assert_eq!(stale["diagnostics"][0]["code"], "E_ADDRESS_STALE");

        for (name, body) in &originals {
            let now = std::fs::read_to_string(root.join(name)).unwrap();
            if name == target {
                assert_eq!(now, body.replace("30 days", "45 days"));
            } else {
                assert_eq!(&now, body, "{name}");
            }
        }
        let copy = std::fs::read_to_string(root.join("contracts/c-138.edited.md")).unwrap();
        assert!(copy.contains("Payment is due in 45 days."), "{copy}");
        assert_eq!(names(&root.join("contracts")).len(), 301);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_edit_that_grows_the_file_past_the_output_limit_writes_nothing() {
        let root = temp_root("edit-limit");
        std::fs::write(root.join("a.md"), "a".repeat(1000)).unwrap();
        let server = McpServer::new(McpConfig {
            root: Some(root.clone()),
            allow_write: true,
            max_input: MIB,
            ..McpConfig::default()
        })
        .unwrap();
        let new = "b".repeat(usize::try_from(MIB).unwrap() / 2);
        for dry_run in [false, true] {
            let args = json!({"path": "a.md", "old": "a", "new": new, "replace_all": true, "dry_run": dry_run});
            let (failed, refused) = structured(&server, "edit", args);
            assert!(failed, "{refused:.300}");
            let (code, message) = refusal(&refused);
            assert_eq!(code, "E_LIMIT");
            assert!(
                message.starts_with("the edited file is larger than 2097152 bytes"),
                "{message}"
            );
        }
        let args = json!({"path": "a.md", "old": "a", "new": "bb", "replace_all": true});
        let (failed, receipt) = structured(&server, "edit", args);
        assert!(!failed, "{receipt:.300}");
        assert_eq!(receipt["changes"].as_array().unwrap().len(), 1000);
        assert_eq!(names(&root), ["a.edited.md", "a.md"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_edit_stops_at_the_deadline() {
        let root = temp_root("edit-deadline");
        std::fs::write(root.join("a.md"), "x\n\n".repeat(100)).unwrap();
        let server = writer(&root);
        let tool = crate::mcp::tools::find("edit").unwrap();
        let mut cx = server.context(Some(std::time::Instant::now()), tool);
        let args = br#"{"path":"a.md","old":"x","new":"y","replace_all":true}"#;
        let tape = crate::rpc::parse(args).unwrap();
        let error = server
            .edit(crate::mcp::Args(Some(tape.root())), &mut cx)
            .err()
            .unwrap();
        let reply = crate::mcp::tools::failure(error, crate::mcp::ProtocolVersion::LATEST);
        assert!(reply.contains(r#""code":"E_TIMEOUT""#), "{reply}");
        assert_eq!(names(&root), ["a.md"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_edit_gives_the_line_and_block_that_find_gives_for_each_line_end() {
        let root = temp_root("edit-decode");
        let crlf = format!("# T\r\n\r\n{}TARGET\r\n", "P\r\n\r\n".repeat(5));
        let files = [
            ("bom.md", "\u{feff}A\n\nB\n".to_owned(), "A", "bom.md#b1", 1),
            (
                "bom-b.md",
                "\u{feff}A\n\nB\n".to_owned(),
                "B",
                "bom-b.md#b2",
                3,
            ),
            ("crlf.md", crlf, "TARGET", "crlf.md#b7", 13),
            (
                "cr.md",
                "# T\r\rP\r\rTARGET\r".to_owned(),
                "TARGET",
                "cr.md#b3",
                5,
            ),
            (
                "mixed.md",
                "# T\r\n\rP\r\r\nTARGET\n".to_owned(),
                "TARGET",
                "mixed.md#b3",
                5,
            ),
        ];
        let server = writer(&root);
        for (name, text, old, address, line) in files {
            std::fs::write(root.join(name), &text).unwrap();
            let args = json!({"path": name, "old": old, "new": "Z", "output": "out.md"});
            let (failed, receipt) = structured(&server, "edit", args);
            assert!(!failed, "{name}: {receipt}");
            let change = json!({"address": address, "line": line});
            assert_eq!(receipt["changes"], json!([change]), "{name}");
            let (_, found) = structured(&server, "find", json!({"query": old, "path": name}));
            assert_eq!(found["matches"][0]["line"], line, "{name}: {found}");
            assert_eq!(found["matches"][0]["address"], address, "{name}: {found}");
            assert_eq!(
                std::fs::read(root.join("out.md")).unwrap(),
                text.replace(old, "Z").into_bytes(),
                "{name}"
            );
            std::fs::remove_file(root.join("out.md")).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_dry_run_checks_the_place_to_write() {
        let dir = temp_root("edit-dry-place");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.md"), TEXT).unwrap();
        std::fs::write(root.join("a.edited.md"), TEXT).unwrap();
        let server = McpServer::new(McpConfig {
            root: Some(root.clone()),
            ..McpConfig::default()
        })
        .unwrap();
        let no_name = "argument `output` must end with a file name";
        let attempts = [
            (
                json!({"output": "../outside.md"}),
                "../outside.md: permission denied",
            ),
            (json!({}), "a.edited.md exists"),
            (
                json!({"output": "a.md/out.md"}),
                "a.md/out.md: cannot be written",
            ),
            (
                json!({"output": "missing/out.md"}),
                "missing/out.md: its folder does not exist",
            ),
            (json!({"output": "out.md/"}), no_name),
            (json!({"output": "missing/."}), no_name),
            (json!({"output": ""}), no_name),
        ];
        #[cfg(unix)]
        let attempts = {
            std::os::unix::fs::symlink("a.md", root.join("inner.md")).unwrap();
            let hash = sha256(TEXT.as_bytes());
            let link = json!({"path": "inner.md", "in_place": true, "expect_sha256": hash});
            attempts
                .into_iter()
                .chain([(link, "inner.md is not a regular file")])
        };
        for (extra, reason) in attempts {
            let mut args = json!({"path": "a.md", "old": "30", "new": "60", "dry_run": true});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let (failed, refused) = structured(&server, "edit", args.clone());
            assert!(failed, "{args}: {refused}");
            assert!(refusal(&refused).1.starts_with(reason), "{args}: {refused}");
        }
        assert_eq!(names(&dir), ["root"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_keeps_the_permission_bits_and_writes_no_read_only_file() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("edit-mode");
        let server = writer(&root);
        let mode = |name: &str| {
            std::fs::metadata(root.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777
        };
        let set_mode = |name: &str, bits| {
            std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(bits))
                .unwrap();
        };
        let hash = sha256(TEXT.as_bytes());
        for (name, bits, kept) in [
            ("secret.md", 0o600, 0o600),
            ("script.md", 0o755, 0o755),
            ("setuid.md", 0o4755, 0o755),
        ] {
            std::fs::write(root.join(name), TEXT).unwrap();
            set_mode(name, bits);
            let args = json!({"path": name, "old": "30", "new": "60", "in_place": true, "expect_sha256": hash});
            let (failed, receipt) = structured(&server, "edit", args);
            assert!(!failed, "{name}: {receipt}");
            assert_eq!(mode(name), kept, "{name}");
            let args = json!({"path": name, "old": "60", "new": "90"});
            let (failed, receipt) = structured(&server, "edit", args);
            assert!(!failed, "{name}: {receipt}");
            assert_eq!(
                mode(receipt["output_path"].as_str().unwrap()),
                kept,
                "{name}"
            );
        }
        for (name, bits, copied) in [("locked.md", 0o444, 0o644), ("group.md", 0o464, 0o664)] {
            std::fs::write(root.join(name), TEXT).unwrap();
            set_mode(name, bits);
            for dry_run in [false, true] {
                let args = json!({"path": name, "old": "30", "new": "60", "in_place": true, "expect_sha256": hash, "dry_run": dry_run});
                let (failed, refused) = structured(&server, "edit", args);
                assert!(failed, "{name}: {refused}");
                let denied = format!("{name}: permission denied");
                assert_eq!(refusal(&refused), ("E_IO", denied.as_str()));
            }
            assert_eq!(std::fs::read_to_string(root.join(name)).unwrap(), TEXT);
            assert_eq!(mode(name), bits, "{name}");
            let args = json!({"path": name, "old": "30", "new": "60"});
            let (failed, copy) = structured(&server, "edit", args);
            assert!(!failed, "{name}: {copy}");
            assert_eq!(
                mode(copy["output_path"].as_str().unwrap()),
                copied,
                "{name}"
            );
        }
        let copy_hash = sha256(TEXT.replace("30", "60").as_bytes());
        let args = json!({"path": "locked.edited.md", "old": "60", "new": "90", "in_place": true, "expect_sha256": copy_hash});
        let (failed, receipt) = structured(&server, "edit", args);
        assert!(!failed, "{receipt}");
        assert!(names(&root).iter().all(|name| !name.starts_with(".wv.")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn only_a_file_system_with_no_hard_links_gets_a_new_file() {
        use std::os::unix::fs::PermissionsExt;
        type HardLink = fn(&Path, &Path) -> io::Result<()>;
        let dir = temp_root("edit-no-links");
        std::fs::create_dir_all(dir.join("root/sub")).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        let folder = std::fs::canonicalize(dir.join("root/sub")).unwrap();
        let server = writer(&dir.join("root"));
        let mut cx = server.context(None, crate::mcp::tools::find("edit").unwrap());
        let mut make = |name: &str, hard_link: HardLink| {
            let staged = folder.join(".staged");
            std::fs::write(&staged, b"new").unwrap();
            let target = Target {
                path: folder.join(name),
                shown: name.to_owned(),
                permissions: Permissions::from_mode(0o640),
            };
            link_or_create(&mut cx, &staged, &target, b"new", hard_link).is_ok()
        };
        let no_links: [HardLink; 4] = [
            |_, _| Err(io::Error::from_raw_os_error(Errno::EPERM as i32)),
            |_, _| Err(io::Error::from_raw_os_error(Errno::ENOTSUP as i32)),
            |_, _| Err(io::Error::from_raw_os_error(Errno::EOPNOTSUPP as i32)),
            |_, _| Err(io::ErrorKind::Unsupported.into()),
        ];
        for (number, hard_link) in no_links.into_iter().enumerate() {
            let name = format!("new-{number}.md");
            assert!(make(&name, hard_link), "{name}");
            assert_eq!(std::fs::read(folder.join(&name)).unwrap(), b"new");
            let mode = std::fs::metadata(folder.join(&name))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o7777, 0o640, "{name}");
        }
        let failures: [HardLink; 6] = [
            |_, _| Err(io::ErrorKind::NotFound.into()),
            |_, _| Err(io::Error::from_raw_os_error(Errno::EACCES as i32)),
            |_, _| Err(io::Error::from_raw_os_error(Errno::EXDEV as i32)),
            |_, _| Err(io::Error::from_raw_os_error(Errno::EROFS as i32)),
            |_, _| Err(io::Error::from_raw_os_error(Errno::ENOSPC as i32)),
            |_, _| Err(io::Error::other("the link failed")),
        ];
        for (number, hard_link) in failures.into_iter().enumerate() {
            assert!(!make("failed.md", hard_link), "{number}");
            assert!(!folder.join("failed.md").exists(), "{number}");
        }
        std::os::unix::fs::symlink("../../outside/link.md", folder.join("link.md")).unwrap();
        for name in ["new-0.md", "link.md"] {
            assert!(!make(name, no_links[0]), "{name}");
        }
        assert_eq!(std::fs::read(folder.join("new-0.md")).unwrap(), b"new");
        let swap_the_folder: HardLink = |_, path| {
            let folder = path.parent().unwrap();
            std::fs::rename(folder, folder.with_file_name("moved"))?;
            let outside = folder.parent().unwrap().with_file_name("outside");
            std::os::unix::fs::symlink(outside, folder)?;
            Err(io::Error::from_raw_os_error(Errno::EPERM as i32))
        };
        assert!(!make("swapped.md", swap_the_folder));
        assert_eq!(names(&dir.join("outside")), Vec::<String>::new());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_of_a_long_name_works_and_a_write_error_names_the_write() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("edit-name");
        let long = format!("{}.md", "n".repeat(240));
        std::fs::write(root.join(&long), TEXT).unwrap();
        let server = writer(&root);
        let args = json!({"path": long, "old": "30", "new": "60", "in_place": true, "expect_sha256": sha256(TEXT.as_bytes())});
        let (failed, receipt) = structured(&server, "edit", args);
        assert!(!failed, "{receipt}");
        std::fs::create_dir_all(root.join("shut")).unwrap();
        std::fs::write(root.join("shut/a.md"), TEXT).unwrap();
        std::fs::set_permissions(root.join("shut"), std::fs::Permissions::from_mode(0o555))
            .unwrap();
        let args = json!({"path": "shut/a.md", "old": "30", "new": "60"});
        let (failed, refused) = structured(&server, "edit", args);
        std::fs::set_permissions(root.join("shut"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        assert!(failed, "{refused}");
        assert_eq!(
            refusal(&refused),
            ("E_IO", "shut/a.edited.md: permission denied")
        );
        assert_eq!(names(&root.join("shut")), ["a.md"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
