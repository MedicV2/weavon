//! The Lua sources of the crate. `build.rs` packs them into one solid BWT
//! stream; the crate decompresses the bundle once when a Lua state first needs it.

use std::sync::OnceLock;
use weavon_ast::slicing::SliceExt as _;

static STREAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/chunks.bwt"));

const CHUNK_COUNT: usize = 10;

struct Bundle {
    raw: Vec<u8>,
    ranges: [(usize, usize); CHUNK_COUNT],
}

fn bundle() -> &'static Bundle {
    static BUNDLE: OnceLock<Bundle> = OnceLock::new();
    BUNDLE.get_or_init(|| {
        let raw = weavon_core::decompress_bwt(STREAM).unwrap_or_default();
        let mut ranges = [(0, 0); CHUNK_COUNT];
        let mut pos = 0usize;
        for slot in &mut ranges {
            let Some(len_bytes) = raw.get(pos..pos + 4) else {
                break;
            };
            let len = u32::from_le_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]])
                as usize;
            let start = pos + 4;
            let end = start.saturating_add(len).min(raw.len());
            *slot = (start, end);
            pos = end;
        }
        Bundle { raw, ranges }
    })
}

fn chunk_at(index: usize) -> &'static str {
    let b = bundle();
    let (start, end) = b.ranges[index];
    b.raw
        .get(start..end)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or_default()
}

/// The Lua part of the module `pandoc` (`src/prelude.lua`).
pub(crate) fn prelude() -> &'static str {
    chunk_at(0)
}

/// The documentation tables of the module (`src/docs.lua`).
pub(crate) fn docs() -> &'static str {
    chunk_at(1)
}

/// The module `pandoc.cli` (`src/cli.lua`).
pub(crate) fn cli() -> &'static str {
    chunk_at(2)
}

/// The module `re` of LPeg 1.1.0 (`lpeg-1.1.0/re.lua`).
pub(crate) fn re() -> &'static str {
    chunk_at(3)
}

/// The sandboxed `io`, `os`, and `package` libraries (`src/sandbox.lua`).
pub(crate) fn sandbox() -> &'static str {
    chunk_at(4)
}

/// The restricted-mode Lua setup (`src/restrict.lua`).
pub(crate) fn restrict() -> &'static str {
    chunk_at(5)
}

/// The `PANDOC_STATE` `__index` helper (`src/state_index.lua`).
pub(crate) fn state_index() -> &'static str {
    chunk_at(6)
}

pub(crate) fn pool_control() -> &'static str {
    chunk_at(8)
}

/// Only the Rust functions retain access to the original loaders.
pub(crate) fn guard_wrappers() -> &'static str {
    chunk_at(9)
}

/// Splits `meta_tables.txt` on `---` separator lines, tolerating both LF and
/// CRLF line endings without allocating.
fn split_meta_table_part(text: &str, index: usize) -> &str {
    let bytes = text.as_bytes();
    let mut current = 0usize;
    let mut start = 0usize;
    let mut pos = 0usize;
    while pos <= bytes.len() {
        let line_end = bytes
            .at(pos..)
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |off| pos + off);
        let trimmed_end = if line_end > pos && bytes.copy_at(line_end - 1) == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        if text.at(pos..trimmed_end) == "---" {
            if current == index {
                return text.at(start..pos).trim_end_matches(['\r', '\n']);
            }
            current += 1;
            start = (line_end + 1).min(bytes.len());
        }
        if line_end == bytes.len() {
            break;
        }
        pos = line_end + 1;
    }
    if current == index {
        text.at(start..).trim_end_matches(['\r', '\n'])
    } else {
        ""
    }
}

fn meta_table_part(index: usize) -> &'static str {
    split_meta_table_part(chunk_at(7), index)
}

/// Packed `Object` type specs table.
pub(crate) fn type_specs() -> &'static str {
    meta_table_part(0)
}

/// Space-separated Pandoc constructor names.
pub(crate) fn constructors() -> &'static str {
    meta_table_part(1)
}

/// Space-separated Pandoc string constant names.
pub(crate) fn constants() -> &'static str {
    meta_table_part(2)
}

/// Space-separated `PANDOC_STATE` field names.
pub(crate) fn state_keys() -> &'static str {
    meta_table_part(3)
}

/// Space-separated filter lookup order names.
pub(crate) fn lookup_order() -> &'static str {
    meta_table_part(4)
}

/// Pipe-separated `pandoc.readers` keys.
pub(crate) fn reader_names() -> &'static str {
    meta_table_part(5)
}

/// Pipe-separated `pandoc.writers` keys.
pub(crate) fn writer_names() -> &'static str {
    meta_table_part(6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_helpers_keep_their_source_and_line_numbers() {
        assert_eq!(
            pool_control(),
            include_str!("pool_control.lua").replace("\r\n", "\n")
        );
        assert_eq!(
            guard_wrappers(),
            include_str!("guard_wrappers.lua").replace("\r\n", "\n")
        );
    }

    #[test]
    fn each_chunk_decompresses_to_its_source() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let chunks = [
            ("src/prelude.lua", prelude()),
            ("src/docs.lua", docs()),
            ("src/cli.lua", cli()),
            ("lpeg-1.1.0/re.lua", re()),
            ("src/sandbox.lua", sandbox()),
            ("src/restrict.lua", restrict()),
            ("src/state_index.lua", state_index()),
        ];
        for (path, chunk) in chunks {
            let source = std::fs::read_to_string(root.join(path)).unwrap_or_default();
            assert!(!source.is_empty(), "{path}");
            assert!(!chunk.is_empty(), "{path}");
            assert!(!chunk.contains('\r'), "{path} must normalize CRLF");
            assert!(chunk.len() <= source.len(), "{path}");
            assert_eq!(
                chunk.bytes().filter(|&b| b == b'\n').count(),
                source.bytes().filter(|&b| b == b'\n').count(),
                "{path} line count"
            );
        }
    }

    #[test]
    fn meta_tables_parse_all_seven_sections_with_crlf() {
        let embedded = [
            type_specs(),
            constructors(),
            constants(),
            state_keys(),
            lookup_order(),
            reader_names(),
            writer_names(),
        ];
        for (i, part) in embedded.iter().enumerate() {
            assert!(!part.is_empty(), "embedded section {i} must not be empty");
            assert!(
                !part.contains('\r'),
                "embedded section {i} must not contain CR"
            );
        }
        assert_eq!(meta_table_part(7), "");

        let raw_lf = chunk_at(7);
        let crlf = raw_lf.replace('\n', "\r\n");
        let parsed: Vec<&str> = (0..7).map(|i| split_meta_table_part(&crlf, i)).collect();
        assert_eq!(
            parsed[0].lines().collect::<Vec<_>>(),
            embedded[0].lines().collect::<Vec<_>>(),
            "type_specs lines must match under CRLF"
        );
        for i in 1..7 {
            assert_eq!(parsed[i], embedded[i], "section {i} mismatch under CRLF");
            assert!(
                !parsed[i].contains('\r'),
                "section {i} must not leak trailing CR under CRLF"
            );
        }
        assert_eq!(split_meta_table_part(&crlf, 7), "");
    }
}
