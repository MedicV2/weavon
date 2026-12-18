//! OOXML namespace resolution following Pandoc's dynamic root `w` prefix rule.

use crate::xml::{
    A_STRICT_ID, A_TRANS_ID, Arena, CompactDoc, ElemRef, KnownTag, M_STRICT_ID, M_TRANS_ID,
    MC_NS_ID, PIC_STRICT_ID, PIC_TRANS_ID, R_STRICT_ID, R_TRANS_ID, SymId, V_NS_ID, W14_NS_ID,
    WP_STRICT_ID, WP_TRANS_ID, WPS_NS_ID,
};

/// Standard Transitional OOXML relationship namespace URI.
pub(crate) const R_NS_TRANSITIONAL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// Strict OOXML relationship namespace URI.
pub(crate) const R_NS_STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

pub(crate) use weavon_archive::omml::{M_NS_STRICT, M_NS_TRANSITIONAL};

/// DrawingML wordprocessingDrawing namespaces.
pub(crate) const WP_NS_TRANSITIONAL: &str =
    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub(crate) const WP_NS_STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing";

/// DrawingML main namespaces.
pub(crate) const A_NS_TRANSITIONAL: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub(crate) const A_NS_STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/main";

/// DrawingML picture namespaces.
pub(crate) const PIC_NS_TRANSITIONAL: &str =
    "http://schemas.openxmlformats.org/drawingml/2006/picture";
pub(crate) const PIC_NS_STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/picture";

/// VML namespace.
pub(crate) const V_NS: &str = "urn:schemas-microsoft-com:vml";
/// Markup Compatibility namespace.
pub(crate) const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
/// WordprocessingShape namespace.
pub(crate) const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
/// Word 2010 extensions namespace (e.g. `w14:checkbox`).
pub(crate) const W14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";

/// Namespace context extracted from an OOXML part's root element.
///
/// Standard OOXML namespace URIs are pre-interned at fixed [`SymId`] constants,
/// and dynamic root bindings (`w`, `r`, `m`) are stored as `u32` IDs so every
/// namespace check is an integer comparison with zero allocations.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DocxNs {
    /// Interned URI bound to the `w` prefix on the part's root element (`0` if absent).
    pub w_uri: SymId,
    /// Interned URI bound to the `r` prefix on the part's root element (`0` if absent).
    pub r_uri: SymId,
    /// Interned URI bound to the `m` prefix on the part's root element (`0` if absent).
    pub m_uri: SymId,
}

impl DocxNs {
    /// Extracts dynamic root prefix bindings from an [`Arena`].
    pub(crate) fn from_arena(arena: &Arena) -> Self {
        let mut w_uri = 0;
        let mut r_uri = 0;
        let mut m_uri = 0;
        for &(prefix_id, uri_id) in arena.root_ns_decls() {
            if prefix_id == 0 {
                continue;
            }
            weavon_ast::match_name! { arena.sym_str(prefix_id),
                "w" => w_uri = uri_id,
                "r" => r_uri = uri_id,
                "m" => m_uri = uri_id,
                _ => {}
            }
        }
        Self {
            w_uri,
            r_uri,
            m_uri,
        }
    }

    /// Extracts dynamic root prefix bindings from a [`CompactDoc`].
    pub(crate) fn from_doc(doc: &CompactDoc) -> Self {
        Self::from_arena(doc.arena())
    }

    /// Returns `true` if `el` is a WordprocessingML element with local name `local`.
    #[inline]
    pub(crate) fn is_w(&self, el: ElemRef<'_>, local: &str) -> bool {
        self.w_uri != 0 && el.ns_id() == self.w_uri && el.local_is(local)
    }

    /// Returns `true` if `el` is a WordprocessingML element matching [`KnownTag`].
    #[inline]
    pub(crate) fn is_w_tag(&self, el: ElemRef<'_>, tag: KnownTag) -> bool {
        self.w_uri != 0 && el.ns_id() == self.w_uri && el.known_tag() == tag
    }

    /// Returns `true` if `el` is in the WordprocessingML namespace.
    #[inline]
    pub(crate) fn in_w(&self, el: ElemRef<'_>) -> bool {
        self.w_uri != 0 && el.ns_id() == self.w_uri
    }

    /// Returns the first direct WordprocessingML child with local name `local`.
    #[inline]
    pub(crate) fn w_child<'a>(&self, el: ElemRef<'a>, local: &str) -> Option<ElemRef<'a>> {
        if self.w_uri == 0 {
            return None;
        }
        el.elements()
            .find(|&c| c.ns_id() == self.w_uri && c.local_is(local))
    }

    /// Returns the first direct WordprocessingML child matching [`KnownTag`].
    #[inline]
    pub(crate) fn w_child_tag<'a>(&self, el: ElemRef<'a>, tag: KnownTag) -> Option<ElemRef<'a>> {
        if self.w_uri == 0 {
            return None;
        }
        el.elements()
            .find(|&c| c.ns_id() == self.w_uri && c.known_tag() == tag)
    }

    /// Iterates direct WordprocessingML children with local name `local`.
    #[inline]
    pub(crate) fn w_children<'a>(
        &self,
        el: ElemRef<'a>,
        local: &'a str,
    ) -> impl Iterator<Item = ElemRef<'a>> + use<'a> {
        let w_uri = self.w_uri;
        el.elements()
            .filter(move |&c| w_uri != 0 && c.ns_id() == w_uri && c.local_is(local))
    }

    /// Reads a WordprocessingML attribute (`w:local`), also accepting an
    /// unqualified attribute of the same local name when absent.
    #[inline]
    pub(crate) fn w_attr<'a>(&self, el: ElemRef<'a>, local: &str) -> Option<&'a str> {
        el.attr_w(self.w_uri, local)
    }

    /// Reads the ubiquitous `w:val` (or unqualified `val`) attribute.
    #[inline]
    pub(crate) fn w_attr_val<'a>(&self, el: ElemRef<'a>) -> Option<&'a str> {
        el.attr_w_val(self.w_uri)
    }

    /// Reads an `r:local` relationship attribute (matching root `r` URI,
    /// Transitional, or Strict relationship namespace).
    #[inline]
    pub(crate) fn r_attr<'a>(&self, el: ElemRef<'a>, local: &str) -> Option<&'a str> {
        if self.r_uri != 0
            && let Some(val) = el.attr_ns_id(self.r_uri, local)
        {
            return Some(val);
        }
        el.attr_ns_id(R_TRANS_ID, local)
            .or_else(|| el.attr_ns_id(R_STRICT_ID, local))
    }

    /// Returns `true` if `el` is in the OMML math namespace.
    #[inline]
    pub(crate) fn in_m(&self, el: ElemRef<'_>) -> bool {
        let ns = el.ns_id();
        ns != 0 && (ns == M_TRANS_ID || ns == M_STRICT_ID || ns == self.m_uri)
    }

    /// Reads an `m:local` attribute (or unqualified fallback).
    #[inline]
    pub(crate) fn m_attr<'a>(&self, el: ElemRef<'a>, local: &str) -> Option<&'a str> {
        if self.m_uri != 0
            && let Some(val) = el.attr_ns_id(self.m_uri, local)
        {
            return Some(val);
        }
        el.attr_ns_id(M_TRANS_ID, local)
            .or_else(|| el.attr_ns_id(M_STRICT_ID, local))
            .or_else(|| el.attr_unqualified(local))
    }

    /// Parses an OOXML boolean toggle element (`<w:b/>` => `true`, `val="0"|"false"|"off"|"none"` => `false`).
    #[inline]
    pub(crate) fn toggle_val(&self, el: ElemRef<'_>) -> bool {
        match self.w_attr_val(el) {
            None => true,
            Some(v) => {
                !(v == "0"
                    || v.eq_ignore_ascii_case("false")
                    || v.eq_ignore_ascii_case("off")
                    || v.eq_ignore_ascii_case("none"))
            }
        }
    }

    /// Returns `true` if `el` is a DrawingML `wp:*` element with `local`.
    #[inline]
    pub(crate) fn is_wp(&self, el: ElemRef<'_>, local: &str) -> bool {
        let ns = el.ns_id();
        (ns == WP_TRANS_ID || ns == WP_STRICT_ID) && el.local_is(local)
    }

    /// Returns `true` if `el` is a DrawingML `a:*` element with `local`.
    #[inline]
    pub(crate) fn is_a(&self, el: ElemRef<'_>, local: &str) -> bool {
        let ns = el.ns_id();
        (ns == A_TRANS_ID || ns == A_STRICT_ID) && el.local_is(local)
    }

    /// Returns `true` if `el` is a DrawingML `pic:*` element with `local`.
    #[inline]
    pub(crate) fn is_pic(&self, el: ElemRef<'_>, local: &str) -> bool {
        let ns = el.ns_id();
        (ns == PIC_TRANS_ID || ns == PIC_STRICT_ID) && el.local_is(local)
    }

    /// Returns `true` if `el` is a VML `v:*` element with `local`.
    #[inline]
    pub(crate) fn is_v(&self, el: ElemRef<'_>, local: &str) -> bool {
        el.ns_id() == V_NS_ID && el.local_is(local)
    }

    /// Returns `true` if `el` is a Markup Compatibility `mc:*` element with `local`.
    #[inline]
    pub(crate) fn is_mc(&self, el: ElemRef<'_>, local: &str) -> bool {
        el.ns_id() == MC_NS_ID && el.local_is(local)
    }

    /// Returns `true` if `el` is a WordprocessingShape `wps:*` element with `local`.
    #[inline]
    pub(crate) fn is_wps(&self, el: ElemRef<'_>, local: &str) -> bool {
        el.ns_id() == WPS_NS_ID && el.local_is(local)
    }

    /// Returns `true` if `el` is a Word 2010 `w14:*` element with `local`.
    #[inline]
    pub(crate) fn is_w14(&self, el: ElemRef<'_>, local: &str) -> bool {
        el.ns_id() == W14_NS_ID && el.local_is(local)
    }
}
