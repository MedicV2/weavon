//! OOXML `numbering.xml` parsing for bullet, task, and ordered lists.

use std::cell::RefCell;
use std::collections::HashMap;
use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

use weavon_archive::xml::{XmlBudget, XmlParseError};
use weavon_ast::{ListNumberDelim, ListNumberStyle, Text};

use crate::ns::DocxNs;
use crate::symbol::decode_symbol;
use crate::xml::{
    CompactDoc, ElemRef, FULL_PARSE_COST_PER_BYTE, MAX_INDEX, decode_owned_utf8,
    first_invalid_xml_char, load_u64_slice, prolog_has_doctype,
};

mod bodies;
mod lazy;
mod scan;

use self::bodies::{parse_abstract_num_body, parse_num_body, parse_overrides_slice};
use self::lazy::try_parse_lazy;
use self::scan::{
    consume_close_tag, parse_ascii_i64, parse_ascii_u32, read_tag_name, scan_single_w_attr,
    scan_tag_attrs, skip_balanced_element, skip_ws,
};

/// Maximum dense lookup table size for numeric `w:numId` values before falling back to a map.
const MAX_DENSE_NUM_IDS: usize = 16_384;

/// Definition of a single numbering level (`w:lvl`).
#[derive(Debug, Clone)]
pub(crate) struct LevelDef {
    /// Starting number (`w:start/@w:val`, default `1`).
    pub start: i64,
    /// Number format (`w:numFmt/@w:val`, e.g. `bullet`, `decimal`, `lowerRoman`).
    pub num_fmt: Option<Text>,
    /// Level format text (`w:lvlText/@w:val`, e.g. `%1.`, `(%1)`, `%1)`).
    pub lvl_text: Text,
    /// Optional font on the level marker (`w:rPr/w:rFonts`).
    pub font: Option<Text>,
    /// Optional paragraph style linked to this level (`w:pStyle/@w:val`).
    pub p_style: Option<Text>,
    /// Left indent of the level (`w:pPr/w:ind/@w:left`), in twips.
    pub indent: Option<i64>,
}

/// Concrete list marker kind resolved from `numbering.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListKind {
    /// Unordered bullet list (with optional task-list checkbox prefix `☐` / `☒`).
    Bullet {
        /// Optional task-list checkbox string (`☐` or `☒`).
        checkbox: Option<&'static str>,
    },
    /// Ordered list with `(start, style, delim)`.
    Ordered {
        /// Starting number.
        start: i64,
        /// Numbering style.
        style: ListNumberStyle,
        /// Delimiter style.
        delim: ListNumberDelim,
    },
}

/// Complete list-level info resolved in a single lookup.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResolvedListItem<'a> {
    pub kind: ListKind,
    pub abstract_id: &'a str,
    pub indent: Option<i64>,
    pub has_start_override: bool,
}

#[derive(Debug, Clone)]
struct NumOverride {
    start_override: Option<i64>,
    lvl_override: Option<LevelDef>,
}

#[derive(Debug, Clone)]
struct NumDef {
    abstract_num_id: Text,
    overrides: Vec<(i64, NumOverride)>,
}

impl NumDef {
    #[inline]
    fn get_override(&self, ilvl: i64) -> Option<&NumOverride> {
        self.overrides
            .iter()
            .find_map(|(k, v)| (*k == ilvl).then_some(v))
    }
}

#[derive(Debug, Clone, Default)]
struct EagerNumbering {
    abstract_nums: HashMap<Text, Vec<(i64, LevelDef)>>,
    nums: HashMap<Text, NumDef>,
    style_to_num: HashMap<Text, (Text, i64)>,
}

const NO_FAST_START_OV: i32 = i32::MIN;

#[derive(Debug, Clone, Copy)]
struct NumIndexEntry {
    abs_start: u32,
    abs_end: u32,
    ov_start: u32,
    ov_end: u32,
    fast_starts: [i32; 2],
    simple_overrides: bool,
}

impl NumIndexEntry {
    const EMPTY: Self = Self {
        abs_start: u32::MAX,
        abs_end: 0,
        ov_start: 0,
        ov_end: 0,
        fast_starts: [NO_FAST_START_OV; 2],
        simple_overrides: false,
    };

    #[inline(always)]
    fn is_present(self) -> bool {
        self.abs_start != u32::MAX
    }
}

#[derive(Debug, Clone, Default)]
struct ParsedOverrides {
    start_0_8: [Option<i64>; 9],
    has_lvl_mask: u16,
    extra: Vec<(i64, NumOverride)>,
}

impl ParsedOverrides {
    #[inline]
    fn start_override(&self, ilvl: i64) -> Option<i64> {
        if (0..=8).contains(&ilvl) {
            self.start_0_8.copy_at(ilvl as usize)
        } else {
            self.extra
                .iter()
                .find_map(|(k, v)| (*k == ilvl).then_some(v.start_override))
                .flatten()
        }
    }

    #[inline]
    fn lvl_override(&self, ilvl: i64) -> Option<&LevelDef> {
        if (0..=8).contains(&ilvl) && (self.has_lvl_mask & (1u16 << ilvl)) == 0 {
            return None;
        }
        self.extra
            .iter()
            .find_map(|(k, v)| (*k == ilvl).then_some(v.lvl_override.as_ref()))
            .flatten()
    }

    fn insert(&mut self, ilvl: i64, start_override: Option<i64>, lvl_override: Option<LevelDef>) {
        if (0..=8).contains(&ilvl) {
            let idx = ilvl as usize;
            *self.start_0_8.at_mut(idx) = start_override;
            let bit = 1u16 << idx;
            if let Some(lvl) = lvl_override {
                self.has_lvl_mask |= bit;
                let entry = NumOverride {
                    start_override,
                    lvl_override: Some(lvl),
                };
                if let Some((_, existing)) = self.extra.iter_mut().find(|(k, _)| *k == ilvl) {
                    *existing = entry;
                } else {
                    self.extra.push((ilvl, entry));
                }
            } else if (self.has_lvl_mask & bit) != 0 {
                self.has_lvl_mask &= !bit;
                if let Some(pos) = self.extra.iter().position(|(k, _)| *k == ilvl) {
                    self.extra.swap_remove(pos);
                }
            }
        } else {
            let entry = NumOverride {
                start_override,
                lvl_override,
            };
            if let Some((_, existing)) = self.extra.iter_mut().find(|(k, _)| *k == ilvl) {
                *existing = entry;
            } else {
                self.extra.push((ilvl, entry));
            }
        }
    }
}

#[derive(Debug, Default)]
struct LazyOverrideCache {
    dense_slots: Vec<u32>,
    sparse_slots: HashMap<u32, u32>,
    parsed: Vec<ParsedOverrides>,
}

#[derive(Debug)]
struct LazyNumbering {
    source: String,
    abstract_nums: HashMap<Text, Vec<(i64, LevelDef)>>,
    dense_base: u32,
    dense_nums: Vec<NumIndexEntry>,
    sparse_nums: HashMap<Text, NumIndexEntry>,
    style_to_num: HashMap<Text, (Text, i64)>,
    cache: RefCell<LazyOverrideCache>,
}

impl LazyNumbering {
    #[inline]
    fn lookup_entry(&self, num_id: &str) -> Option<(Option<usize>, NumIndexEntry)> {
        if !self.dense_nums.is_empty()
            && let Some(id) = parse_ascii_u32(num_id)
            && id >= self.dense_base
        {
            let idx = (id - self.dense_base) as usize;
            if let Some(&entry) = self.dense_nums.get(idx)
                && entry.is_present()
            {
                return Some((Some(idx), entry));
            }
        }
        self.sparse_nums.get(num_id).copied().map(|e| (None, e))
    }

    fn resolve_full(&self, num_id: &str, ilvl: i64) -> Option<ResolvedListItem<'_>> {
        if num_id.len() == 1 && num_id.as_bytes()[0] == b'0' {
            return None;
        }
        let (dense_idx, entry) = self.lookup_entry(num_id)?;
        let abs_id = self
            .source
            .at(entry.abs_start as usize..entry.abs_end as usize);
        let abs_levels = self.abstract_nums.get(abs_id)?;
        if (ilvl == 0 || ilvl == 1) && entry.simple_overrides {
            let lvl = find_abs_level(abs_levels, ilvl)?;
            let raw = entry.fast_starts[ilvl as usize];
            let start_ov = (raw != NO_FAST_START_OV).then_some(i64::from(raw));
            let start = start_ov.unwrap_or(lvl.start);
            let kind = resolve_level_kind(lvl, start)?;
            return Some(ResolvedListItem {
                kind,
                abstract_id: abs_id,
                indent: lvl.indent,
                has_start_override: start_ov.is_some(),
            });
        }
        let mut cache = self.cache.write_ref();
        let ov_slot = if entry.ov_start < entry.ov_end {
            Some(self.ensure_overrides_cached(&mut cache, dense_idx, entry))
        } else {
            None
        };
        let ov = ov_slot.map(|idx| cache.parsed.at(idx));
        let start_ov = ov.and_then(|o| o.start_override(ilvl));
        let lvl = ov
            .and_then(|o| o.lvl_override(ilvl))
            .or_else(|| find_abs_level(abs_levels, ilvl))?;
        let start = start_ov.unwrap_or(lvl.start);
        let kind = resolve_level_kind(lvl, start)?;
        Some(ResolvedListItem {
            kind,
            abstract_id: abs_id,
            indent: lvl.indent,
            has_start_override: start_ov.is_some(),
        })
    }

    fn ensure_overrides_cached(
        &self,
        cache: &mut LazyOverrideCache,
        dense_idx: Option<usize>,
        entry: NumIndexEntry,
    ) -> usize {
        if let Some(idx) = dense_idx {
            if cache.dense_slots.is_empty() {
                cache.dense_slots.resize(self.dense_nums.len(), u32::MAX);
            }
            let existing = cache.dense_slots.copy_at(idx);
            if existing != u32::MAX {
                existing as usize
            } else {
                let parsed = parse_overrides_slice(
                    self.source
                        .at(entry.ov_start as usize..entry.ov_end as usize),
                );
                let pos = cache.parsed.len() as u32;
                cache.parsed.push(parsed);
                *cache.dense_slots.at_mut(idx) = pos;
                pos as usize
            }
        } else if let Some(&existing) = cache.sparse_slots.get(&entry.ov_start) {
            existing as usize
        } else {
            let parsed = parse_overrides_slice(
                self.source
                    .at(entry.ov_start as usize..entry.ov_end as usize),
            );
            let pos = cache.parsed.len() as u32;
            cache.parsed.push(parsed);
            cache.sparse_slots.insert(entry.ov_start, pos);
            pos as usize
        }
    }

    #[cfg(test)]
    fn abstract_id(&self, num_id: &str) -> Option<&str> {
        let (_, entry) = self.lookup_entry(num_id)?;
        Some(&self.source[entry.abs_start as usize..entry.abs_end as usize])
    }

    #[cfg(test)]
    fn indent(&self, num_id: &str, ilvl: i64) -> Option<i64> {
        if num_id.len() == 1 && num_id.as_bytes()[0] == b'0' {
            return None;
        }
        let (dense_idx, entry) = self.lookup_entry(num_id)?;
        let abs_id = &self.source[entry.abs_start as usize..entry.abs_end as usize];
        let abs_levels = self.abstract_nums.get(abs_id)?;
        let mut cache = self.cache.borrow_mut();
        if entry.ov_start < entry.ov_end {
            let slot = self.ensure_overrides_cached(&mut cache, dense_idx, entry);
            if let Some(lvl) = cache.parsed[slot].lvl_override(ilvl) {
                return lvl.indent;
            }
        }
        find_abs_level(abs_levels, ilvl)?.indent
    }

    #[cfg(test)]
    fn has_start_override(&self, num_id: &str, ilvl: i64) -> bool {
        let Some((dense_idx, entry)) = self.lookup_entry(num_id) else {
            return false;
        };
        if (ilvl == 0 || ilvl == 1) && entry.simple_overrides {
            return entry.fast_starts[ilvl as usize] != NO_FAST_START_OV;
        }
        if entry.ov_start >= entry.ov_end {
            return false;
        }
        let mut cache = self.cache.borrow_mut();
        let slot = self.ensure_overrides_cached(&mut cache, dense_idx, entry);
        cache.parsed[slot].start_override(ilvl).is_some()
    }
}

#[derive(Debug, Default)]
enum NumberingInner {
    #[default]
    Empty,
    Eager(EagerNumbering),
    Lazy(Box<LazyNumbering>),
}

/// Parsed `word/numbering.xml` definitions.
#[derive(Debug, Default)]
pub(crate) struct Numbering {
    inner: NumberingInner,
}

impl Numbering {
    /// Parses `word/numbering.xml` directly from UTF-8 XML bytes using a lazy
    /// byte-range index for `<w:num>` entries, falling back to full DOM parsing
    /// for DTDs, entities, tight budgets, or non-standard namespace prefixes.
    pub(crate) fn parse_bytes(bytes: Vec<u8>, limits: &XmlBudget) -> Result<Self, XmlParseError> {
        let (source, start_offset) = decode_owned_utf8(bytes)?;
        let content = source.at(start_offset..);
        let fast = source.len() <= MAX_INDEX
            && first_invalid_xml_char(content).is_none()
            && !prolog_has_doctype(content)
            && content.len() <= limits.limits.max_attr_bytes
            && content.len().saturating_mul(FULL_PARSE_COST_PER_BYTE) <= limits.remaining();
        let source = if fast {
            let size = source.len();
            match try_parse_lazy(source, start_offset, limits) {
                Ok(inner) => {
                    limits.commit(size);
                    return Ok(Self { inner });
                }
                Err(source) => source,
            }
        } else {
            source
        };
        CompactDoc::parse_owned(source, start_offset, limits).map(|doc| Self::parse(&doc))
    }

    /// Parses `numbering.xml` from an already-parsed [`CompactDoc`].
    pub(crate) fn parse(doc: &CompactDoc) -> Self {
        let ns = DocxNs::from_doc(doc);
        let root = doc.root();
        let mut out = EagerNumbering::default();

        for abs in ns.w_children(root, "abstractNum") {
            let Some(abs_id) = ns.w_attr(abs, "abstractNumId") else {
                continue;
            };
            let mut levels: Vec<(i64, LevelDef)> = Vec::new();
            for lvl in ns.w_children(abs, "lvl") {
                if let Some((ilvl, def)) = parse_lvl(lvl, &ns) {
                    if let Some((_, existing)) = levels.iter_mut().find(|(k, _)| *k == ilvl) {
                        *existing = def;
                    } else {
                        levels.push((ilvl, def));
                    }
                }
            }
            out.abstract_nums.insert(text_from(abs_id), levels);
        }

        for num in ns.w_children(root, "num") {
            let Some(num_id) = ns.w_attr(num, "numId") else {
                continue;
            };
            let mut abs_id: Option<&str> = None;
            let mut overrides: Vec<(i64, NumOverride)> = Vec::new();
            for child in num.elements() {
                if !ns.in_w(child) {
                    continue;
                }
                match child.local() {
                    "abstractNumId" if abs_id.is_none() => {
                        abs_id = ns.w_attr(child, "val");
                    }
                    "lvlOverride" => {
                        let Some(ilvl) =
                            ns.w_attr(child, "ilvl").and_then(|s| s.parse::<i64>().ok())
                        else {
                            continue;
                        };
                        let mut start_override = None;
                        let mut lvl_override = None;
                        for oc in child.elements() {
                            if !ns.in_w(oc) {
                                continue;
                            }
                            match oc.local() {
                                "startOverride" if start_override.is_none() => {
                                    start_override =
                                        ns.w_attr(oc, "val").and_then(|s| s.parse::<i64>().ok());
                                }
                                "lvl" if lvl_override.is_none() => {
                                    lvl_override = parse_lvl(oc, &ns).map(|(_, d)| d);
                                }
                                _ => {}
                            }
                        }
                        let entry = NumOverride {
                            start_override,
                            lvl_override,
                        };
                        if let Some((_, existing)) = overrides.iter_mut().find(|(k, _)| *k == ilvl)
                        {
                            *existing = entry;
                        } else {
                            overrides.push((ilvl, entry));
                        }
                    }
                    _ => {}
                }
            }
            let Some(abs_id) = abs_id else {
                continue;
            };
            if let Some(levels) = out.abstract_nums.get(abs_id) {
                for (ilvl, lvl) in levels {
                    if let Some(ps) = &lvl.p_style {
                        out.style_to_num
                            .entry(ps.clone())
                            .or_insert_with(|| (text_from(num_id), *ilvl));
                    }
                }
            }
            out.nums.insert(
                text_from(num_id),
                NumDef {
                    abstract_num_id: text_from(abs_id),
                    overrides,
                },
            );
        }
        Self {
            inner: NumberingInner::Eager(out),
        }
    }

    /// Looks up a `(numId, ilvl)` linked to a paragraph style via `w:lvl/w:pStyle`.
    #[inline]
    pub(crate) fn by_style_id(&self, style_id: &str) -> Option<(&str, i64)> {
        let map = match &self.inner {
            NumberingInner::Empty => return None,
            NumberingInner::Eager(e) => &e.style_to_num,
            NumberingInner::Lazy(l) => &l.style_to_num,
        };
        if map.is_empty() {
            return None;
        }
        map.get(style_id).map(|(n, i)| (n.as_str(), *i))
    }

    /// Returns the left indent of the level `(num_id, ilvl)`, in twips.
    #[cfg(test)]
    pub(crate) fn indent(&self, num_id: &str, ilvl: i64) -> Option<i64> {
        match &self.inner {
            NumberingInner::Empty => None,
            NumberingInner::Eager(e) => e.level(num_id, ilvl)?.0.indent,
            NumberingInner::Lazy(l) => l.indent(num_id, ilvl),
        }
    }

    /// Resolves `(num_id, ilvl)` to full list info (`kind`, `abstract_id`, `indent`,
    /// `has_start_override`) in a single lookup.
    #[inline]
    pub(crate) fn resolve_full(&self, num_id: &str, ilvl: i64) -> Option<ResolvedListItem<'_>> {
        match &self.inner {
            NumberingInner::Empty => None,
            NumberingInner::Eager(e) => {
                if num_id == "0" {
                    return None;
                }
                let num = e.nums.get(num_id)?;
                let abs = e.abstract_nums.get(&num.abstract_num_id)?;
                let ov = num.get_override(ilvl);
                let lvl = ov
                    .and_then(|o| o.lvl_override.as_ref())
                    .or_else(|| find_abs_level(abs, ilvl))?;
                let start_ov = ov.and_then(|o| o.start_override);
                let start = start_ov.unwrap_or(lvl.start);
                let kind = resolve_level_kind(lvl, start)?;
                Some(ResolvedListItem {
                    kind,
                    abstract_id: num.abstract_num_id.as_str(),
                    indent: lvl.indent,
                    has_start_override: start_ov.is_some(),
                })
            }
            NumberingInner::Lazy(l) => l.resolve_full(num_id, ilvl),
        }
    }

    /// Resolves `(num_id, ilvl)` to a [`ListKind`]. Returns `None` if `num_id`
    /// is `"0"` (explicitly no list), unknown, or has `numFmt="none"`.
    #[cfg(test)]
    pub(crate) fn resolve(&self, num_id: &str, ilvl: i64) -> Option<ListKind> {
        self.resolve_full(num_id, ilvl).map(|r| r.kind)
    }

    /// Returns `true` if `(num_id, ilvl)` has an explicit `startOverride`.
    #[cfg(test)]
    pub(crate) fn has_start_override(&self, num_id: &str, ilvl: i64) -> bool {
        match &self.inner {
            NumberingInner::Empty => false,
            NumberingInner::Eager(e) => e
                .nums
                .get(num_id)
                .and_then(|n| n.get_override(ilvl))
                .is_some_and(|o| o.start_override.is_some()),
            NumberingInner::Lazy(l) => l.has_start_override(num_id, ilvl),
        }
    }

    /// Returns the shared numbering definition for a numbering instance.
    #[cfg(test)]
    pub(crate) fn abstract_id(&self, num_id: &str) -> Option<&str> {
        match &self.inner {
            NumberingInner::Empty => None,
            NumberingInner::Eager(e) => e.nums.get(num_id).map(|n| n.abstract_num_id.as_str()),
            NumberingInner::Lazy(l) => l.abstract_id(num_id),
        }
    }
}

#[cfg(test)]
impl EagerNumbering {
    fn level(&self, num_id: &str, ilvl: i64) -> Option<(&LevelDef, Option<&NumOverride>)> {
        if num_id.len() == 1 && num_id.as_bytes()[0] == b'0' {
            return None;
        }
        let num = self.nums.get(num_id)?;
        let abs = self.abstract_nums.get(&num.abstract_num_id)?;
        let ov = num.get_override(ilvl);
        let lvl = ov
            .and_then(|o| o.lvl_override.as_ref())
            .or_else(|| find_abs_level(abs, ilvl))?;
        Some((lvl, ov))
    }
}

#[inline]
fn find_abs_level(abs: &[(i64, LevelDef)], ilvl: i64) -> Option<&LevelDef> {
    abs.iter()
        .find_map(|(k, v)| (*k == ilvl).then_some(v))
        .or_else(|| {
            (0..=8)
                .contains(&ilvl)
                .then(|| abs.iter().find_map(|(k, v)| (*k == 0).then_some(v)))
                .flatten()
        })
}

fn resolve_level_kind(lvl: &LevelDef, start: i64) -> Option<ListKind> {
    match lvl.num_fmt.as_deref()? {
        "none" => None,
        "bullet" => {
            // Whitespace-only bullet markers (e.g. `lvlText=" "`) represent
            // dummy/continuation items inside a list rather than new bullets.
            if lvl.lvl_text.trim().is_empty() {
                return None;
            }
            let checkbox = detect_checkbox(&lvl.lvl_text, lvl.font.as_deref());
            Some(ListKind::Bullet { checkbox })
        }
        fmt => {
            let style = weavon_ast::match_name! { fmt,
                "decimal" | "decimalZero" => ListNumberStyle::Decimal,
                "lowerLetter" => ListNumberStyle::LowerAlpha,
                "upperLetter" => ListNumberStyle::UpperAlpha,
                "lowerRoman" => ListNumberStyle::LowerRoman,
                "upperRoman" => ListNumberStyle::UpperRoman,
                _ => ListNumberStyle::DefaultStyle,
            };
            let delim = parse_delimiter(&lvl.lvl_text);
            Some(ListKind::Ordered {
                start,
                style,
                delim,
            })
        }
    }
}

// ---------------------------------------------------------------------------
// Fast byte-range indexer and lazy `<w:num>` parser
// ---------------------------------------------------------------------------

fn parse_lvl(el: ElemRef<'_>, ns: &DocxNs) -> Option<(i64, LevelDef)> {
    let ilvl = ns.w_attr(el, "ilvl")?.parse::<i64>().ok()?;
    let mut start: Option<i64> = None;
    let mut num_fmt: Option<Text> = None;
    let mut lvl_text: Option<&str> = None;
    let mut font: Option<Text> = None;
    let mut p_style: Option<Text> = None;
    let mut indent: Option<i64> = None;
    for child in el.elements() {
        if !ns.in_w(child) {
            continue;
        }
        match child.local() {
            "start" if start.is_none() => {
                start = ns.w_attr(child, "val").and_then(|s| s.parse::<i64>().ok());
            }
            "numFmt" if num_fmt.is_none() => {
                num_fmt = ns.w_attr(child, "val").map(Text::from);
            }
            "lvlText" if lvl_text.is_none() => {
                lvl_text = ns.w_attr(child, "val");
            }
            "rPr" if font.is_none() => {
                font = ns
                    .w_child(child, "rFonts")
                    .and_then(|f| {
                        ns.w_attr(f, "ascii")
                            .or_else(|| ns.w_attr(f, "hAnsi"))
                            .or_else(|| ns.w_attr(f, "cs"))
                    })
                    .map(Text::from);
            }
            "pStyle" if p_style.is_none() => {
                p_style = ns.w_attr(child, "val").map(Text::from);
            }
            "pPr" if indent.is_none() => {
                indent = ns
                    .w_child(child, "ind")
                    .and_then(|ind| ns.w_attr(ind, "left").or_else(|| ns.w_attr(ind, "start")))
                    .and_then(|s| s.parse::<i64>().ok());
            }
            _ => {}
        }
    }
    Some((
        ilvl,
        LevelDef {
            start: start.unwrap_or(1),
            num_fmt,
            lvl_text: text_from(lvl_text.unwrap_or("")),
            font,
            p_style,
            indent,
        },
    ))
}

fn detect_checkbox(lvl_text: &str, font: Option<&str>) -> Option<&'static str> {
    let ch = lvl_text.chars().next()?;
    let decoded = if (0xF000..=0xF0FF).contains(&u32::from(ch)) {
        decode_symbol(font, &format!("{:X}", u32::from(ch)))
            .and_then(|s| s.chars().next())
            .unwrap_or(ch)
    } else {
        ch
    };
    match decoded {
        '\u{2610}' | '\u{25A1}' => Some("\u{2610}"), // ☐
        '\u{2611}' | '\u{2612}' | '\u{2713}' | '\u{2714}' => Some("\u{2612}"), // ☒
        _ => None,
    }
}

fn parse_delimiter(lvl_text: &str) -> ListNumberDelim {
    let trimmed = lvl_text.trim();
    if trimmed.matches('%').count() > 1 {
        return ListNumberDelim::DefaultDelim;
    }
    if trimmed.starts_with('(') && trimmed.ends_with(')') {
        ListNumberDelim::TwoParens
    } else if trimmed.ends_with(')') {
        ListNumberDelim::OneParen
    } else if trimmed.ends_with('.') {
        ListNumberDelim::Period
    } else {
        ListNumberDelim::DefaultDelim
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_numbering_matches_eager_on_overrides_and_styles() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="10">
    <w:lvl w:ilvl="0">
      <w:start w:val="1"/>
      <w:numFmt w:val="decimal"/>
      <w:lvlText w:val="%1."/>
      <w:pStyle w:val="ListStyle"/>
      <w:pPr><w:ind w:left="720"/></w:pPr>
    </w:lvl>
    <w:lvl w:ilvl="1">
      <w:start w:val="2"/>
      <w:numFmt w:val="lowerLetter"/>
      <w:lvlText w:val="(%2)"/>
      <w:pPr><w:ind w:left="1440"/></w:pPr>
    </w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="10"/></w:num>
  <w:num w:numId="2">
    <w:abstractNumId w:val="10"/>
    <w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride>
    <w:lvlOverride w:ilvl="1">
      <w:startOverride w:val="7"/>
      <w:lvl w:ilvl="1">
        <w:numFmt w:val="upperRoman"/>
        <w:lvlText w:val="%2)"/>
        <w:pPr><w:ind w:left="2160"/></w:pPr>
      </w:lvl>
    </w:lvlOverride>
  </w:num>
</w:numbering>"#;
        let limits = XmlBudget::default();
        let doc = CompactDoc::parse_bytes(xml.as_bytes().to_vec(), &limits).expect("doc");
        let eager = Numbering::parse(&doc);
        let lazy = Numbering::parse_bytes(xml.as_bytes().to_vec(), &limits).expect("lazy");
        assert!(matches!(lazy.inner, NumberingInner::Lazy(_)));

        assert_eq!(
            lazy.by_style_id("ListStyle"),
            eager.by_style_id("ListStyle")
        );
        for num_id in ["0", "1", "2", "99"] {
            assert_eq!(lazy.abstract_id(num_id), eager.abstract_id(num_id));
            for ilvl in 0..=3 {
                assert_eq!(lazy.resolve(num_id, ilvl), eager.resolve(num_id, ilvl));
                assert_eq!(lazy.indent(num_id, ilvl), eager.indent(num_id, ilvl));
                assert_eq!(
                    lazy.has_start_override(num_id, ilvl),
                    eager.has_start_override(num_id, ilvl)
                );
            }
        }
    }

    #[test]
    fn lazy_numbering_accepts_plus_signed_start_override() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0">
    <w:lvl w:ilvl="0">
      <w:start w:val="1"/>
      <w:numFmt w:val="decimal"/>
      <w:lvlText w:val="%1."/>
    </w:lvl>
  </w:abstractNum>
  <w:num w:numId="1">
    <w:abstractNumId w:val="0"/>
    <w:lvlOverride w:ilvl="0">
      <w:startOverride w:val="+5"/>
    </w:lvlOverride>
  </w:num>
</w:numbering>"#;
        let limits = XmlBudget::default();
        let doc = CompactDoc::parse_bytes(xml.as_bytes().to_vec(), &limits).expect("doc");
        let eager = Numbering::parse(&doc);
        let lazy = Numbering::parse_bytes(xml.as_bytes().to_vec(), &limits).expect("lazy");
        assert!(matches!(lazy.inner, NumberingInner::Lazy(_)));
        assert_eq!(
            lazy.resolve("1", 0),
            Some(ListKind::Ordered {
                start: 5,
                style: ListNumberStyle::Decimal,
                delim: ListNumberDelim::Period,
            })
        );
        assert_eq!(lazy.resolve("1", 0), eager.resolve("1", 0));
    }

    #[test]
    fn lazy_numbering_rejects_duplicate_xml_attributes() {
        let limits = XmlBudget::default();
        let cases = [
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0">
    <w:lvl w:ilvl="0">
      <w:start w:val="1"/>
      <w:numFmt w:val="decimal"/>
      <w:lvlText w:val="%1."/>
    </w:lvl>
  </w:abstractNum>
  <w:num w:numId="1">
    <w:abstractNumId w:val="0"/>
    <w:lvlOverride w:ilvl="0">
      <w:startOverride w:val="5" w:val="6"/>
    </w:lvlOverride>
  </w:num>
</w:numbering>"#,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0" w:abstractNumId="1"/>
</w:numbering>"#,
        ];
        for xml in cases {
            assert!(
                CompactDoc::parse_bytes(xml.as_bytes().to_vec(), &limits).is_err(),
                "CompactDoc should reject duplicate attributes"
            );
            assert!(
                Numbering::parse_bytes(xml.as_bytes().to_vec(), &limits).is_err(),
                "Numbering::parse_bytes should reject duplicate attributes"
            );
        }
    }

    #[test]
    fn lazy_numbering_preserves_overrides_with_text_or_deep_siblings_and_rejects_mismatched_tags() {
        let limits = XmlBudget::default();
        let make_xml = |num_body: &str| {
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0">
    <w:lvl w:ilvl="0">
      <w:start w:val="1"/>
      <w:numFmt w:val="decimal"/>
      <w:lvlText w:val="%1."/>
    </w:lvl>
  </w:abstractNum>
  <w:num w:numId="2">{num_body}</w:num>
</w:numbering>"#
            )
        };

        // Text before w:lvlOverride, text inside w:lvlOverride, and >32-deep sibling element must preserve startOverride=5.
        let deep_sibling = format!("{}{}", "<a>".repeat(35), "</a>".repeat(35));
        let valid_bodies = [
            r#"<w:abstractNumId w:val="0"/>x<w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride>"#.to_string(),
            r#"<w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0">x<w:startOverride w:val="5"/></w:lvlOverride>"#.to_string(),
            format!(
                r#"<w:abstractNumId w:val="0"/>{deep_sibling}<w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride>"#
            ),
        ];
        for body in valid_bodies {
            let xml = make_xml(&body);
            let parsed = Numbering::parse_bytes(xml.into_bytes(), &limits).expect("valid xml");
            assert_eq!(
                parsed.resolve("2", 0),
                Some(ListKind::Ordered {
                    start: 5,
                    style: ListNumberStyle::Decimal,
                    delim: ListNumberDelim::Period,
                }),
                "startOverride lost for body: {body}"
            );
            assert!(parsed.has_start_override("2", 0));
        }

        // Mismatched nested closing tags must be rejected (not silently accepted).
        let invalid_bodies = [
            r#"<w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><broken></w:lvlOverride>"#,
            r#"<w:abstractNumId w:val="0"/><w:ext><a></b></w:ext><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride>"#,
        ];
        for body in invalid_bodies {
            let xml = make_xml(body);
            assert!(
                Numbering::parse_bytes(xml.into_bytes(), &limits).is_err(),
                "malformed XML should be rejected for body: {body}"
            );
        }
    }
}
