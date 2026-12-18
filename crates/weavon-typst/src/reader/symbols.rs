//! Typst symbol and emoji names from typst/codex v0.1.1 (Apache-2.0).
//! Source data: `src/modules/sym.txt` and `src/modules/emoji.txt`.
//! The entries use the first variant when the source has no default.

use std::sync::OnceLock;
use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;

/// Finds a symbol by its Typst path.
pub(super) fn lookup(path: &str) -> Option<&'static str> {
    let mut parts = path.splitn(3, '.');
    let module = parts.next()?;
    let name = parts.next()?;
    let table = table();
    let Some(modifiers) = parts.next() else {
        return table.exact(path);
    };
    let mut requested: Vec<_> = modifiers.split('.').collect();
    if requested.iter().any(|modifier| modifier.is_empty()) {
        return None;
    }
    requested.sort_cold();
    let key = weavon_data::concat5(module, ".", name, ".", &(requested.join(".")));
    if let Some(symbol) = table.exact(&key) {
        return Some(symbol);
    }
    let before = requested.len();
    requested.dedup();
    if requested.len() != before {
        let dedup_key = weavon_data::concat5(module, ".", name, ".", &(requested.join(".")));
        if let Some(symbol) = table.exact(&dedup_key) {
            return Some(symbol);
        }
    }
    table.resolve_modifiers(module, name, &requested)
}

/// Start and end byte offsets in the packed text.
type Span = (u16, u16);

static BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/symbols.zlib"));

#[derive(Default)]
struct Table {
    text: String,
    rows: Vec<(Span, Span)>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| Table::load().unwrap_or_default())
}

impl Table {
    fn load() -> Option<Self> {
        let bytes = weavon_data::inflate_zlib(BLOB).ok()?;
        let count = usize::from(u16::from_le_bytes(*bytes.first_chunk::<2>()?));
        let mut pos = 2usize;
        let mut text = String::new();
        let mut name_spans = Vec::with_capacity(count);
        let mut prev_start = 0usize;
        for _ in 0..count {
            let lcp = usize::from(*bytes.get(pos)?);
            pos += 1;
            let nul = bytes.get(pos..)?.iter().position(|&b| b == 0)?;
            let suffix = std::str::from_utf8(bytes.get(pos..pos + nul)?).ok()?;
            pos += nul + 1;
            let start = text.len();
            if lcp > 0 {
                let prefix_end = prev_start + lcp;
                let prefix = text.get(prev_start..prefix_end)?.to_owned();
                text.push_str(&prefix);
            }
            text.push_str(suffix);
            let end = text.len();
            prev_start = start;
            name_spans.push((u16::try_from(start).ok()?, u16::try_from(end).ok()?));
        }
        let cp_lens = bytes.get(pos..pos + count)?;
        pos += count;
        let mut rows = Vec::with_capacity(count);
        let mut prev_cp = 0i64;
        for (name_span, &cp_len) in name_spans.into_iter().zip(cp_lens) {
            let val_start = text.len();
            for _ in 0..cp_len {
                let mut v = 0u32;
                let mut shift = 0u32;
                loop {
                    let b = *bytes.get(pos)?;
                    pos += 1;
                    v |= u32::from(b & 0x7F) << shift;
                    if b < 128 {
                        break;
                    }
                    shift += 7;
                }
                let delta = (i64::from(v) >> 1) ^ -(i64::from(v) & 1);
                prev_cp += delta;
                text.push(char::from_u32(u32::try_from(prev_cp).ok()?)?);
            }
            let val_end = text.len();
            rows.push((
                name_span,
                (u16::try_from(val_start).ok()?, u16::try_from(val_end).ok()?),
            ));
        }
        Some(Self { text, rows })
    }

    fn text(&self, (start, end): Span) -> &str {
        self.text
            .get(usize::from(start)..usize::from(end))
            .unwrap_or_default()
    }

    fn exact(&self, key: &str) -> Option<&str> {
        let index = self
            .rows
            .binary_search_by(|&(name, _)| self.text(name).cmp(key))
            .ok()?;
        self.rows.get(index).map(|&(_, symbol)| self.text(symbol))
    }

    fn resolve_modifiers(&self, module: &str, name: &str, requested: &[&str]) -> Option<&str> {
        let base = weavon_data::concat3(module, ".", name);
        let prefix = weavon_data::concat2(&base, ".");
        let start = self
            .rows
            .partition_point(|&(row_name, _)| self.text(row_name) < prefix.as_str());
        let variants_end = self
            .rows
            .at(start..)
            .partition_point(|&(row_name, _)| self.text(row_name).starts_with(prefix.as_str()))
            + start;
        let variants = self.rows.at(start..variants_end);
        if variants.is_empty() {
            return None;
        }
        let default_mods: Vec<&str> = self
            .exact(&base)
            .and_then(|base_sym| {
                variants
                    .iter()
                    .filter(|&&(_, sym)| self.text(sym) == base_sym)
                    .filter_map(|&(row_name, _)| {
                        self.text(row_name)
                            .strip_prefix(prefix.as_str())
                            .map(|suffix| suffix.split('.').collect::<Vec<_>>())
                    })
                    .min_by_key(Vec::len)
            })
            .unwrap_or_default();

        let mut best: Option<((usize, usize), &str)> = None;
        for &(row_name, sym) in variants {
            let Some(suffix) = self.text(row_name).strip_prefix(prefix.as_str()) else {
                continue;
            };
            if !requested
                .iter()
                .all(|req| suffix.split('.').any(|m| m == *req))
            {
                continue;
            }
            let mut total = 0usize;
            let mut extra_non_default = 0usize;
            for m in suffix.split('.') {
                total += 1;
                if !requested.contains(&m) && !default_mods.contains(&m) {
                    extra_non_default += 1;
                }
            }
            let score = (extra_non_default, total);
            if best.is_none_or(|(best_score, _)| score < best_score) {
                best = Some((score, self.text(sym)));
            }
        }
        best.map(|(_, sym)| sym)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> impl Iterator<Item = (&'static str, &'static str)> {
        let table = table();
        table
            .rows
            .iter()
            .map(move |&(name, symbol)| (table.text(name), table.text(symbol)))
    }

    /// FNV-1a 64 over each field of each row, with 0xFF after each field.
    fn fingerprint() -> u64 {
        let mut value: u64 = 0xcbf2_9ce4_8422_2325;
        for field in entries().flat_map(|(name, symbol)| [name, symbol]) {
            for byte in field.bytes().chain([0xFF]) {
                value = (value ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        value
    }

    // The fingerprint of the `[(&str, &str)]` table before it was packed.
    #[test]
    fn each_name_gives_its_symbol() {
        let table = table();
        for &(name, symbol) in &table.rows {
            for (start, end) in [name, symbol] {
                assert!(
                    table
                        .text
                        .get(usize::from(start)..usize::from(end))
                        .is_some()
                );
            }
        }
        assert!(entries().zip(entries().skip(1)).all(|(a, b)| a.0 < b.0));
        assert_eq!(table.rows.len(), 2457);
        assert_eq!(fingerprint(), 0x45EB_0433_721D_F260);
        for (name, symbol) in entries() {
            assert_eq!(lookup(name), Some(symbol), "{name}");
            assert_eq!(lookup(&format!("{name}\0")), None);
        }
        assert_eq!(lookup("sym.arrow.r.long"), lookup("sym.arrow.long.r"));
        assert_eq!(lookup("sym"), None);
        assert_eq!(lookup(""), None);
    }

    #[test]
    fn modifier_subset_and_default_variant_lookup() {
        assert_eq!(lookup("sym.arrow.long"), Some("⟶"));
        assert_eq!(lookup("sym.arrow.double.long"), Some("⟹"));
        assert_eq!(lookup("sym.arrow.bar"), Some("↦"));
        assert_eq!(lookup("sym.arrow.bar.long"), Some("⟼"));
        assert_eq!(lookup("sym.arrow.hook"), Some("↪"));
        assert_eq!(lookup("sym.arrow.double"), Some("⇒"));
        assert_eq!(lookup("sym.arrow.twohead"), Some("↠"));
        assert_eq!(lookup("sym.arrow.tail"), Some("↣"));
        assert_eq!(lookup("sym.arrow.dashed"), Some("⇢"));
        assert_eq!(lookup("sym.arrow.dotted"), Some("⤑"));
        assert_eq!(lookup("sym.arrow.wave"), Some("↝"));
        assert_eq!(lookup("sym.arrow.squiggly"), Some("⇝"));
        assert_eq!(lookup("sym.arrow.stroked"), Some("⇨"));
        assert_eq!(lookup("sym.arrow.long.long"), Some("⟶"));
        assert_eq!(lookup("sym.triangle.stroked"), Some("△"));
        assert_eq!(lookup("sym.triangle.filled"), Some("▲"));
        assert_eq!(lookup("sym.triangle.small"), Some("▵"));
        assert_eq!(lookup("sym.square.big"), Some("⬜"));
        assert_eq!(lookup("sym.circle.big"), Some("◯"));
        assert_eq!(lookup("emoji.handholding.woman.woman"), Some("👭"));
        assert_eq!(lookup("sym.arrow.bogus"), None);
        assert_eq!(lookup("sym.arrow.long.bogus"), None);
    }
}
