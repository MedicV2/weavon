//! Exact Unicode scalar coverage of the pinned optional font packs.
//!
//! Each table encodes sorted, inclusive `(start, end)` ranges from the pinned
//! font `cmap` tables in `weavon_data::fonts::FONT_PACKS` as unsigned LEB128
//! `(start - prev_end, end - start)` deltas. `W_PDF_GLYPH_MISSING` checks this
//! table before suggesting `weavon setup --fonts <pack>`, so a pack is never
//! recommended for a code point it cannot supply.

use crate::cold_tables;

/// Returns `true` when the pinned font pack `pack` (`"cjk"`, `"arabic"`, or
/// `"math"`) maps `c` to a non-zero glyph.
pub(super) fn covers(pack: &str, c: char) -> bool {
    let range = weavon_ast::match_name! { pack,
        "cjk" => cold_tables::CJK,
        "arabic" => cold_tables::ARABIC,
        "math" => cold_tables::MATH,
        _ => return false,
    };
    contains(cold_tables::bytes(range), c as u32)
}

fn contains(table: &[u8], target: u32) -> bool {
    let mut i = 0usize;
    let mut prev = 0u32;
    while i < table.len() {
        let Some(gap) = read_varint(table, &mut i) else {
            return false;
        };
        let Some(span) = read_varint(table, &mut i) else {
            return false;
        };
        let start = prev.saturating_add(gap);
        let end = start.saturating_add(span);
        if target < start {
            return false;
        }
        if target <= end {
            return true;
        }
        prev = end;
    }
    false
}

fn read_varint(table: &[u8], index: &mut usize) -> Option<u32> {
    let mut value = 0u32;
    let mut shift = 0u32;
    while *index < table.len() && shift < 32 {
        let byte = table[*index];
        *index += 1;
        value |= u32::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
    }
    None
}
