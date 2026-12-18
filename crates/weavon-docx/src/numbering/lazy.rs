use super::*;
use weavon_core::shared::text_from;

pub(super) fn try_parse_lazy(
    source: String,
    start_offset: usize,
    limits: &XmlBudget,
) -> Result<NumberingInner, String> {
    let parsed = try_parse_lazy_borrowed(&source, start_offset, limits);
    match parsed {
        Some(LazyParts::Empty) => Ok(NumberingInner::Empty),
        Some(LazyParts::Populated {
            abstract_nums,
            dense_base,
            dense_nums,
            sparse_nums,
            style_to_num,
        }) => Ok(NumberingInner::Lazy(Box::new(LazyNumbering {
            source,
            abstract_nums,
            dense_base,
            dense_nums,
            sparse_nums,
            style_to_num,
            cache: RefCell::new(LazyOverrideCache::default()),
        }))),
        None => Err(source),
    }
}

enum LazyParts {
    Empty,
    Populated {
        abstract_nums: HashMap<Text, Vec<(i64, LevelDef)>>,
        dense_base: u32,
        dense_nums: Vec<NumIndexEntry>,
        sparse_nums: HashMap<Text, NumIndexEntry>,
        style_to_num: HashMap<Text, (Text, i64)>,
    },
}

fn try_parse_lazy_borrowed(
    source: &str,
    start_offset: usize,
    limits: &XmlBudget,
) -> Option<LazyParts> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut pos = start_offset;

    // Skip leading whitespace and XML declaration / PIs.
    loop {
        pos = skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] == b'?' {
            let rel = source.at(pos + 2..).find("?>")?;
            pos += 4 + rel;
            continue;
        }
        break;
    }

    let (root_name, after_root_name) = read_tag_name(bytes, pos + 1)?;
    if root_name != b"w:numbering" {
        return None;
    }

    let mut w_uri: Option<&[u8]> = None;
    let mut other_ns_uris: Vec<&[u8]> = Vec::new();
    let (after_root, root_empty) = scan_tag_attrs(bytes, after_root_name, true, |key, vs, ve| {
        if key == b"xmlns:w" {
            if w_uri.is_some() {
                return false;
            }
            w_uri = Some(bytes.at(vs..ve));
        } else if key == b"xmlns" || key.starts_with(b"xmlns:") {
            other_ns_uris.push(bytes.at(vs..ve));
        }
        true
    })?;
    let Some(w_uri) = w_uri else {
        return Some(LazyParts::Empty);
    };
    // If another prefix or default ns aliases `w_uri`, fall back to full namespace-aware DOM.
    if other_ns_uris.contains(&w_uri) {
        return None;
    }
    if root_empty {
        return Some(LazyParts::Empty);
    }

    if limits.limits.max_depth < 4 {
        return None;
    }
    let child_max_depth = limits.limits.max_depth.saturating_sub(2);
    let scan = scan_numbering_children(source, after_root, child_max_depth)?;
    Some(scan.into_parts(source))
}

#[derive(Default)]
struct NumberingScan<'s> {
    abstract_nums: HashMap<Text, Vec<(i64, LevelDef)>>,
    raw_nums: Vec<(&'s str, NumIndexEntry)>,
    any_p_style: bool,
    num_id_range: Option<(u32, u32)>,
}

impl<'s> NumberingScan<'s> {
    fn push_num(&mut self, num_id: &'s str, entry: NumIndexEntry) {
        if let Some(id) = parse_ascii_u32(num_id) {
            let (min, max) = self.num_id_range.unwrap_or((u32::MAX, 0));
            self.num_id_range = Some((min.min(id), max.max(id)));
        }
        self.raw_nums.push((num_id, entry));
    }

    fn style_to_num(&self, source: &str) -> HashMap<Text, (Text, i64)> {
        let mut style_to_num: HashMap<Text, (Text, i64)> = HashMap::new();
        if !self.any_p_style {
            return style_to_num;
        }
        for &(num_id, entry) in &self.raw_nums {
            let abs_id = source.at(entry.abs_start as usize..entry.abs_end as usize);
            if let Some(levels) = self.abstract_nums.get(abs_id) {
                for (ilvl, lvl) in levels {
                    if let Some(ps) = &lvl.p_style {
                        style_to_num
                            .entry(ps.clone())
                            .or_insert_with(|| (text_from(num_id), *ilvl));
                    }
                }
            }
        }
        style_to_num
    }

    fn into_parts(self, source: &str) -> LazyParts {
        let style_to_num = self.style_to_num(source);
        let dense_range = self
            .num_id_range
            .filter(|&(min, max)| ((max - min) as usize) < MAX_DENSE_NUM_IDS);
        let (dense_base, mut dense_nums, mut sparse_nums) = match dense_range {
            Some((min, max)) => (
                min,
                vec![NumIndexEntry::EMPTY; (max - min) as usize + 1],
                HashMap::new(),
            ),
            None => (0, Vec::new(), HashMap::with_capacity(self.raw_nums.len())),
        };
        for (num_id, entry) in self.raw_nums {
            if dense_range.is_some()
                && let Some(id) = parse_ascii_u32(num_id)
                && id >= dense_base
                && let Some(slot) = dense_nums.get_mut((id - dense_base) as usize)
            {
                *slot = entry;
                continue;
            }
            sparse_nums.insert(text_from(num_id), entry);
        }
        LazyParts::Populated {
            abstract_nums: self.abstract_nums,
            dense_base,
            dense_nums,
            sparse_nums,
            style_to_num,
        }
    }
}

fn scan_numbering_children(
    source: &str,
    mut pos: usize,
    child_max_depth: usize,
) -> Option<NumberingScan<'_>> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut scan = NumberingScan::default();
    loop {
        pos = skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] == b'/' {
            pos = consume_close_tag(bytes, pos + 2, b"w:numbering")?;
            pos = skip_ws(bytes, pos);
            return (pos == len).then_some(scan);
        }

        // Fast path for `<w:num w:numId="...">` (99%+ of top-level children in large numbering.xml).
        if let Some(h) = bytes.get(pos..pos + 16)
            && load_u64_slice(&h[..8]) == u64::from_ne_bytes(*b"<w:num w")
            && load_u64_slice(&h[8..16]) == u64::from_ne_bytes(*b":numId=\"")
        {
            let id_start = pos + 16;
            let mut p = id_start;
            while p < len && bytes[p] != b'"' {
                if bytes[p] == b'<' || bytes[p] == b'&' {
                    return None;
                }
                p += 1;
            }
            let id_end = p;
            p += 1;
            if p < len && bytes[p] == b'>' {
                let (next_pos, entry_opt) = parse_num_body(bytes, p + 1, child_max_depth)?;
                pos = next_pos;
                if let Some(entry) = entry_opt {
                    scan.push_num(source.at(id_start..id_end), entry);
                }
                continue;
            }
        }

        let (tag_name, after_name) = read_tag_name(bytes, pos + 1)?;
        if tag_name == b"w:abstractNum" {
            let (after_open, empty, abs_id_span) =
                scan_single_w_attr(bytes, after_name, b"w:abstractNumId", b"abstractNumId")?;
            pos = after_open;
            let mut levels = Vec::new();
            if !empty {
                pos = parse_abstract_num_body(
                    source,
                    pos,
                    child_max_depth,
                    &mut levels,
                    &mut scan.any_p_style,
                )?;
            }
            if let Some((s, e)) = abs_id_span {
                scan.abstract_nums
                    .insert(text_from(source.at(s..e)), levels);
            }
        } else if tag_name == b"w:num" {
            let (after_open, empty, num_id_span) =
                scan_single_w_attr(bytes, after_name, b"w:numId", b"numId")?;
            pos = after_open;
            if empty {
                continue;
            }
            let (next_pos, entry_opt) = parse_num_body(bytes, pos, child_max_depth)?;
            pos = next_pos;
            if let (Some((ns_s, ns_e)), Some(entry)) = (num_id_span, entry_opt) {
                scan.push_num(source.at(ns_s..ns_e), entry);
            }
        } else {
            let (after_open, empty) = scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
            pos = after_open;
            if !empty {
                pos = skip_balanced_element(bytes, pos, tag_name, child_max_depth)?;
            }
        }
    }
}
