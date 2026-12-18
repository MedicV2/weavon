use super::*;
use weavon_ast::slicing::EditExt as _;

/// Parsed header and DOM budget delta for a direct zero-arena `<w:p>` paragraph.
pub(crate) struct FastPara {
    pub raw_start: usize,
    pub raw_end: usize,
    pub style_start: u32,
    pub style_len: u32,
    pub num_id_start: u32,
    pub num_id_len: u32,
    pub ilvl: i64,
    pub has_num_pr: bool,
    pub add_nodes: usize,
    pub add_bytes: usize,
}

/// One hyperlink run inside a direct zero-arena `<w:p>` paragraph.
#[derive(Clone, Copy)]
pub(crate) struct FastLink {
    pub rid_start: u32,
    pub rid_len: u32,
    pub tip_start: u32,
    pub tip_len: u32,
    pub style_start: u32,
    pub style_len: u32,
    pub text_start: u32,
    pub text_len_and_flags: u32,
}

/// Formatting variant of an unstyled direct zero-arena text run.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FastTextKind {
    Plain,
    Bold,
    Italic,
}

/// One inline element inside a direct zero-arena `<w:p>` paragraph (20 bytes).
#[derive(Clone, Copy)]
pub(crate) enum FastRun {
    Text {
        kind: FastTextKind,
        text_start: u32,
        text_len_and_flags: u32,
    },
    Styled {
        style_start: u32,
        style_len: u32,
        text_start: u32,
        text_len_and_flags: u32,
    },
    Space,
    LineBreak,
    Hyperlink(u32),
    Bookmark {
        name_start: u32,
        name_len: u32,
    },
    FootnoteRef {
        id_start: u32,
        id_len: u32,
    },
    EndnoteRef {
        id_start: u32,
        id_len: u32,
    },
    OMath {
        start: u32,
        end: u32,
    },
}

impl FastRun {
    const ASCII_BIT: u32 = 1 << 31;
    const DECODED_BIT: u32 = 1 << 30;
    const LEN_MASK: u32 = (1 << 30) - 1;

    #[inline(always)]
    pub(crate) fn pack_len_flags(len: usize, is_ascii: bool, is_decoded: bool) -> u32 {
        (len as u32 & Self::LEN_MASK)
            | if is_ascii { Self::ASCII_BIT } else { 0 }
            | if is_decoded { Self::DECODED_BIT } else { 0 }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FastText<'s> {
    pub source: &'s str,
    pub decoded: &'s str,
    pub links: &'s [FastLink],
}

impl<'s> FastText<'s> {
    #[inline(always)]
    pub(crate) fn text(self, text_start: u32, len_and_flags: u32) -> (&'s str, bool) {
        let start = text_start as usize;
        let len = (len_and_flags & FastRun::LEN_MASK) as usize;
        let buf = if (len_and_flags & FastRun::DECODED_BIT) == 0 {
            self.source
        } else {
            self.decoded
        };
        (
            buf.at(start..start + len),
            (len_and_flags & FastRun::ASCII_BIT) != 0,
        )
    }

    #[inline(always)]
    pub(crate) fn slice(self, start: u32, len: u32) -> &'s str {
        let start = start as usize;
        self.source.at(start..start + len as usize)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FastParaView<'s> {
    pub para: &'s FastPara,
    pub runs: &'s [FastRun],
    pub text: FastText<'s>,
}

#[derive(Clone, Copy)]
pub(crate) struct FastTableView<'s> {
    pub table: &'s FastTable,
    pub grid_widths: &'s [f64],
    pub rows: &'s [FastTableRow],
    pub cells: &'s [FastTableCell],
    pub runs: &'s [FastRun],
    pub text: FastText<'s>,
}

/// Parsed header and DOM budget delta for a direct zero-arena `<w:tbl>` table.
pub(crate) struct FastTable {
    pub raw_end: usize,
    pub tbl_look_first_row: bool,
    pub grid_widths_valid: bool,
    pub add_nodes: usize,
    pub add_bytes: usize,
}

/// One row inside a direct zero-arena `<w:tbl>`.
#[derive(Clone, Copy)]
pub(crate) struct FastTableRow {
    pub is_header: bool,
    pub cell_start: u32,
    pub cell_end: u32,
}

/// One single-paragraph cell inside a direct zero-arena `<w:tbl>`.
#[derive(Clone, Copy)]
pub(crate) struct FastTableCell {
    pub align: weavon_ast::Alignment,
    pub style_start: u32,
    pub style_len: u32,
    pub run_start: u32,
    pub run_end: u32,
}

#[inline(always)]
pub(super) fn is_wt_space_run(bytes: &[u8], pos: usize) -> bool {
    let Some(s) = bytes.get(pos..pos + 39) else {
        return false;
    };
    s[26] == b' '
        && load_u64_slice(&s[..8]) == u64::from_ne_bytes(*b"<w:t xml")
        && load_u64_slice(&s[8..16]) == u64::from_ne_bytes(*b":space=\"")
        && load_u64_slice(&s[16..24]) == u64::from_ne_bytes(*b"preserve")
        && load_u64_slice(&s[24..32]) == u64::from_ne_bytes(*b"\"> </w:t")
        && load_u64_slice(&s[31..39]) == u64::from_ne_bytes(*b"t></w:r>")
}

#[inline(always)]
pub(crate) fn swar_eq_mask(w: u64, splat: u64) -> u64 {
    let x = w ^ splat;
    x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080
}

/// `(text_start, text_len, len_flags, has_space_attr, after_r_close)` from [`scan_wt_run_close`].
type FastWtRun = (usize, usize, u32, bool, usize);

/// Scans `<w:t xml:space="preserve">TEXT</w:t></w:r>` or `<w:t>TEXT</w:t></w:r>` with 8-byte SWAR,
/// decoding predefined/numeric XML entities into `decoded` when present.
/// Returns `(text_start, text_len, len_flags, has_space_attr, after_r_close)`.
pub(super) fn scan_wt_run_close(
    source: &str,
    pos: usize,
    decoded: &mut String,
    max_decoded: usize,
) -> Result<Option<FastWtRun>, XmlError> {
    let bytes = source.as_bytes();
    const WT_PRESERVE_LEN: usize = 26; // b"<w:t xml:space=\"preserve\">"
    let (start, has_space_attr) = if let Some(head) = bytes.get(pos..pos + WT_PRESERVE_LEN)
        && load_u64_slice(&head[..8]) == u64::from_ne_bytes(*b"<w:t xml")
        && load_u64_slice(&head[8..16]) == u64::from_ne_bytes(*b":space=\"")
        && load_u64_slice(&head[16..24]) == u64::from_ne_bytes(*b"preserve")
        && head[24] == b'"'
        && head[25] == b'>'
    {
        (pos + WT_PRESERVE_LEN, true)
    } else if eq5(bytes, pos, b"<w:t>") {
        (pos + 5, false)
    } else {
        return Ok(None);
    };

    let len = bytes.len();
    let mut p = start;
    let mut non_ascii: u64 = 0;
    if len - p >= 8 {
        let (chunks, _) = bytes.at(p..).as_chunks::<8>();
        for &chunk in chunks {
            let w = u64::from_ne_bytes(chunk);
            let m = swar_eq_mask(w, 0x3C3C_3C3C_3C3C_3C3C)
                | swar_eq_mask(w, 0x2626_2626_2626_2626)
                | swar_eq_mask(w, 0x0D0D_0D0D_0D0D_0D0D);
            if m != 0 {
                if cfg!(target_endian = "little") {
                    let k = (m.trailing_zeros() >> 3) as usize;
                    if k > 0 {
                        let mask = (1u64 << (k * 8)) - 1;
                        non_ascii |= w & mask & 0x8080_8080_8080_8080;
                    }
                    p += k;
                }
                break;
            }
            non_ascii |= w & 0x8080_8080_8080_8080;
            p += 8;
        }
    }
    while p < len {
        let b = bytes[p];
        if b <= b'<' {
            if b == b'<' {
                if eq12(bytes, p, b"</w:t></w:r>") {
                    let tl = p - start;
                    return Ok((tl <= FastRun::LEN_MASK as usize).then_some((
                        start,
                        tl,
                        FastRun::pack_len_flags(tl, non_ascii == 0, false),
                        has_space_attr,
                        p + 12,
                    )));
                }
                return Ok(None);
            }
            if b == b'&' {
                return scan_wt_run_close_entities(
                    source,
                    start,
                    p,
                    non_ascii,
                    has_space_attr,
                    decoded,
                    max_decoded,
                );
            }
            if b == b'\r' {
                return Ok(None);
            }
        } else if b >= 0x80 {
            non_ascii = 1;
        }
        p += 1;
    }
    Ok(None)
}

/// Entity-decoding slow tail for [`scan_wt_run_close`] so runs containing `&quot;`,
/// `&amp;`, `&lt;`, `&gt;`, `&apos;`, or numeric character references stay on
/// the zero-arena fast path.
fn scan_wt_run_close_entities(
    source: &str,
    start: usize,
    mut p: usize,
    mut non_ascii: u64,
    has_space_attr: bool,
    decoded: &mut String,
    max_decoded: usize,
) -> Result<Option<FastWtRun>, XmlError> {
    let bytes = source.as_bytes();
    let dec_start = decoded.len();
    if p > start {
        if p - start > max_decoded {
            return Err(XmlError::DomBudget);
        }
        decoded.push_str(source.at(start..p));
    }
    let len = bytes.len();
    let mut copy_start = p;
    while p < len {
        let b = bytes[p];
        if b <= b'<' {
            if b == b'<' {
                if eq12(bytes, p, b"</w:t></w:r>") {
                    if p > copy_start {
                        if (decoded.len() - dec_start).saturating_add(p - copy_start) > max_decoded
                        {
                            decoded.truncate_at(dec_start);
                            return Err(XmlError::DomBudget);
                        }
                        decoded.push_str(source.at(copy_start..p));
                    }
                    let tl = decoded.len() - dec_start;
                    if decoded.len() > MAX_INDEX || tl > FastRun::LEN_MASK as usize {
                        decoded.truncate_at(dec_start);
                        return Ok(None);
                    }
                    return Ok(Some((
                        dec_start,
                        tl,
                        FastRun::pack_len_flags(tl, non_ascii == 0, true),
                        has_space_attr,
                        p + 12,
                    )));
                }
                decoded.truncate_at(dec_start);
                return Ok(None);
            }
            if b == b'&' {
                if p > copy_start {
                    if (decoded.len() - dec_start).saturating_add(p - copy_start) > max_decoded {
                        decoded.truncate_at(dec_start);
                        return Err(XmlError::DomBudget);
                    }
                    decoded.push_str(source.at(copy_start..p));
                }
                let semi_limit = (p + 32).min(len);
                let mut semi = p + 1;
                while semi < semi_limit && bytes[semi] != b';' {
                    if bytes[semi] == b'<' || bytes[semi] == b'&' {
                        decoded.truncate_at(dec_start);
                        return Ok(None);
                    }
                    semi += 1;
                }
                if semi >= semi_limit || bytes[semi] != b';' {
                    decoded.truncate_at(dec_start);
                    return Ok(None);
                }
                let name = source.at(p + 1..semi);
                let Some(Ok(ch)) = xml_scan::predefined_or_char_reference(name) else {
                    decoded.truncate_at(dec_start);
                    return Ok(None);
                };
                if !ch.is_ascii() {
                    non_ascii = 1;
                }
                if (decoded.len() - dec_start).saturating_add(ch.len_utf8()) > max_decoded {
                    decoded.truncate_at(dec_start);
                    return Err(XmlError::DomBudget);
                }
                decoded.push(ch);
                p = semi + 1;
                copy_start = p;
                continue;
            }
            if b == b'\r' {
                decoded.truncate_at(dec_start);
                return Ok(None);
            }
        } else if b >= 0x80 {
            non_ascii = 1;
        }
        p += 1;
    }
    decoded.truncate_at(dec_start);
    Ok(None)
}

/// Scans `<w:TAG w:val="..." />` or `<w:TAG w:val="..."/>` given `prefix = b"<w:TAG w:val=\""`.
pub(super) fn scan_w_val_tag(
    bytes: &[u8],
    pos: usize,
    prefix: &[u8],
    max_attr_bytes: usize,
) -> Option<(usize, usize, usize)> {
    let val_start = pos + prefix.len();
    let head = bytes.get(pos..val_start)?;
    let mut k = 0;
    while k < prefix.len() {
        if head[k] != prefix[k] {
            return None;
        }
        k += 1;
    }
    let (val_len, after) = scan_quoted_plain(bytes, val_start, max_attr_bytes)?;
    let tail = bytes.get(after..)?;
    if tail.len() >= 2 && tail[0] == b'/' && tail[1] == b'>' {
        Some((val_start, val_len, after + 2))
    } else if tail.len() >= 3 && tail[0] == b' ' && tail[1] == b'/' && tail[2] == b'>' {
        Some((val_start, val_len, after + 3))
    } else {
        None
    }
}

pub(super) fn scan_empty_tag(bytes: &[u8], pos: usize, open: &[u8]) -> Option<usize> {
    let after = pos + open.len();
    let head = bytes.get(pos..after)?;
    let mut k = 0;
    while k < open.len() {
        if head[k] != open[k] {
            return None;
        }
        k += 1;
    }
    let tail = bytes.get(after..)?;
    if tail.len() >= 2 && tail[0] == b'/' && tail[1] == b'>' {
        Some(after + 2)
    } else if tail.len() >= 3 && tail[0] == b' ' && tail[1] == b'/' && tail[2] == b'>' {
        Some(after + 3)
    } else {
        None
    }
}

pub(super) fn scan_quoted_plain(
    bytes: &[u8],
    val_start: usize,
    max_attr_bytes: usize,
) -> Option<(usize, usize)> {
    let len = bytes.len();
    let mut p = val_start;
    while p < len {
        let b = bytes[p];
        if b <= b'<' {
            if b == b'"' {
                let val_len = p - val_start;
                return (val_len <= max_attr_bytes).then_some((val_len, p + 1));
            }
            if b == b'&' || b == b'<' {
                return None;
            }
        }
        p += 1;
    }
    None
}

#[inline]
pub(super) fn parse_fast_i64(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || bytes.len() > 18 {
        return None;
    }
    let (neg, digits) = if bytes[0] == b'-' {
        (true, bytes.at(1..))
    } else {
        (false, bytes)
    };
    if digits.is_empty() {
        return None;
    }
    let mut val = 0i64;
    for &b in digits {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        val = val * 10 + i64::from(d);
    }
    Some(if neg { -val } else { val })
}

/// Scans a simple `<m:oMath>...</m:oMath>` containing only `<m:r>[<m:rPr><m:sty m:val="..."/></m:rPr>]<m:t>TEXT</m:t></m:r>`.
/// Returns `(body_start, body_end, after_close, add_nodes, add_bytes)`.
pub(super) fn scan_fast_omath(
    bytes: &[u8],
    pos: usize,
    max_attr_bytes: usize,
) -> Option<(usize, usize, usize, usize, usize)> {
    // Expect `<m:oMath>` (9 bytes)
    if !(eq8(bytes, pos, b"<m:oMath") && bytes.get(pos + 8) == Some(&b'>')) {
        return None;
    }
    let body_start = pos + 9;
    let mut p = body_start;
    let len = bytes.len();
    let mut add_nodes = 1usize; // `<m:oMath>`
    let mut add_bytes = ELEMENT_OVERHEAD_BYTES + 5;
    while p < len {
        if eq8(bytes, p, b"</m:oMat") && bytes.get(p + 8..p + 10) == Some(b"h>") {
            return Some((body_start, p, p + 10, add_nodes, add_bytes));
        }
        if !eq5(bytes, p, b"<m:r>") {
            return None;
        }
        p += 5;
        add_nodes += 1;
        add_bytes += ELEMENT_OVERHEAD_BYTES + 1;
        if eq7(bytes, p, b"<m:rPr>") {
            p += 7;
            add_nodes += 1;
            add_bytes += ELEMENT_OVERHEAD_BYTES + 3;
            let (_, vl, next) = scan_w_val_tag(bytes, p, b"<m:sty m:val=\"", max_attr_bytes)?;
            add_nodes += 2;
            add_bytes += ELEMENT_OVERHEAD_BYTES + 3 + 5 + vl;
            p = next;
            if !eq8(bytes, p, b"</m:rPr>") {
                return None;
            }
            p += 8;
        }
        let has_space_attr = if eq5(bytes, p, b"<m:t>") {
            p += 5;
            false
        } else if bytes.get(p..p + 26) == Some(b"<m:t xml:space=\"preserve\">") {
            p += 26;
            true
        } else {
            return None;
        };
        let ts = p;
        while p < len {
            let b = bytes[p];
            if b <= b'<' {
                if b == b'<' {
                    break;
                }
                if b == b'&' || b == b'\r' {
                    return None;
                }
            }
            p += 1;
        }
        if !eq12(bytes, p, b"</m:t></m:r>") {
            return None;
        }
        let tl = p - ts;
        add_nodes += 1 + usize::from(has_space_attr) + usize::from(tl > 0);
        add_bytes += ELEMENT_OVERHEAD_BYTES + 1 + if has_space_attr { 9 + 8 } else { 0 } + tl;
        p += 12;
    }
    None
}

#[derive(Clone, Copy)]
pub(super) struct FastScan<'s> {
    pub(super) source: &'s str,
    pub(super) r_bound: bool,
    pub(super) m_bound: bool,
    pub(super) max_attr_bytes: usize,
}

impl<'s> FastScan<'s> {
    #[inline(always)]
    pub(super) fn bytes(self) -> &'s [u8] {
        self.source.as_bytes()
    }
}

pub(super) struct FastBudget {
    pub(super) nodes: usize,
    pub(super) bytes: usize,
    max_nodes: usize,
    max_bytes: usize,
}

impl FastBudget {
    pub(super) fn new(max_nodes: usize, max_bytes: usize) -> Self {
        Self {
            nodes: 0,
            bytes: 0,
            max_nodes,
            max_bytes,
        }
    }

    #[inline(always)]
    pub(super) fn add(&mut self, nodes: usize, bytes: usize) {
        self.nodes += nodes;
        self.bytes += bytes;
    }

    #[inline(always)]
    pub(super) fn check(&self) -> Result<(), XmlError> {
        if self.nodes > self.max_nodes || self.bytes > self.max_bytes {
            return Err(XmlError::DomBudget);
        }
        Ok(())
    }

    #[inline(always)]
    pub(super) fn bytes_left(&self) -> usize {
        self.max_bytes.saturating_sub(self.bytes)
    }
}

pub(super) struct FastBuffers {
    pub(super) runs: Vec<FastRun>,
    pub(super) links: Vec<FastLink>,
    pub(super) decoded: String,
    pub(super) grid_widths: Vec<f64>,
    pub(super) rows: Vec<FastTableRow>,
    pub(super) cells: Vec<FastTableCell>,
}

impl FastBuffers {
    pub(super) fn new() -> Self {
        Self {
            runs: Vec::with_capacity(64),
            links: Vec::with_capacity(8),
            decoded: String::with_capacity(256),
            grid_widths: Vec::with_capacity(8),
            rows: Vec::with_capacity(8),
            cells: Vec::with_capacity(32),
        }
    }

    pub(super) fn clear(&mut self) {
        self.grid_widths.clear();
        self.rows.clear();
        self.cells.clear();
        self.runs.clear();
        self.links.clear();
        self.decoded.clear();
    }

    pub(super) fn text<'s>(&'s self, source: &'s str) -> FastText<'s> {
        FastText {
            source,
            decoded: &self.decoded,
            links: &self.links,
        }
    }
}
