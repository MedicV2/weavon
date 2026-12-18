use super::*;

/// Compact slice reference into either `source` or `arena.decoded`.
#[derive(Clone, Copy, Debug)]
pub(super) struct TextRef {
    start: u32,
    /// Low 31 bits store byte length; bit 31 is `0` for `source`, `1` for `decoded`.
    len_and_src: u32,
}

impl TextRef {
    #[inline(always)]
    pub(super) fn from_source(start: usize, len: usize) -> Self {
        Self {
            start: start as u32,
            len_and_src: len as u32,
        }
    }

    #[inline(always)]
    pub(super) fn from_decoded(start: usize, len: usize) -> Self {
        Self {
            start: start as u32,
            len_and_src: (len as u32) | DECODED_TAG,
        }
    }

    #[inline]
    pub(super) fn resolve<'a>(self, source: &'a str, decoded: &'a str) -> &'a str {
        let start = self.start as usize;
        let len = (self.len_and_src & !DECODED_TAG) as usize;
        let text = if self.len_and_src & DECODED_TAG == 0 {
            source
        } else {
            decoded
        };
        text.get(start..start + len).unwrap_or_default()
    }

    #[inline]
    fn eq_str(self, source: &str, decoded: &str, target: &str) -> bool {
        self.resolve(source, decoded) == target
    }
}

/// Interned string table for prefixes and namespace URIs.
/// Symbol `0` is always `""`; symbols `1..=16` are the fixed XML/OOXML constants.
#[derive(Clone)]
pub(super) struct StringPool {
    buf: String,
    spans: Vec<(u32, u32)>,
    buckets: Vec<u32>,
}

impl StringPool {
    pub(super) fn new() -> Self {
        let mut pool = Self {
            buf: String::with_capacity(1024),
            spans: vec![(0, 0)],
            buckets: vec![0; 64],
        };
        let fixed = [
            ("xml", XML_PREFIX_ID),
            (XML_NS_URI, XML_NS_ID),
            (R_NS_TRANSITIONAL, R_TRANS_ID),
            (R_NS_STRICT, R_STRICT_ID),
            (M_NS_TRANSITIONAL, M_TRANS_ID),
            (M_NS_STRICT, M_STRICT_ID),
            (WP_NS_TRANSITIONAL, WP_TRANS_ID),
            (WP_NS_STRICT, WP_STRICT_ID),
            (A_NS_TRANSITIONAL, A_TRANS_ID),
            (A_NS_STRICT, A_STRICT_ID),
            (PIC_NS_TRANSITIONAL, PIC_TRANS_ID),
            (PIC_NS_STRICT, PIC_STRICT_ID),
            (V_NS, V_NS_ID),
            (MC_NS, MC_NS_ID),
            (WPS_NS, WPS_NS_ID),
            (W14_NS, W14_NS_ID),
            (
                "http://schemas.microsoft.com/office/drawing/2016/SVG/main",
                SVG_NS_ID,
            ),
        ];
        for (s, expected_id) in fixed {
            let (id, _) = pool.intern(s);
            debug_assert_eq!(id, expected_id);
        }
        pool
    }

    #[inline]
    pub(super) fn get(&self, id: SymId) -> &str {
        self.spans
            .get(id as usize)
            .and_then(|&(start, len)| {
                let start = start as usize;
                self.buf.get(start..start + len as usize)
            })
            .unwrap_or_default()
    }

    pub(super) fn intern(&mut self, text: &str) -> (SymId, bool) {
        if text.is_empty() {
            return (0, false);
        }
        if self.spans.len() * 10 >= self.buckets.len() * 7 {
            self.grow_buckets();
        }
        let mask = self.buckets.len() - 1;
        let mut slot = (fnv1a(text.as_bytes()) as usize) & mask;
        loop {
            let id = self.buckets.copy_at(slot);
            if id == 0 {
                let start = self.buf.len() as u32;
                let len = text.len() as u32;
                self.buf.push_str(text);
                let new_id = self.spans.len() as u32;
                self.spans.push((start, len));
                *self.buckets.at_mut(slot) = new_id;
                return (new_id, true);
            }
            if self.get(id) == text {
                return (id, false);
            }
            slot = (slot + 1) & mask;
        }
    }

    fn grow_buckets(&mut self) {
        let new_cap = self.buckets.len() * 2;
        let mask = new_cap - 1;
        let mut new_buckets = vec![0u32; new_cap];
        for id in 1..self.spans.len() {
            let (start, len) = self.spans[id];
            let s = self.buf.at(start as usize..(start + len) as usize);
            let mut slot = (fnv1a(s.as_bytes()) as usize) & mask;
            while new_buckets.copy_at(slot) != 0 {
                slot = (slot + 1) & mask;
            }
            *new_buckets.at_mut(slot) = id as u32;
        }
        self.buckets = new_buckets;
    }
}

#[inline]
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[derive(Clone, Copy, Debug)]
pub(super) struct AttrEntry {
    pub(super) ns: SymId,
    pub(super) local: TextRef,
    pub(super) val: TextRef,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ElemData {
    pub(super) ns: SymId,
    pub(super) prefix: SymId,
    pub(super) local: TextRef,
    pub(super) attr_start: u32,
    /// Low 24 bits: attribute count; bits 24..31: [`KnownTag`]; bit 31: `xml:space="preserve"` flag.
    pub(super) attr_meta: u32,
    pub(super) raw_start: u32,
    pub(super) raw_end: u32,
    pub(super) first_child: u32,
    pub(super) next_sibling: u32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct TextData {
    pub(super) span: TextRef,
    pub(super) next_sibling: u32,
}

/// Flat node/attribute/text storage shared by [`CompactDoc`] and streaming body parsing.
pub(crate) struct Arena {
    pub(super) decoded: String,
    pub(super) pool: StringPool,
    pub(super) elems: Vec<ElemData>,
    pub(super) attrs: Vec<AttrEntry>,
    pub(super) texts: Vec<TextData>,
    pub(super) root_ns_decls: Vec<(SymId, SymId)>,
}

impl Arena {
    pub(super) fn with_capacity(est_elems: usize, est_attrs: usize, est_texts: usize) -> Self {
        Self {
            decoded: String::new(),
            pool: StringPool::new(),
            elems: Vec::with_capacity(est_elems),
            attrs: Vec::with_capacity(est_attrs),
            texts: Vec::with_capacity(est_texts),
            root_ns_decls: Vec::with_capacity(16),
        }
    }

    fn memory_bytes(&self) -> usize {
        self.decoded.len()
            + self.elems.len() * std::mem::size_of::<ElemData>()
            + self.attrs.len() * std::mem::size_of::<AttrEntry>()
            + self.texts.len() * std::mem::size_of::<TextData>()
    }

    #[inline]
    pub(super) fn clear_nodes(&mut self) {
        self.elems.clear();
        self.attrs.clear();
        self.texts.clear();
        self.decoded.clear();
    }

    #[inline]
    pub(crate) fn sym_str(&self, id: SymId) -> &str {
        self.pool.get(id)
    }

    #[inline]
    pub(crate) fn root_ns_decls(&self) -> &[(SymId, SymId)] {
        &self.root_ns_decls
    }
}

/// Compact arena-allocated XML document for fast, low-memory DOCX reading.
pub(crate) struct CompactDoc {
    source: String,
    arena: Arena,
}

impl CompactDoc {
    /// Parses owned UTF-8 XML bytes into a [`CompactDoc`] within `limits`.
    pub(crate) fn parse_bytes(bytes: Vec<u8>, limits: &XmlBudget) -> Result<Self, XmlParseError> {
        let (source, bom_len) = decode_owned_utf8(bytes)?;
        Self::parse_owned(source, bom_len, limits)
    }

    pub(crate) fn parse_owned(
        source: String,
        start_offset: usize,
        limits: &XmlBudget,
    ) -> Result<Self, XmlParseError> {
        if source.len() > MAX_INDEX {
            return Err(XmlError::DomBudget.into());
        }
        let content = source.at(start_offset..);
        if let Some((idx, ch)) = first_invalid_xml_char(content) {
            return Err(syntax_at(
                content,
                idx,
                idx + ch.len_utf8(),
                "invalid XML 1.0 character",
            )
            .into());
        }

        let left = limits.remaining();
        let est_elems = (content.len() / 32)
            .min(262_144)
            .min(left / std::mem::size_of::<ElemData>());
        let est_attrs = (content.len() / 48)
            .min(262_144)
            .min(left / std::mem::size_of::<AttrEntry>());
        let est_texts = (content.len() / 64)
            .min(131_072)
            .min(left / std::mem::size_of::<TextData>());

        let mut arena = Arena::with_capacity(est_elems, est_attrs, est_texts);
        let outcome = {
            let mut state = ParserState::new(start_offset, limits.clone());
            state.charge_dom(0, source.len())?;
            let outcome = state.parse_all(&source, &mut arena)?;
            if let ParseOutcome::Done = outcome {
                limits.commit(state.dom.used());
            }
            outcome
        };
        match outcome {
            ParseOutcome::Done => Ok(CompactDoc { source, arena }),
            ParseOutcome::HasDoctype => {
                let doc = limits.parse(source.at(start_offset..), XmlOptions::default())?;
                let compact = Self::from_xml_doc(&doc);
                let bytes = compact.arena.memory_bytes();
                if bytes > limits.remaining() {
                    return Err(XmlError::DomBudget.into());
                }
                limits.commit(bytes);
                Ok(compact)
            }
        }
    }

    fn from_xml_doc(doc: &XmlDoc) -> Self {
        let mut arena = Arena::with_capacity(64, 64, 64);

        for (prefix, uri) in &doc.root.ns_decls {
            let p_id = prefix.as_deref().map_or(0, |p| arena.pool.intern(p).0);
            let u_id = arena.pool.intern(uri).0;
            arena.root_ns_decls.push((p_id, u_id));
        }

        fn push_decoded(decoded: &mut String, s: &str) -> TextRef {
            let start = decoded.len();
            decoded.push_str(s);
            TextRef::from_decoded(start, s.len())
        }

        fn push_elem(el: &XmlElement, arena: &mut Arena) -> u32 {
            let ns = el.name.ns.as_deref().map_or(0, |s| arena.pool.intern(s).0);
            let prefix = el
                .name
                .prefix
                .as_deref()
                .map_or(0, |s| arena.pool.intern(s).0);
            let local = push_decoded(&mut arena.decoded, &el.name.local);
            let attr_start = arena.attrs.len() as u32;
            for (q, v) in &el.attrs {
                let a_ns = q.ns.as_deref().map_or(0, |s| arena.pool.intern(s).0);
                let a_local = push_decoded(&mut arena.decoded, &q.local);
                let a_val = push_decoded(&mut arena.decoded, v);
                arena.attrs.push(AttrEntry {
                    ns: a_ns,
                    local: a_local,
                    val: a_val,
                });
            }
            let attr_len = (arena.attrs.len() as u32) - attr_start;
            let known_tag = classify_local_tag(el.name.local.as_bytes());
            let id = arena.elems.len() as u32;
            arena.elems.push(ElemData {
                ns,
                prefix,
                local,
                attr_start,
                attr_meta: pack_attr_meta(attr_len, known_tag),
                raw_start: 0,
                raw_end: 0,
                first_child: NONE,
                next_sibling: NONE,
            });
            let mut last_child = NONE;
            for child in &el.children {
                let child_node = match child {
                    XmlNode::Element(c) => push_elem(c, arena),
                    XmlNode::Text(t) => {
                        let span = push_decoded(&mut arena.decoded, t);
                        let t_id = arena.texts.len() as u32;
                        arena.texts.push(TextData {
                            span,
                            next_sibling: NONE,
                        });
                        t_id | TEXT_TAG
                    }
                };
                if last_child == NONE {
                    arena.elems[id as usize].first_child = child_node;
                } else if (last_child & TEXT_TAG) == 0 {
                    arena.elems[last_child as usize].next_sibling = child_node;
                } else {
                    arena.texts[(last_child & !TEXT_TAG) as usize].next_sibling = child_node;
                }
                last_child = child_node;
            }
            id
        }

        push_elem(&doc.root, &mut arena);

        Self {
            source: String::new(),
            arena,
        }
    }

    /// Returns the root element of the document.
    #[inline]
    pub(crate) fn root(&self) -> ElemRef<'_> {
        ElemRef {
            source: &self.source,
            arena: &self.arena,
            id: 0,
        }
    }

    /// Returns a handle to the element with `id`.
    #[inline]
    pub(crate) fn elem(&self, id: ElemId) -> ElemRef<'_> {
        ElemRef {
            source: &self.source,
            arena: &self.arena,
            id,
        }
    }

    /// Returns a reference to the backing [`Arena`].
    #[inline]
    pub(crate) fn arena(&self) -> &Arena {
        &self.arena
    }

    /// Returns `true` when any element in the document has local name `local`.
    pub(crate) fn has_local(&self, local: &str) -> bool {
        self.arena
            .elems
            .iter()
            .any(|el| el.local.resolve(&self.source, &self.arena.decoded) == local)
    }
}

/// Lightweight `Copy` handle to an element inside a [`CompactDoc`] or streamed [`Arena`].
#[derive(Clone, Copy)]
pub(crate) struct ElemRef<'a> {
    pub(super) source: &'a str,
    pub(super) arena: &'a Arena,
    pub(super) id: ElemId,
}

impl<'a> ElemRef<'a> {
    #[inline]
    fn data(self) -> &'a ElemData {
        self.arena.elems.as_slice().at(self.id as usize)
    }

    /// Returns the element's numeric ID inside its [`Arena`].
    /// Returns the original element text when the parser has byte offsets.
    pub(crate) fn raw_xml(self) -> Option<&'a str> {
        let data = self.data();
        (data.raw_end > data.raw_start).then(|| {
            self.source
                .at(data.raw_start as usize..data.raw_end as usize)
        })
    }

    #[inline]
    pub(crate) fn id(self) -> ElemId {
        self.id
    }

    /// Returns the interned namespace URI ID (`0` when unqualified).
    #[inline]
    pub(crate) fn ns_id(self) -> SymId {
        self.data().ns
    }

    /// Returns the classified [`KnownTag`] of this element's local name.
    #[inline]
    pub(crate) fn known_tag(self) -> KnownTag {
        KnownTag::from_bits(((self.data().attr_meta >> KNOWN_TAG_SHIFT) & KNOWN_TAG_MASK) as u8)
    }

    /// Returns the local name of this element.
    #[inline]
    pub(crate) fn local(self) -> &'a str {
        self.data().local.resolve(self.source, &self.arena.decoded)
    }

    /// Returns `true` when this element's local name equals `target`.
    #[inline]
    pub(crate) fn local_is(self, target: &str) -> bool {
        self.data()
            .local
            .eq_str(self.source, &self.arena.decoded, target)
    }

    /// Returns the prefix of this element, if any.
    #[inline]
    pub(crate) fn prefix(self) -> Option<&'a str> {
        let p = self.data().prefix;
        (p != 0).then(|| self.arena.pool.get(p))
    }

    /// Returns the value of the first attribute with matching namespace symbol ID and local name.
    pub(crate) fn attr_ns_id(self, ns_id: SymId, local: &str) -> Option<&'a str> {
        if ns_id == 0 {
            return None;
        }
        for a in self.attribute_data() {
            if a.ns == ns_id && a.local.eq_str(self.source, &self.arena.decoded, local) {
                return Some(a.val.resolve(self.source, &self.arena.decoded));
            }
        }
        None
    }

    /// Returns the value of the first attribute with matching local name and no namespace.
    pub(crate) fn attr_unqualified(self, local: &str) -> Option<&'a str> {
        for a in self.attribute_data() {
            if a.ns == 0 && a.local.eq_str(self.source, &self.arena.decoded, local) {
                return Some(a.val.resolve(self.source, &self.arena.decoded));
            }
        }
        None
    }

    /// Returns the value of the first attribute with matching local name (ignoring namespace).
    pub(crate) fn attr_local(self, local: &str) -> Option<&'a str> {
        for a in self.attribute_data() {
            if a.local.eq_str(self.source, &self.arena.decoded, local) {
                return Some(a.val.resolve(self.source, &self.arena.decoded));
            }
        }
        None
    }

    /// WordprocessingML attribute lookup (`w:local` or unqualified fallback).
    pub(crate) fn attr_w(self, w_uri: SymId, local: &str) -> Option<&'a str> {
        let mut fallback: Option<TextRef> = None;
        for a in self.attribute_data() {
            if a.ns == w_uri && w_uri != 0 {
                if a.local.eq_str(self.source, &self.arena.decoded, local) {
                    return Some(a.val.resolve(self.source, &self.arena.decoded));
                }
            } else if a.ns == 0
                && fallback.is_none()
                && a.local.eq_str(self.source, &self.arena.decoded, local)
            {
                fallback = Some(a.val);
            }
        }
        fallback.map(|v| v.resolve(self.source, &self.arena.decoded))
    }

    /// Lookup for `w:val` (or unqualified `val`).
    pub(crate) fn attr_w_val(self, w_uri: SymId) -> Option<&'a str> {
        self.attr_w(w_uri, "val")
    }

    #[inline]
    fn attribute_data(self) -> &'a [AttrEntry] {
        let d = self.data();
        let start = d.attr_start as usize;
        let len = (d.attr_meta & ATTR_LEN_MASK) as usize;
        self.arena.attrs.get(start..start + len).unwrap_or_default()
    }

    /// Iterates `(local_name, value)` pairs for all attributes on this element.
    #[inline]
    pub(crate) fn attrs_local(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let source = self.source;
        let decoded = self.arena.decoded.as_str();
        self.attribute_data().iter().map(move |a| {
            (
                a.local.resolve(source, decoded),
                a.val.resolve(source, decoded),
            )
        })
    }

    /// Returns `true` if this element has at least one direct child element.
    pub(crate) fn has_element_children(self) -> bool {
        let mut cur = self.data().first_child;
        while cur != NONE {
            if (cur & TEXT_TAG) == 0 {
                return true;
            }
            cur = self.arena.texts.at((cur & !TEXT_TAG) as usize).next_sibling;
        }
        false
    }

    /// Iterates direct child elements of this element in document order.
    #[inline]
    pub(crate) fn elements(self) -> ElemIter<'a> {
        ElemIter {
            source: self.source,
            arena: self.arena,
            next: self.data().first_child,
        }
    }

    /// Iterates direct text child slices of this element in document order.
    #[inline]
    pub(crate) fn text_chunks(self) -> TextChunkIter<'a> {
        TextChunkIter {
            source: self.source,
            arena: self.arena,
            next: self.data().first_child,
        }
    }

    /// Returns direct text content without allocating when there are zero or one
    /// direct text children.
    #[inline]
    pub(crate) fn text_cow(self) -> Cow<'a, str> {
        let first = self.data().first_child;
        if first == NONE {
            return Cow::Borrowed("");
        }
        if (first & TEXT_TAG) != 0 {
            let td = self.arena.texts.as_slice().at((first & !TEXT_TAG) as usize);
            if td.next_sibling == NONE {
                return Cow::Borrowed(td.span.resolve(self.source, &self.arena.decoded));
            }
        }
        self.text_cow_slow()
    }

    #[cold]
    #[inline(never)]
    fn text_cow_slow(self) -> Cow<'a, str> {
        let mut it = self.text_chunks();
        let Some(first) = it.next() else {
            return Cow::Borrowed("");
        };
        let Some(second) = it.next() else {
            return Cow::Borrowed(first);
        };
        let mut out = String::with_capacity(first.len() + second.len());
        out.push_str(first);
        out.push_str(second);
        for chunk in it {
            out.push_str(chunk);
        }
        Cow::Owned(out)
    }
}

/// Iterator over direct child elements of an [`ElemRef`].
pub(crate) struct ElemIter<'a> {
    source: &'a str,
    arena: &'a Arena,
    next: u32,
}

impl<'a> Iterator for ElemIter<'a> {
    type Item = ElemRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while self.next != NONE {
            let cur = self.next;
            if (cur & TEXT_TAG) == 0 {
                self.next = self.arena.elems.as_slice().at(cur as usize).next_sibling;
                return Some(ElemRef {
                    source: self.source,
                    arena: self.arena,
                    id: cur,
                });
            }
            self.next = self
                .arena
                .texts
                .as_slice()
                .at((cur & !TEXT_TAG) as usize)
                .next_sibling;
        }
        None
    }
}

/// Iterator over direct text children of an [`ElemRef`].
pub(crate) struct TextChunkIter<'a> {
    source: &'a str,
    arena: &'a Arena,
    next: u32,
}

impl<'a> Iterator for TextChunkIter<'a> {
    type Item = &'a str;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while self.next != NONE {
            let cur = self.next;
            if (cur & TEXT_TAG) != 0 {
                let td = self.arena.texts.as_slice().at((cur & !TEXT_TAG) as usize);
                self.next = td.next_sibling;
                return Some(td.span.resolve(self.source, &self.arena.decoded));
            }
            self.next = self.arena.elems.as_slice().at(cur as usize).next_sibling;
        }
        None
    }
}
