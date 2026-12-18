use weavon_ast::SortCold as _;
use weavon_ast::json::JsonValue;

use super::fields::{Object, first_repeat};
use super::{PackError, PackKind, PackName};
use crate::context::is_safe_media_segment;
use crate::json::Json;
use crate::revision::Sha256Digest;

/// The SPDX identifiers that a licence expression of a data pack can name.
///
/// They are the `allow` list of `deny.toml`, and `OFL-1.1` and `CC-BY-4.0`
/// for fonts and data, by the data pack rule of `docs/adr/0004-seams.md`.
/// An expression joins identifiers with `AND`, `OR` and parentheses, and
/// each identifier of it must be on this list.
///
/// The table gives the rule of each kind of pack, by
/// `docs/adr/0004-seams.md`.
///
/// | Kind | Identifiers | `WITH` |
/// | --- | --- | --- |
/// | `data` | this list | no |
/// | `wasm` | this list and `MPL-2.0`, with a notice for each `MPL-2.0` file | no |
/// | `executable` | each identifier in SPDX form except `NONE` and `NOASSERTION` | yes |
pub const PERMITTED_LICENCES: &[&str] = &[
    "MIT",
    "Apache-2.0",
    "Zlib",
    "Unlicense",
    "CC0-1.0",
    "MIT-0",
    "Unicode-3.0",
    "OFL-1.1",
    "CC-BY-4.0",
];

/// The manifest of a pack that [`verify_pack`](super::verify_pack) checked.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackManifest {
    /// The name of the pack.
    pub name: PackName,
    /// The version of the pack.
    pub version: String,
    /// The kind of the pack.
    pub kind: PackKind,
    /// The `key_id` of the signing key in the index.
    pub key_id: String,
    /// The Rust target triple of an executable pack. Other kinds have none.
    pub target: Option<String>,
    /// The files, in the order of the manifest.
    pub files: Vec<PackFileEntry>,
}

/// One file of a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackFileEntry {
    /// The relative path of the file in the pack, with `/` between parts.
    pub path: String,
    /// The offset of the first byte, from the start of the pack file.
    pub offset: u64,
    /// The size, in bytes.
    pub size: u64,
    /// The SHA-256 of the bytes.
    pub sha256: Sha256Digest,
    /// The SPDX licence expression.
    pub licence: String,
    /// The notice that the licence asks for. It can be empty.
    pub notice: String,
}

impl PackManifest {
    /// Returns the file with the path `path`.
    pub fn file(&self, path: &str) -> Option<&PackFileEntry> {
        self.files.iter().find(|file| file.path == path)
    }

    pub(super) fn parse(root: JsonValue<'_>) -> Result<PackManifest, PackError> {
        let invalid = PackError::InvalidManifest;
        let object = Object::new(root, "The manifest").map_err(invalid)?;
        let kind = object.str("kind").map_err(invalid)?;
        let files = object
            .array("files")
            .map_err(invalid)?
            .map(PackFileEntry::parse)
            .collect::<Result<_, _>>()?;
        Ok(PackManifest {
            name: PackName::new(object.str("name").map_err(invalid)?)?,
            version: object.str("version").map_err(invalid)?.to_owned(),
            kind: PackKind::parse(kind).ok_or_else(|| {
                invalid(format!(
                    "The kind {kind:?} is not data, wasm or executable."
                ))
            })?,
            key_id: object.str("key_id").map_err(invalid)?.to_owned(),
            target: object
                .optional_str("target")
                .map_err(invalid)?
                .map(str::to_owned),
            files,
        })
    }

    pub(super) fn to_json(&self) -> String {
        let mut fields = vec![
            ("name", Json::string(self.name.as_str())),
            ("version", Json::string(&self.version)),
            ("kind", Json::string(self.kind.as_str())),
            ("key_id", Json::string(&self.key_id)),
        ];
        if let Some(target) = &self.target {
            fields.push(("target", Json::string(target)));
        }
        let files = self.files.iter().map(PackFileEntry::to_json).collect();
        fields.push(("files", Json::Array(files)));
        let mut out = String::new();
        Json::Object(fields).write(&mut out);
        out
    }

    pub(super) fn check_metadata(&self) -> Result<(), PackError> {
        if self.version.is_empty() || self.key_id.is_empty() {
            return Err(PackError::InvalidManifest(
                "The version and the key_id must not be empty.".to_owned(),
            ));
        }
        match (self.kind, &self.target) {
            (PackKind::Executable, Some(target)) if is_target_triple(target) => {}
            (PackKind::Data | PackKind::Wasm, None) => {}
            _ => return Err(PackError::InvalidTarget(self.kind)),
        }
        for file in &self.files {
            if !is_safe_path(&file.path) {
                return Err(PackError::InvalidPath(file.path.clone()));
            }
            check_licence(self.kind, file)?;
        }
        match first_repeat(self.files.iter().map(|file| file.path.as_str()).collect()) {
            Some(path) => Err(PackError::InvalidManifest(weavon_ast::join_text!(
                "The path ",
                path,
                " occurs two times."
            ))),
            None => Ok(()),
        }
    }

    pub(super) fn check_files_cover_payload_once(
        &self,
        payload_start: u64,
        pack_len: u64,
    ) -> Result<(), PackError> {
        let mut ranges = Vec::with_capacity(self.files.len());
        for file in &self.files {
            let end = file
                .offset
                .checked_add(file.size)
                .filter(|&end| file.offset >= payload_start && end <= pack_len)
                .ok_or_else(|| PackError::FileOutOfRange(file.path.clone()))?;
            ranges.push((file.offset, end, file.path.as_str()));
        }
        ranges.sort_cold();
        let mut cursor = (payload_start, "");
        for (offset, end, path) in ranges {
            if offset < cursor.0 {
                return Err(PackError::OverlappingFiles {
                    first: cursor.1.to_owned(),
                    second: path.to_owned(),
                });
            }
            if offset > cursor.0 {
                return Err(PackError::InvalidManifest(format!(
                    "The bytes from offset {} to offset {offset} belong to no file.",
                    cursor.0
                )));
            }
            cursor = (end, path);
        }
        if cursor.0 == pack_len {
            Ok(())
        } else {
            Err(PackError::InvalidManifest(weavon_ast::join_text!(
                "The bytes from offset ",
                cursor.0,
                " to the end of the pack belong to no file."
            )))
        }
    }
}

impl PackFileEntry {
    pub(super) fn unplaced(path: String, licence: String, notice: String) -> Self {
        PackFileEntry {
            path,
            offset: 0,
            size: 0,
            sha256: Sha256Digest::from_bytes([0; 32]),
            licence,
            notice,
        }
    }

    fn parse(value: JsonValue<'_>) -> Result<PackFileEntry, PackError> {
        let invalid = PackError::InvalidManifest;
        let object = Object::new(value, "A file of the manifest").map_err(invalid)?;
        Ok(PackFileEntry {
            path: object.str("path").map_err(invalid)?.to_owned(),
            offset: object.u64("offset").map_err(invalid)?,
            size: object.u64("size").map_err(invalid)?,
            sha256: object.sha256("sha256").map_err(invalid)?,
            licence: object.str("licence").map_err(invalid)?.to_owned(),
            notice: object.str("notice").map_err(invalid)?.to_owned(),
        })
    }

    fn to_json(&self) -> Json {
        Json::Object(vec![
            ("path", Json::string(&self.path)),
            ("offset", Json::Number(self.offset)),
            ("size", Json::Number(self.size)),
            ("sha256", Json::String(self.sha256.to_string())),
            ("licence", Json::string(&self.licence)),
            ("notice", Json::string(&self.notice)),
        ])
    }
}

pub(super) fn is_safe_path(path: &str) -> bool {
    !path.chars().any(char::is_control) && path.split('/').all(is_safe_media_segment)
}

fn is_target_triple(target: &str) -> bool {
    let parts: Vec<&str> = target.split('-').collect();
    (3..=4).contains(&parts.len())
        && parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'))
        })
}

const MPL: &str = "MPL-2.0";

fn check_licence(kind: PackKind, file: &PackFileEntry) -> Result<(), PackError> {
    let permitted = |id: &str| match kind {
        PackKind::Data => PERMITTED_LICENCES.contains(&id),
        PackKind::Wasm => PERMITTED_LICENCES.contains(&id) || id == MPL,
        PackKind::Executable => true,
    };
    let ids = licence_ids(&file.licence, kind)
        .filter(|ids| ids.iter().all(|id| permitted(id)))
        .ok_or_else(|| PackError::LicenceRefused {
            path: file.path.clone(),
            licence: file.licence.clone(),
        })?;
    if kind == PackKind::Wasm && ids.contains(&MPL) && file.notice.trim().is_empty() {
        return Err(PackError::MissingNotice(file.path.clone()));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Operand,
    OperatorOrWith,
    Exception,
    Operator,
}

fn licence_ids(expression: &str, kind: PackKind) -> Option<Vec<&str>> {
    let mut ids = Vec::new();
    let mut next = Next::Operand;
    let mut depth = 0usize;
    for token in licence_tokens(expression) {
        next = match (next, token) {
            (Next::Operand, "(") => {
                depth += 1;
                Next::Operand
            }
            (Next::OperatorOrWith | Next::Operator, ")") if depth > 0 => {
                depth -= 1;
                Next::Operator
            }
            (Next::OperatorOrWith | Next::Operator, "AND" | "OR") => Next::Operand,
            (Next::OperatorOrWith, "WITH") if kind == PackKind::Executable => Next::Exception,
            (Next::Operand, id) if is_spdx_id(id) => {
                ids.push(id);
                Next::OperatorOrWith
            }
            (Next::Exception, id) if is_spdx_id(id) => Next::Operator,
            _ => return None,
        };
    }
    (matches!(next, Next::OperatorOrWith | Next::Operator) && depth == 0).then_some(ids)
}

fn licence_tokens(expression: &str) -> impl Iterator<Item = &str> {
    let bytes = expression.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let start = at;
        if matches!(bytes.get(at)?, b'(' | b')') {
            at += 1;
        } else {
            while bytes
                .get(at)
                .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'(' | b')'))
            {
                at += 1;
            }
        }
        expression.get(start..at)
    })
}

fn is_spdx_id(token: &str) -> bool {
    let id = token.strip_suffix('+').unwrap_or(token);
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        && !["AND", "OR", "WITH", "NONE", "NOASSERTION"]
            .iter()
            .any(|word| id.eq_ignore_ascii_case(word))
}

#[cfg(test)]
mod tests {
    use super::{PackFileEntry, check_licence, is_safe_path};
    use crate::pack::{PackError, PackKind, PackName};

    #[test]
    fn a_pack_name_is_never_a_windows_device_name() {
        for device in ["con", "nul", "aux", "prn", "com1", "lpt9"] {
            assert!(
                matches!(PackName::new(device), Err(PackError::InvalidName(_))),
                "{device}"
            );
        }
        for name in ["console", "com10", "nul-fonts", "lpt"] {
            PackName::new(name).unwrap();
        }
    }

    #[test]
    fn a_licence_expression_names_only_the_licences_of_its_kind() {
        let refused = |kind: PackKind, licence: &str, notice: &str| {
            let file =
                PackFileEntry::unplaced("a".to_owned(), licence.to_owned(), notice.to_owned());
            check_licence(kind, &file).err()
        };
        for good in [
            "MIT",
            "MIT OR Apache-2.0",
            "(MIT OR Apache-2.0) AND OFL-1.1",
            "CC0-1.0 AND (Zlib)",
        ] {
            for kind in [PackKind::Data, PackKind::Wasm, PackKind::Executable] {
                assert!(refused(kind, good, "").is_none(), "{kind:?} {good}");
            }
        }
        for bad in [
            "",
            "GPL-3.0-only",
            "AGPL-3.0-or-later",
            "LGPL-2.1-only",
            "MPL-2.0",
            "MIT OR GPL-2.0-only",
            "Apache-2.0 WITH LLVM-exception",
            "Apache-2.0+",
            "LicenseRef-Proprietary",
            "mit",
            "MIT AND",
            "OR MIT",
            "(MIT",
            "MIT)",
            "()",
        ] {
            assert!(
                matches!(
                    refused(PackKind::Data, bad, "n"),
                    Some(PackError::LicenceRefused { .. })
                ),
                "{bad}"
            );
        }
        assert!(refused(PackKind::Wasm, "MPL-2.0 OR MIT", "The MPL-2.0 notice").is_none());
        assert!(matches!(
            refused(PackKind::Wasm, "MPL-2.0", " "),
            Some(PackError::MissingNotice(_))
        ));
        for good in [
            "Apache-2.0+",
            "Apache-2.0 WITH LLVM-exception",
            "LicenseRef-Vendor",
            "GPL-3.0-only",
        ] {
            assert!(refused(PackKind::Executable, good, "").is_none(), "{good}");
        }
        for bad in [
            "",
            "NONE",
            "NoAssertion",
            "MIT WITH",
            "WITH MIT",
            "MIT WITH A WITH B",
            "(MIT) WITH A",
            "MIT/BSD",
            "MIT and BSD",
        ] {
            assert!(refused(PackKind::Executable, bad, "").is_some(), "{bad}");
        }
    }

    #[test]
    fn a_path_is_relative_with_no_dot_parts() {
        for good in [
            "a",
            "fonts/a.ttf",
            "a/b/c.d",
            "..a/b",
            "a/console.txt",
            "com10",
        ] {
            assert!(is_safe_path(good), "{good}");
        }
        for bad in [
            "",
            "/abs",
            "a/",
            "a//b",
            "../a",
            "a/../b",
            "./a",
            "a/.",
            "a\\b",
            "C:a",
            "a\0b",
            "a\nb",
            "a\u{85}b",
            "CON",
            "a/nul.txt",
            "aux/b",
            "a/b.",
            "a/b ",
            "..a/b..",
            "lpt9.ttf",
        ] {
            assert!(!is_safe_path(bad), "{bad:?}");
        }
    }
}
