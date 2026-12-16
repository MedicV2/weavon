//! Compact arena-backed XML 1.0 parser and DOM for the DOCX reader.
//!
//! Supports both full-document parsing ([`CompactDoc::parse_bytes`]) for small
//! OOXML parts (`styles.xml`, `numbering.xml`, `footnotes.xml`, `comments.xml`,
//! `.rels`) and single-child streaming ([`stream_docx_body`]) for
//! `word/document.xml`, reusing one tiny arena across all top-level `<w:body>`
//! children to minimize both allocations and peak heap.

use std::borrow::Cow;
use std::collections::HashSet;

pub(crate) use weavon_archive::xml::first_invalid_xml_char;
use weavon_archive::xml::{
    self, DomCharge, XmlBudget, XmlDoc, XmlElement, XmlError, XmlNode, XmlOptions, XmlParseError,
    XmlPos, check_xmlns_binding,
};
use weavon_ast::Text;

use crate::ns::{
    A_NS_STRICT, A_NS_TRANSITIONAL, M_NS_STRICT, M_NS_TRANSITIONAL, MC_NS, PIC_NS_STRICT,
    PIC_NS_TRANSITIONAL, R_NS_STRICT, R_NS_TRANSITIONAL, V_NS, W14_NS, WP_NS_STRICT,
    WP_NS_TRANSITIONAL, WPS_NS,
};

mod dom;
mod fast_para;
mod fast_scan;
mod fast_table;
mod known_tag;
mod parser;
mod stream;
mod tags;
mod text;

pub(crate) use self::dom::{Arena, CompactDoc, ElemRef};
use self::dom::{AttrEntry, ElemData, TextData, TextRef};
use self::fast_para::{scan_fast_para, scan_fast_para_runs};
use self::fast_scan::{
    FastBudget, FastBuffers, FastScan, is_wt_space_run, parse_fast_i64, scan_empty_tag,
    scan_fast_omath, scan_quoted_plain, scan_w_val_tag, scan_wt_run_close,
};
pub(crate) use self::fast_scan::{
    FastLink, FastPara, FastParaView, FastRun, FastTable, FastTableCell, FastTableRow,
    FastTableView, FastText, FastTextKind, swar_eq_mask,
};
pub(crate) use self::fast_table::look_first_row;
use self::fast_table::scan_fast_table;
pub(crate) use self::known_tag::KnownTag;
use self::known_tag::classify_local_tag;
use self::parser::{OpenFrame, ParseOutcome};
pub(crate) use self::stream::StreamError;
pub(crate) use self::stream::{BodySink, stream_docx_body};

/// Interned symbol identifier (`0` means absent / empty).
pub(crate) type SymId = u32;

/// Element identifier within an [`Arena`].
pub(crate) type ElemId = u32;

const NONE: u32 = u32::MAX;
const TEXT_TAG: u32 = 1 << 31;
const DECODED_TAG: u32 = 1 << 31;
pub(crate) const MAX_INDEX: usize = (1 << 31) - 1;
const ATTR_LEN_MASK: u32 = 0x00FF_FFFF;
const KNOWN_TAG_SHIFT: u32 = 24;
const KNOWN_TAG_MASK: u32 = 0x7F;
const ELEMENT_OVERHEAD_BYTES: usize = 64;
/// The memory of the smallest arena record. Each node of a part costs at
/// least this much besides its charged bytes.
const NODE_RECORD_BYTES: usize = std::mem::size_of::<TextData>();

#[inline(always)]
fn node_bytes(nodes: usize, bytes: usize) -> usize {
    nodes
        .saturating_mul(NODE_RECORD_BYTES)
        .saturating_add(bytes)
}

/// An upper bound of the memory that a full parse charges for each input
/// byte. The shortest element, `<a/>`, is 4 bytes and charges
/// `ELEMENT_OVERHEAD_BYTES` plus 1, which is less than 18 times its length.
/// Each node also costs one node record.
pub(crate) const FULL_PARSE_COST_PER_BYTE: usize = 18 + NODE_RECORD_BYTES / 4;
const OWN_DUPLICATE_CHECK_MAX: usize = 32;
const XML_NS_URI: &str = "http://www.w3.org/XML/1998/namespace";

#[inline(always)]
fn pack_attr_meta(attr_len: u32, tag: KnownTag) -> u32 {
    (attr_len & ATTR_LEN_MASK) | (u32::from(tag as u8) << KNOWN_TAG_SHIFT)
}

// Fixed compile-time symbol IDs pre-interned into every `StringPool`.
const XML_PREFIX_ID: SymId = 1;
const XML_NS_ID: SymId = 2;
pub(crate) const R_TRANS_ID: SymId = 3;
pub(crate) const R_STRICT_ID: SymId = 4;
pub(crate) const M_TRANS_ID: SymId = 5;
pub(crate) const M_STRICT_ID: SymId = 6;
pub(crate) const WP_TRANS_ID: SymId = 7;
pub(crate) const WP_STRICT_ID: SymId = 8;
pub(crate) const A_TRANS_ID: SymId = 9;
pub(crate) const A_STRICT_ID: SymId = 10;
pub(crate) const PIC_TRANS_ID: SymId = 11;
pub(crate) const PIC_STRICT_ID: SymId = 12;
pub(crate) const V_NS_ID: SymId = 13;
pub(crate) const MC_NS_ID: SymId = 14;
pub(crate) const WPS_NS_ID: SymId = 15;
pub(crate) const W14_NS_ID: SymId = 16;
pub(crate) const SVG_NS_ID: SymId = 17;

pub(crate) fn decode_owned_utf8(bytes: Vec<u8>) -> Result<(String, usize), XmlError> {
    let bom_len = if bytes.starts_with(b"\xEF\xBB\xBF") {
        3
    } else {
        0
    };
    match String::from_utf8(bytes) {
        Ok(s) => Ok((s, bom_len)),
        Err(err) => {
            let valid = err.utf8_error().valid_up_to();
            let raw = err.into_bytes();
            let byte = raw.get(valid).copied().unwrap_or(0);
            Err(XmlError::NotUtf8 {
                byte,
                offset: valid,
            })
        }
    }
}

struct ParserState {
    content_start: usize,
    pos: usize,
    budget: XmlBudget,
    stack: Vec<OpenFrame>,
    /// Active namespace bindings stack: `(prefix_id (0 = default), uri_id (0 = unbound))`.
    ns_bindings: Vec<(SymId, SymId)>,
    /// Dedicated fast cache for the ubiquitous `"w"` prefix: `(prefix_id, uri_id)`.
    w_binding: (SymId, SymId),
    /// Single-entry raw byte-slice prefix cache for other prefixes: `(start, end, prefix_id, uri_id)`.
    prefix_cache: (usize, usize, SymId, SymId),
    /// Reusable per-start-tag attribute staging buffer: `(key_start, key_end, key_colon, val_ref)`.
    pending_attrs: Vec<(usize, usize, usize, TextRef)>,
    /// Reusable per-start-tag resolved attribute buffer: `(ns_id, local_start, local_end, val_ref)`.
    resolved_attrs: Vec<(SymId, usize, usize, TextRef)>,
    /// Reusable per-start-tag `xmlns` declaration name spans for duplicate checking.
    attr_keys: Vec<(usize, usize)>,
    seen_root: bool,
    saw_tbl: bool,
    dom: DomCharge,
}

#[inline(always)]
fn is_xml_ws_byte(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

/// Checks whether an XML prolog before the root element contains `<!DOCTYPE`.
pub(crate) fn prolog_has_doctype(content: &str) -> bool {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut pos = 0;
    while pos < len {
        while pos < len && is_xml_ws_byte(bytes[pos]) {
            pos += 1;
        }
        if pos + 1 >= len || bytes[pos] != b'<' {
            return false;
        }
        match bytes[pos + 1] {
            b'?' => {
                let Some(rel) = content[pos + 2..].find("?>") else {
                    return false;
                };
                pos += 4 + rel;
            }
            b'!' => {
                let rest = &bytes[pos + 1..];
                if rest.starts_with(b"!--") {
                    let Some(rel) = content[pos + 4..].find("-->") else {
                        return false;
                    };
                    pos += 7 + rel;
                } else {
                    return rest.starts_with(b"!DOCTYPE");
                }
            }
            _ => return false,
        }
    }
    false
}

#[inline]
fn is_xml_whitespace(text: &str) -> bool {
    text.bytes().all(is_xml_ws_byte)
}

pub(crate) fn parse_char_ref(body: &str) -> Option<char> {
    let parsed = if let Some(hex) = body.strip_prefix('x') {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()?
    } else {
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        body.parse::<u32>().ok()?
    };
    let ch = char::from_u32(parsed)?;
    xml::is_valid_xml_char(ch).then_some(ch)
}

#[inline(always)]
fn load_u32_slice(slice: &[u8]) -> u32 {
    let arr: [u8; 4] = slice.try_into().unwrap_or([0; 4]);
    u32::from_ne_bytes(arr)
}

#[inline(always)]
pub(crate) fn load_u64_slice(slice: &[u8]) -> u64 {
    let arr: [u8; 8] = slice.try_into().unwrap_or([0; 8]);
    u64::from_ne_bytes(arr)
}

#[inline(always)]
fn eq5(bytes: &[u8], pos: usize, lit: &[u8; 5]) -> bool {
    let Some(s) = bytes.get(pos..pos + 5) else {
        return false;
    };
    load_u32_slice(&s[..4]) == load_u32_slice(&lit[..4]) && s[4] == lit[4]
}

#[inline(always)]
fn eq6(bytes: &[u8], pos: usize, lit: &[u8; 6]) -> bool {
    let Some(s) = bytes.get(pos..pos + 6) else {
        return false;
    };
    load_u32_slice(&s[..4]) == load_u32_slice(&lit[..4]) && s[4] == lit[4] && s[5] == lit[5]
}

#[inline(always)]
fn eq7(bytes: &[u8], pos: usize, lit: &[u8; 7]) -> bool {
    let Some(s) = bytes.get(pos..pos + 7) else {
        return false;
    };
    load_u32_slice(&s[..4]) == load_u32_slice(&lit[..4])
        && load_u32_slice(&s[3..7]) == load_u32_slice(&lit[3..7])
}

#[inline(always)]
fn eq8(bytes: &[u8], pos: usize, lit: &[u8; 8]) -> bool {
    let Some(s) = bytes.get(pos..pos + 8) else {
        return false;
    };
    load_u64_slice(s) == u64::from_ne_bytes(*lit)
}

#[inline(always)]
fn eq12(bytes: &[u8], pos: usize, lit: &[u8; 12]) -> bool {
    let Some(s) = bytes.get(pos..pos + 12) else {
        return false;
    };
    load_u64_slice(&s[..8]) == load_u64_slice(&lit[..8])
        && load_u32_slice(&s[8..12]) == load_u32_slice(&lit[8..12])
}

fn syntax_at(input: &str, start: usize, end: usize, detail: impl Into<Text>) -> XmlError {
    XmlError::Syntax {
        start: XmlPos::at(input, start),
        end: XmlPos::at(input, end),
        detail: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

    struct NoopSink;

    impl BodySink for NoopSink {
        type Error = ();

        fn root(&mut self, root: ElemRef<'_>, _arena: &Arena) -> Result<SymId, ()> {
            Ok(root.ns_id())
        }

        fn sect_pr(&mut self, _sect: ElemRef<'_>) {}

        fn try_fast_para(&mut self, _view: FastParaView<'_>) -> Result<bool, ()> {
            Ok(false)
        }

        fn try_fast_table(&mut self, _view: FastTableView<'_>) -> Result<bool, ()> {
            Ok(false)
        }

        fn body_child(&mut self, _child: ElemRef<'_>) -> Result<(), ()> {
            Ok(())
        }
    }

    fn stream_xml(xml: &str) -> Result<bool, StreamError<()>> {
        stream_docx_body(
            xml.as_bytes().to_vec(),
            &XmlBudget::default(),
            false,
            &mut NoopSink,
        )
    }

    #[test]
    fn rejects_undeclared_namespace_prefixes_on_elements_and_attributes() {
        let limits = XmlBudget::default();

        // Undeclared element prefix (stored).
        assert!(matches!(
            CompactDoc::parse_bytes(b"<u:root/>".to_vec(), &limits),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));

        // Undeclared attribute prefix (stored).
        assert!(matches!(
            CompactDoc::parse_bytes(b"<root u:attr=\"1\"/>".to_vec(), &limits),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));

        // Built-in `xml:` prefix is allowed without declaration.
        let doc = CompactDoc::parse_bytes(b"<root xml:space=\"preserve\"/>".to_vec(), &limits)
            .expect("built-in xml prefix");
        assert_eq!(doc.root().attr_ns_id(XML_NS_ID, "space"), Some("preserve"));

        // Undeclared prefixes inside skipped subtrees (outside `<w:body>`) are also rejected.
        let skipped_elem = format!(
            r#"<w:document xmlns:w="{W_NS}"><w:background><u:bad/></w:background><w:body/></w:document>"#
        );
        assert!(matches!(
            stream_xml(&skipped_elem),
            Err(StreamError::Xml(XmlParseError::Xml(
                XmlError::Syntax { .. }
            )))
        ));

        let skipped_attr = format!(
            r#"<w:document xmlns:w="{W_NS}"><w:background><w:child u:bad="1"/></w:background><w:body/></w:document>"#
        );
        assert!(matches!(
            stream_xml(&skipped_attr),
            Err(StreamError::Xml(XmlParseError::Xml(
                XmlError::Syntax { .. }
            )))
        ));
    }

    #[test]
    fn rejects_duplicate_resolved_attributes_in_stored_and_skipped_subtrees() {
        let limits = XmlBudget::default();

        // Two distinct prefixes bound to the same URI carrying the same local attribute name.
        let dup_stored =
            br#"<root xmlns:a="urn:same" xmlns:b="urn:same" a:k="1" b:k="2"/>"#.to_vec();
        assert!(matches!(
            CompactDoc::parse_bytes(dup_stored, &limits),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));

        // Same, with xmlns declarations appearing after the colliding attributes.
        let dup_late_ns =
            br#"<root a:k="1" b:k="2" xmlns:a="urn:same" xmlns:b="urn:same"/>"#.to_vec();
        assert!(matches!(
            CompactDoc::parse_bytes(dup_late_ns, &limits),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));

        // Same, inside a skipped non-body subtree of `stream_docx_body`.
        let dup_skipped = format!(
            r#"<w:document xmlns:w="{W_NS}"><w:background><w:child xmlns:a="urn:same" xmlns:b="urn:same" a:k="1" b:k="2"/></w:background><w:body/></w:document>"#
        );
        assert!(matches!(
            stream_xml(&dup_skipped),
            Err(StreamError::Xml(XmlParseError::Xml(
                XmlError::Syntax { .. }
            )))
        ));

        // Same local name in distinct namespaces (or unprefixed vs prefixed) is valid.
        let distinct =
            br#"<root xmlns="urn:same" xmlns:a="urn:same" xmlns:b="urn:other" k="0" a:k="1" b:k="2"/>"#
                .to_vec();
        assert!(CompactDoc::parse_bytes(distinct, &limits).is_ok());
    }

    #[test]
    fn doctype_fallback_enforces_namespace_and_duplicate_attribute_rules() {
        let limits = XmlBudget::default();

        // Undeclared element prefix after `<!DOCTYPE root>` must be rejected.
        assert!(matches!(
            CompactDoc::parse_bytes(b"<!DOCTYPE root><u:root/>".to_vec(), &limits),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));

        // Undeclared attribute prefix after `<!DOCTYPE root>` must be rejected.
        assert!(matches!(
            CompactDoc::parse_bytes(b"<!DOCTYPE root><root u:attr=\"1\"/>".to_vec(), &limits),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));

        // Duplicate expanded `(same-URI, same-local)` attributes after `<!DOCTYPE root>` must be rejected.
        assert!(matches!(
            CompactDoc::parse_bytes(
                br#"<!DOCTYPE root><root xmlns:a="urn:same" xmlns:b="urn:same" a:k="1" b:k="2"/>"#
                    .to_vec(),
                &limits,
            ),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));
        assert!(matches!(
            CompactDoc::parse_bytes(
                br#"<!DOCTYPE root><root a:k="1" b:k="2" xmlns:a="urn:same" xmlns:b="urn:same"/>"#
                    .to_vec(),
                &limits,
            ),
            Err(XmlParseError::Xml(XmlError::Syntax { .. }))
        ));

        // Built-in `xml:` prefix and distinct namespaces after `<!DOCTYPE root>` remain accepted.
        let valid = br#"<!DOCTYPE root><root xml:space="preserve" xmlns="urn:same" xmlns:a="urn:same" xmlns:b="urn:other" k="0" a:k="1" b:k="2"/>"#.to_vec();
        let doc = CompactDoc::parse_bytes(valid, &limits).expect("valid DOCTYPE document");
        assert_eq!(doc.root().attr_ns_id(XML_NS_ID, "space"), Some("preserve"));
    }

    #[test]
    fn enforces_reserved_xml_and_xmlns_namespace_binding_rules() {
        let limits = XmlBudget::default();
        let invalid_cases = [
            r#"<root xmlns:xml="urn:evil"/>"#,
            r#"<root xmlns:xml=""/>"#,
            r#"<root xmlns:xml="http://www.w3.org/2000/xmlns/"/>"#,
            r#"<root xmlns="http://www.w3.org/XML/1998/namespace"/>"#,
            r#"<root xmlns="http://www.w3.org/2000/xmlns/"/>"#,
            r#"<root xmlns:a="http://www.w3.org/XML/1998/namespace"/>"#,
            r#"<root xmlns:a="http://www.w3.org/2000/xmlns/"/>"#,
            r#"<root xmlns:xmlns="http://www.w3.org/2000/xmlns/"/>"#,
            r#"<root xmlns:xmlns="urn:evil"/>"#,
            r#"<root xmlns:xmlns=""/>"#,
        ];

        for sample in invalid_cases {
            assert!(
                matches!(
                    CompactDoc::parse_bytes(sample.as_bytes().to_vec(), &limits),
                    Err(XmlParseError::Xml(XmlError::Syntax { .. }))
                ),
                "expected syntax error in CompactDoc for {sample}"
            );
            let with_doctype = format!("<!DOCTYPE root>{sample}");
            assert!(
                matches!(
                    CompactDoc::parse_bytes(with_doctype.into_bytes(), &limits),
                    Err(XmlParseError::Xml(XmlError::Syntax { .. }))
                ),
                "expected syntax error in DOCTYPE fallback for {sample}"
            );
            let skipped = format!(
                r#"<w:document xmlns:w="{W_NS}"><w:background>{sample}</w:background><w:body/></w:document>"#
            );
            assert!(
                matches!(
                    stream_xml(&skipped),
                    Err(StreamError::Xml(XmlParseError::Xml(
                        XmlError::Syntax { .. }
                    )))
                ),
                "expected syntax error in streamed skipped subtree for {sample}"
            );
        }

        // Explicitly declaring `xmlns:xml` to its W3C-defined URI is valid.
        let valid =
            br#"<root xmlns:xml="http://www.w3.org/XML/1998/namespace" xml:space="preserve"/>"#
                .to_vec();
        let doc = CompactDoc::parse_bytes(valid, &limits).expect("valid xmlns:xml binding");
        assert_eq!(doc.root().attr_ns_id(XML_NS_ID, "space"), Some("preserve"));
    }

    #[test]
    fn enforces_max_attr_bytes_on_xml_space_preserve_fast_paths() {
        let mut limits = XmlBudget::default();
        limits.limits.max_attr_bytes = 7;

        assert!(matches!(
            CompactDoc::parse_bytes(br#"<t xml:space="preserve"/>"#.to_vec(), &limits),
            Err(XmlParseError::Xml(XmlError::EntityBudget))
        ));

        let fused = format!(
            r#"<w:document xmlns:w="{W_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">hi</w:t></w:r></w:p></w:body></w:document>"#
        );
        assert!(matches!(
            CompactDoc::parse_bytes(fused.as_bytes().to_vec(), &limits),
            Err(XmlParseError::Xml(XmlError::EntityBudget))
        ));

        limits.limits.max_attr_bytes = 8;
        let doc = CompactDoc::parse_bytes(br#"<t xml:space="preserve"/>"#.to_vec(), &limits)
            .expect("exact 8-byte xml:space=preserve fits");
        assert_eq!(doc.root().attr_ns_id(XML_NS_ID, "space"), Some("preserve"));
    }

    #[test]
    fn fast_table_scanner_aborts_immediately_when_xml_budget_exceeded() {
        // Build a large table (50,000 cells) and scan with a 50-node XML budget;
        // `scan_fast_table` must abort incrementally before allocating cells/runs.
        let mut tbl = String::from("<w:tbl>");
        for _ in 0..5_000 {
            tbl.push_str("<w:tr>");
            for _ in 0..10 {
                tbl.push_str("<w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc>");
            }
            tbl.push_str("</w:tr>");
        }
        tbl.push_str("</w:tbl>");
        let scan = FastScan {
            source: &tbl,
            r_bound: false,
            m_bound: false,
            max_attr_bytes: 1024,
        };
        let mut out = FastBuffers::new();
        let err = scan_fast_table(scan, 0, FastBudget::new(50, 1024 * 1024), &mut out);
        assert!(matches!(err, Err(XmlError::DomBudget)));
        assert!(
            out.cells.len() <= 20 && out.runs.len() <= 20,
            "scanner allocated too eagerly before budget abort: cells={}, runs={}",
            out.cells.len(),
            out.runs.len()
        );
    }
}
