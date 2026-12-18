use super::*;
use weavon_core::shared::text_from;
use weavon_core::shared::xml_scan;

const MAX_DENSE_RIDS: usize = 16_384;
const REL_EXTERNAL_BIT: u32 = 1 << 30;
const REL_DECODED_BIT: u32 = 1 << 31;
const REL_LEN_MASK: u32 = (1 << 30) - 1;
const REL_EMPTY: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct SpanRef {
    start: u32,
    len_and_src: u32,
}

impl SpanRef {
    #[inline(always)]
    fn from_source(start: usize, len: usize) -> Self {
        Self {
            start: start as u32,
            len_and_src: len as u32,
        }
    }

    #[inline(always)]
    fn from_decoded(start: usize, len: usize) -> Self {
        Self {
            start: start as u32,
            len_and_src: (len as u32) | REL_DECODED_BIT,
        }
    }

    #[inline]
    fn resolve<'a>(self, source: &'a str, decoded: &'a str) -> &'a str {
        let start = self.start as usize;
        let len = (self.len_and_src & REL_LEN_MASK) as usize;
        let buf = if (self.len_and_src & REL_DECODED_BIT) == 0 {
            source
        } else {
            decoded
        };
        buf.get(start..start + len).unwrap_or_default()
    }
}

#[derive(Clone, Copy)]
struct RelSpan {
    target_start: u32,
    target_meta: u32,
}

impl RelSpan {
    const EMPTY: Self = Self {
        target_start: REL_EMPTY,
        target_meta: 0,
    };

    #[inline(always)]
    fn new(target: SpanRef, external: bool) -> Self {
        Self {
            target_start: target.start,
            target_meta: target.len_and_src | if external { REL_EXTERNAL_BIT } else { 0 },
        }
    }

    #[inline(always)]
    fn is_present(self) -> bool {
        self.target_start != REL_EMPTY
    }

    #[inline]
    fn resolve<'a>(self, source: &'a str, decoded: &'a str) -> RelRef<'a> {
        let external = (self.target_meta & REL_EXTERNAL_BIT) != 0;
        let start = self.target_start as usize;
        let len = (self.target_meta & REL_LEN_MASK) as usize;
        let buf = if (self.target_meta & REL_DECODED_BIT) == 0 {
            source
        } else {
            decoded
        };
        RelRef {
            target: buf.get(start..start + len).unwrap_or_default(),
            external,
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::convert) struct RelRef<'a> {
    pub(in crate::convert) target: &'a str,
    pub(in crate::convert) external: bool,
}

/// Compact relationship index for an OPC `.rels` part, parsed directly from
/// UTF-8 XML bytes without constructing a DOM tree.
#[derive(Default)]
pub(in crate::convert) struct RelsIndex {
    source: String,
    decoded: String,
    dense_rids: Vec<RelSpan>,
    sparse: HashMap<Text, RelSpan>,
    internal: Vec<(SpanRef, SpanRef, SpanRef)>,
}

impl RelsIndex {
    #[inline]
    pub(in crate::convert) fn get(&self, rid: &str) -> Option<RelRef<'_>> {
        if !self.dense_rids.is_empty()
            && let Some(idx) = parse_dense_rid(rid)
            && let Some(&span) = self.dense_rids.get(idx)
            && span.is_present()
        {
            return Some(span.resolve(&self.source, &self.decoded));
        }
        self.sparse
            .get(rid)
            .map(|&span| span.resolve(&self.source, &self.decoded))
    }

    pub(super) fn find_internal_target(&self, part: &str, suffix: &str) -> Option<String> {
        self.internal
            .iter()
            .find_map(|&(_, kind_span, target_span)| {
                let kind = kind_span.resolve(&self.source, &self.decoded);
                kind.ends_with(suffix).then(|| {
                    let target = target_span.resolve(&self.source, &self.decoded);
                    resolve_target(part, target)
                })?
            })
    }

    pub(super) fn parse_bytes(
        bytes: Vec<u8>,
        limits: &XmlBudget,
    ) -> std::result::Result<Self, XmlParseError> {
        let (source, start_offset) = decode_owned_utf8(bytes)?;
        let content = source.at(start_offset..);
        let fast = source.len() <= MAX_INDEX
            && first_invalid_xml_char(content).is_none()
            && !prolog_has_doctype(content)
            && content.len().saturating_mul(FULL_PARSE_COST_PER_BYTE) <= limits.remaining();
        let source = if fast {
            let size = source.len();
            match try_parse_rels_fast(source, start_offset, limits.limits.max_attr_bytes) {
                Ok(index) => {
                    limits.commit(size);
                    return Ok(index);
                }
                Err(source) => source,
            }
        } else {
            source
        };
        CompactDoc::parse_owned(source, start_offset, limits).map(|doc| Self::from_doc(&doc))
    }

    pub(super) fn from_doc(doc: &CompactDoc) -> Self {
        let root = doc.root();
        let mut out = Self::default();
        for el in root.elements() {
            if let Some(rel) = parse_relationship_el(el) {
                let target_span = push_decoded_span(&mut out.decoded, &rel.target);
                let entry = RelSpan::new(target_span, rel.external);
                let replaced = out.sparse.insert(rel.id.clone(), entry).is_some();
                if replaced {
                    let id_str = rel.id.as_str();
                    out.internal.retain(|&(prev_id, _, _)| {
                        prev_id.resolve(&out.source, &out.decoded) != id_str
                    });
                }
                if !rel.external {
                    let id_span = push_decoded_span(&mut out.decoded, &rel.id);
                    let kind_span = push_decoded_span(&mut out.decoded, &rel.kind);
                    out.internal.push((id_span, kind_span, target_span));
                }
            }
        }
        out
    }
}

#[inline(always)]
fn push_decoded_span(decoded: &mut String, s: &str) -> SpanRef {
    let start = decoded.len();
    decoded.push_str(s);
    SpanRef::from_decoded(start, s.len())
}

#[inline]
fn parse_dense_rid(rid: &str) -> Option<usize> {
    let digits = rid.as_bytes().strip_prefix(b"rId")?;
    if digits.is_empty() || digits.len() > 5 || (digits.len() > 1 && digits[0] == b'0') {
        return None;
    }
    let mut val = 0usize;
    for &b in digits {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        val = val * 10 + usize::from(d);
    }
    (val < MAX_DENSE_RIDS).then_some(val)
}

#[inline(always)]
fn rels_is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

#[inline]
fn rels_skip_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && rels_is_ws(bytes[pos]) {
        pos += 1;
    }
    pos
}

fn decode_attr_entities(raw: &str, decoded: &mut String, max_attr_bytes: usize) -> Option<SpanRef> {
    let out_start = decoded.len();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut copy_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if i > copy_start {
                decoded.push_str(raw.at(copy_start..i));
            }
            let after = raw.at(i + 1..);
            let semi = after.find(';')?;
            let name = after.at(..semi);
            decoded.push(xml_scan::predefined_or_char_reference(name)?.ok()?);
            if decoded.len() - out_start > max_attr_bytes {
                return None;
            }
            i += semi + 2;
            copy_start = i;
        } else {
            i += 1;
        }
    }
    if copy_start < bytes.len() {
        decoded.push_str(raw.at(copy_start..));
    }
    let len = decoded.len() - out_start;
    if len > max_attr_bytes || decoded.len() > MAX_INDEX {
        return None;
    }
    Some(SpanRef::from_decoded(out_start, len))
}

fn try_parse_rels_fast(
    source: String,
    start_offset: usize,
    max_attr_bytes: usize,
) -> std::result::Result<RelsIndex, String> {
    let mut tables = RelsTables::default();
    if parse_rels_body(&source, start_offset, max_attr_bytes, &mut tables).is_none() {
        return Err(source);
    }
    let RelsTables {
        decoded,
        dense_rids,
        sparse,
        internal,
    } = tables;
    Ok(RelsIndex {
        source,
        decoded,
        dense_rids,
        sparse,
        internal,
    })
}

#[derive(Default)]
struct RelsTables {
    decoded: String,
    dense_rids: Vec<RelSpan>,
    sparse: HashMap<Text, RelSpan>,
    internal: Vec<(SpanRef, SpanRef, SpanRef)>,
}

impl RelsTables {
    fn insert(&mut self, source: &str, rel: RelFields, max_dense_idx: usize) {
        let entry = RelSpan::new(rel.target, rel.external);
        let id_str = rel.id.resolve(source, &self.decoded);
        let replaced = if let Some(idx) = parse_dense_rid(id_str)
            && idx < max_dense_idx
        {
            if idx >= self.dense_rids.len() {
                self.dense_rids.resize(idx + 1, RelSpan::EMPTY);
            }
            let prev = self.dense_rids.copy_at(idx);
            self.dense_rids[idx] = entry;
            prev.is_present()
        } else {
            self.sparse.insert(text_from(id_str), entry).is_some()
        };
        if replaced {
            let decoded = &self.decoded;
            self.internal
                .retain(|&(prev_id, _, _)| prev_id.resolve(source, decoded) != id_str);
        }
        if !rel.external {
            self.internal.push((rel.id, rel.kind, rel.target));
        }
    }
}

struct RelFields {
    id: SpanRef,
    kind: SpanRef,
    target: SpanRef,
    external: bool,
}

fn parse_rels_body(
    source: &str,
    start_offset: usize,
    max_attr_bytes: usize,
    tables: &mut RelsTables,
) -> Option<()> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let max_dense_idx = (len / 32).clamp(64, MAX_DENSE_RIDS);
    let pos = rels_skip_prolog(source, start_offset)?;
    let (root_name, mut pos, root_empty) = rels_scan_root(bytes, pos, max_attr_bytes)?;
    if root_empty {
        return (rels_skip_ws(bytes, pos) == len).then_some(());
    }
    loop {
        pos = rels_skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] == b'/' {
            return rels_close_root(bytes, pos + 2, root_name);
        }
        let (rel, next) = rels_scan_relationship(source, pos, max_attr_bytes, &mut tables.decoded)?;
        pos = next;
        if let Some(rel) = rel {
            tables.insert(source, rel, max_dense_idx);
        }
    }
}

fn rels_skip_prolog(source: &str, mut pos: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    loop {
        pos = rels_skip_ws(bytes, pos);
        if pos + 1 >= bytes.len() || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] != b'?' {
            return Some(pos);
        }
        let rel = source.at(pos + 2..).find("?>")?;
        pos += 4 + rel;
    }
}

fn rels_scan_root(bytes: &[u8], pos: usize, max_attr_bytes: usize) -> Option<(&[u8], usize, bool)> {
    let len = bytes.len();
    let root_start = pos + 1;
    let mut p = root_start;
    while p < len && !matches!(bytes[p], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
        if bytes[p] == b':' || bytes[p] == b'<' {
            return None;
        }
        p += 1;
    }
    let root_name = bytes.at(root_start..p);
    if root_name.is_empty() {
        return None;
    }
    let mut root_attrs: [&[u8]; 8] = [b""; 8];
    let mut root_attr_count = 0usize;
    loop {
        p = rels_skip_ws(bytes, p);
        if p >= len {
            return None;
        }
        if bytes[p] == b'>' {
            return Some((root_name, p + 1, false));
        }
        if bytes[p] == b'/' {
            if p + 1 < len && bytes[p + 1] == b'>' {
                return Some((root_name, p + 2, true));
            }
            return None;
        }
        let ks = p;
        while p < len
            && !matches!(
                bytes[p],
                b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>' | b'<'
            )
        {
            p += 1;
        }
        if p == ks {
            return None;
        }
        let attr_name = bytes.at(ks..p);
        if root_attrs.at(..root_attr_count).contains(&attr_name)
            || root_attr_count == root_attrs.len()
        {
            return None;
        }
        root_attrs[root_attr_count] = attr_name;
        root_attr_count += 1;
        p = rels_skip_ws(bytes, p);
        if p >= len || bytes[p] != b'=' {
            return None;
        }
        p = rels_skip_ws(bytes, p + 1);
        if p >= len || !matches!(bytes[p], b'"' | b'\'') {
            return None;
        }
        let quote = bytes[p];
        p += 1;
        let vs = p;
        while p < len && bytes[p] != quote {
            if bytes[p] == b'<' || bytes[p] == b'&' {
                return None;
            }
            p += 1;
        }
        if p >= len || p - vs > max_attr_bytes {
            return None;
        }
        p += 1;
    }
}

fn rels_close_root(bytes: &[u8], close_start: usize, root_name: &[u8]) -> Option<()> {
    let len = bytes.len();
    let close_end = close_start + root_name.len();
    if close_end >= len || &bytes[close_start..close_end] != root_name {
        return None;
    }
    let after = rels_skip_ws(bytes, close_end);
    if after >= len || bytes[after] != b'>' {
        return None;
    }
    (rels_skip_ws(bytes, after + 1) == len).then_some(())
}

fn rels_scan_relationship(
    source: &str,
    pos: usize,
    max_attr_bytes: usize,
    decoded: &mut String,
) -> Option<(Option<RelFields>, usize)> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    if bytes[pos + 1] == b'!' || bytes[pos + 1] == b'?' {
        return None;
    }
    let name_start = pos + 1;
    let mut np = name_start;
    while np < len && !matches!(bytes[np], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
        if bytes[np] == b'<' {
            return None;
        }
        np += 1;
    }
    let tag_name = bytes.at(name_start..np);
    if tag_name.len() != 12
        || crate::xml::load_u64_slice(&tag_name[..8]) != u64::from_ne_bytes(*b"Relation")
        || crate::xml::load_u64_slice(&tag_name[4..12]) != u64::from_ne_bytes(*b"tionship")
    {
        return None;
    }

    let mut id_span: Option<SpanRef> = None;
    let mut kind_span: Option<SpanRef> = None;
    let mut target_span: Option<SpanRef> = None;
    let mut external = false;
    let mut seen_target_mode = false;
    let empty;

    let mut pos = np;
    loop {
        pos = rels_skip_ws(bytes, pos);
        if pos >= len {
            return None;
        }
        let b = bytes[pos];
        if b == b'>' {
            pos += 1;
            empty = false;
            break;
        }
        if b == b'/' {
            if pos + 1 < len && bytes[pos + 1] == b'>' {
                pos += 2;
                empty = true;
                break;
            }
            return None;
        }
        let ks = pos;
        while pos < len
            && !matches!(
                bytes[pos],
                b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>' | b'<'
            )
        {
            pos += 1;
        }
        let ke = pos;
        if ke == ks {
            return None;
        }
        let key = bytes.at(ks..ke);
        // Bail to full XML parser if `xmlns` or prefixed attributes appear on `<Relationship>`.
        if key.contains(&b':') || key == b"xmlns" {
            return None;
        }
        pos = rels_skip_ws(bytes, pos);
        if pos >= len || bytes[pos] != b'=' {
            return None;
        }
        pos = rels_skip_ws(bytes, pos + 1);
        let (vs, ve, has_amp) = rels_scan_attr_value(bytes, pos)?;
        pos = ve + 1;

        let span = if !has_amp {
            let vlen = ve - vs;
            if vlen > max_attr_bytes {
                return None;
            }
            SpanRef::from_source(vs, vlen)
        } else {
            decode_attr_entities(source.at(vs..ve), decoded, max_attr_bytes)?
        };

        match key.len() {
            2 if key[0] == b'I' && key[1] == b'd' => {
                if id_span.is_some() {
                    return None;
                }
                id_span = Some(span);
            }
            4 if key[0] == b'T' && key[1] == b'y' && key[2] == b'p' && key[3] == b'e' => {
                if kind_span.is_some() {
                    return None;
                }
                kind_span = Some(span);
            }
            6 if key[0] == b'T'
                && key[1] == b'a'
                && key[2] == b'r'
                && key[3] == b'g'
                && key[4] == b'e'
                && key[5] == b't' =>
            {
                if target_span.is_some() {
                    return None;
                }
                target_span = Some(span);
            }
            10 if crate::xml::load_u64_slice(&key[..8]) == u64::from_ne_bytes(*b"TargetMo")
                && key[8] == b'd'
                && key[9] == b'e' =>
            {
                if seen_target_mode {
                    return None;
                }
                seen_target_mode = true;
                external = span
                    .resolve(source, decoded)
                    .eq_ignore_ascii_case("External");
            }
            _ => return None,
        }
    }

    if !empty {
        pos = rels_skip_ws(bytes, pos);
        const CLOSE: &[u8] = b"</Relationship";
        if pos + CLOSE.len() >= len || bytes.at(pos..pos + CLOSE.len()) != CLOSE {
            return None;
        }
        pos = rels_skip_ws(bytes, pos + CLOSE.len());
        if pos >= len || bytes[pos] != b'>' {
            return None;
        }
        pos += 1;
    }

    let rel = match (id_span, kind_span, target_span) {
        (Some(id), Some(kind), Some(target)) => Some(RelFields {
            id,
            kind,
            target,
            external,
        }),
        _ => None,
    };
    Some((rel, pos))
}

fn rels_scan_attr_value(bytes: &[u8], mut pos: usize) -> Option<(usize, usize, bool)> {
    let len = bytes.len();
    if pos >= len {
        return None;
    }
    let quote = bytes[pos];
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    pos += 1;
    let vs = pos;
    let mut has_amp = false;
    if len - pos >= 8 {
        let q_splat = u64::from_ne_bytes([quote; 8]);
        let (chunks, _) = bytes.at(pos..).as_chunks::<8>();
        for &chunk in chunks {
            let w = u64::from_ne_bytes(chunk);
            let m = swar_eq_mask(w, q_splat)
                | swar_eq_mask(w, 0x2626_2626_2626_2626)
                | swar_eq_mask(w, 0x3C3C_3C3C_3C3C_3C3C);
            if m != 0 {
                if cfg!(target_endian = "little") {
                    pos += (m.trailing_zeros() >> 3) as usize;
                }
                break;
            }
            pos += 8;
        }
    }
    while pos < len {
        let vb = bytes[pos];
        if vb <= b'<' {
            if vb == quote {
                break;
            }
            if vb == b'&' {
                has_amp = true;
            } else if vb == b'<' {
                return None;
            }
        }
        pos += 1;
    }
    if pos >= len {
        return None;
    }
    Some((vs, pos, has_amp))
}
