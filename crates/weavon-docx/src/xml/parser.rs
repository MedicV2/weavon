use super::*;
use weavon_core::shared::text_from;

pub(super) enum ParseOutcome {
    Done,
    HasDoctype,
}

pub(super) struct OpenFrame {
    /// Element index in `arena.elems`, or `NONE` when skipping (streaming outside body).
    pub(super) elem_id: u32,
    pub(super) raw_start: usize,
    pub(super) raw_end: usize,
    pub(super) last_child: u32,
    pub(super) last_is_text: bool,
    pub(super) ns_decl_count: u32,
}

impl ParserState {
    pub(super) fn new(content_start: usize, budget: XmlBudget) -> Self {
        let mut ns_bindings = Vec::with_capacity(32);
        ns_bindings.push((XML_PREFIX_ID, XML_NS_ID));
        Self {
            content_start,
            pos: content_start,
            dom: DomCharge::new(&budget),
            budget,
            stack: Vec::with_capacity(32),
            ns_bindings,
            w_binding: (0, 0),
            prefix_cache: (0, 0, 0, 0),
            pending_attrs: Vec::with_capacity(16),
            resolved_attrs: Vec::with_capacity(16),
            attr_keys: Vec::with_capacity(16),
            seen_root: false,
            saw_tbl: false,
        }
    }

    #[inline]
    pub(super) fn syntax(
        &self,
        source: &str,
        start: usize,
        end: usize,
        detail: impl Into<Text>,
    ) -> XmlError {
        let content = source.at(self.content_start..);
        syntax_at(
            content,
            start.saturating_sub(self.content_start),
            end.saturating_sub(self.content_start),
            detail,
        )
    }

    #[inline]
    pub(super) fn unknown_entity(
        &self,
        source: &str,
        start: usize,
        end: usize,
        name: &str,
    ) -> XmlError {
        let content = source.at(self.content_start..);
        XmlError::UnknownEntity {
            start: XmlPos::at(content, start.saturating_sub(self.content_start)),
            end: XmlPos::at(content, end.saturating_sub(self.content_start)),
            name: text_from(name),
        }
    }

    #[inline(always)]
    pub(super) fn charge_dom(&mut self, nodes: usize, bytes: usize) -> Result<(), XmlError> {
        self.dom.charge(node_bytes(nodes, bytes))
    }

    #[inline]
    pub(super) fn intern_charged(&mut self, arena: &mut Arena, s: &str) -> Result<SymId, XmlError> {
        let (id, is_new) = arena.pool.intern(s);
        if is_new {
            self.charge_dom(0, s.len())?;
        }
        Ok(id)
    }

    #[inline]
    pub(super) fn intern_text_ref(
        &mut self,
        source: &str,
        arena: &mut Arena,
        val_ref: TextRef,
    ) -> Result<SymId, XmlError> {
        let s = val_ref.resolve(source, &arena.decoded);
        let (id, is_new) = arena.pool.intern(s);
        let added = s.len();
        if is_new {
            self.charge_dom(0, added)?;
        }
        Ok(id)
    }

    #[inline(always)]
    pub(super) fn resolve_prefix_slice(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
        start: usize,
        end: usize,
    ) -> Result<(SymId, SymId), XmlError> {
        let bytes = source.as_bytes();
        let Some(prefix) = bytes.get(start..end).filter(|p| !p.is_empty()) else {
            return Err(self.syntax(source, tag_start, end, "empty namespace prefix"));
        };
        // Fast path for `"w"` prefix without evicting `r:`/`m:` from `prefix_cache`.
        if prefix.len() == 1 && prefix[0] == b'w' && self.w_binding.0 != 0 {
            return Ok(self.w_binding);
        }
        // Fast path for built-in `xml:` prefix (e.g. `xml:space="preserve"` on every `<w:t>`)
        // without evicting the active element prefix from `prefix_cache`.
        if prefix == b"xml" {
            return Ok((XML_PREFIX_ID, XML_NS_ID));
        }
        let (cs, ce, cp, cu) = self.prefix_cache;
        if cp != 0
            && (ce - cs) == prefix.len()
            && bytes.get(cs..ce).is_some_and(|cached| cached == prefix)
        {
            return Ok((cp, cu));
        }
        self.resolve_prefix_slow(source, arena, tag_start, start, end)
    }

    #[cold]
    #[inline(never)]
    fn resolve_prefix_slow(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
        start: usize,
        end: usize,
    ) -> Result<(SymId, SymId), XmlError> {
        let prefix = source
            .get(start..end)
            .ok_or_else(|| self.syntax(source, tag_start, end, "invalid namespace prefix"))?;
        let p_id = self.intern_charged(arena, prefix)?;
        let mut uri = 0;
        for &(p, u) in self.ns_bindings.iter().rev() {
            if p == p_id {
                uri = u;
                break;
            }
        }
        if uri == 0 {
            return Err(self.syntax(
                source,
                tag_start,
                end,
                weavon_ast::join_text!("undeclared namespace prefix '", prefix, "'"),
            ));
        }
        if prefix == "w" {
            self.w_binding = (p_id, uri);
        } else {
            self.prefix_cache = (start, end, p_id, uri);
        }
        Ok((p_id, uri))
    }

    #[inline]
    pub(super) fn resolve_default_ns(&self) -> SymId {
        for &(p, u) in self.ns_bindings.iter().rev() {
            if p == 0 {
                return u;
            }
        }
        0
    }

    pub(super) fn parse_all(
        &mut self,
        source: &str,
        arena: &mut Arena,
    ) -> Result<ParseOutcome, XmlError> {
        let bytes = source.as_bytes();
        let len = bytes.len();
        while self.pos < len {
            let b = bytes[self.pos];
            if b == b'<' {
                let tag_start = self.pos;
                self.pos += 1;
                if self.pos >= len {
                    return Err(self.syntax(source, tag_start, len, "unexpected EOF after '<'"));
                }
                match bytes[self.pos] {
                    b'/' => {
                        self.parse_end_tag(source, arena, tag_start)?;
                    }
                    b'?' => self.parse_pi(source, tag_start)?,
                    b'!' => {
                        if let Some(outcome) = self.parse_bang(source, arena, tag_start, true)? {
                            return Ok(outcome);
                        }
                    }
                    _ => {
                        self.parse_start_tag(source, arena, tag_start, true)?;
                    }
                }
            } else {
                self.parse_text(source, arena, true)?;
            }
        }

        if let Some(open) = self.stack.last() {
            let raw = source.at(open.raw_start..open.raw_end);
            return Err(self.syntax(
                source,
                len,
                len,
                weavon_ast::join_text!("unclosed element <", raw, ">"),
            ));
        }
        if !self.seen_root {
            return Err(self.syntax(source, len, len, "missing root element"));
        }
        Ok(ParseOutcome::Done)
    }

    pub(super) fn parse_pi(&mut self, source: &str, tag_start: usize) -> Result<(), XmlError> {
        self.pos += 1; // skip '?'
        let Some(rel) = source.get(self.pos..).and_then(|rest| rest.find("?>")) else {
            return Err(self.syntax(
                source,
                tag_start,
                source.len(),
                "unclosed processing instruction",
            ));
        };
        self.pos += rel + 2;
        Ok(())
    }

    pub(super) fn parse_bang(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
        materialize: bool,
    ) -> Result<Option<ParseOutcome>, XmlError> {
        let rest = source.get(self.pos..).unwrap_or_default();
        if let Some(body_rest) = rest.strip_prefix("!--") {
            self.pos += 3;
            let body_start = self.pos;
            let Some((body, _)) = body_rest.split_once("-->") else {
                return Err(self.syntax(source, tag_start, source.len(), "unclosed comment"));
            };
            let rel_end = body.len();
            if body.contains("--") || body.ends_with('-') {
                return Err(self.syntax(
                    source,
                    tag_start,
                    body_start + rel_end + 3,
                    "invalid '--' in comment",
                ));
            }
            self.pos = body_start + rel_end + 3;
            return Ok(None);
        }
        if let Some(data_rest) = rest.strip_prefix("![CDATA[") {
            self.pos += 8;
            let data_start = self.pos;
            let Some((data, _)) = data_rest.split_once("]]>") else {
                return Err(self.syntax(source, tag_start, source.len(), "unclosed CDATA section"));
            };
            let data_len = data.len();
            self.pos = data_start + data_len + 3;
            if self.stack.is_empty() {
                if !is_xml_whitespace(data) {
                    return Err(self.syntax(
                        source,
                        tag_start,
                        self.pos,
                        "character data outside root element",
                    ));
                }
                return Ok(None);
            }
            if data_len > 0 {
                self.push_text_node(
                    arena,
                    TextRef::from_source(data_start, data_len),
                    data_len,
                    materialize,
                )?;
            }
            return Ok(None);
        }
        if rest.starts_with("!DOCTYPE") {
            return Ok(Some(ParseOutcome::HasDoctype));
        }
        Err(self.syntax(
            source,
            tag_start,
            (tag_start + 2).min(source.len()),
            "invalid markup declaration",
        ))
    }

    pub(super) fn parse_end_tag(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
    ) -> Result<u32, XmlError> {
        let bytes = source.as_bytes();
        let len = bytes.len();
        let mut pos = self.pos + 1; // skip '/'
        let name_start = pos;
        while pos < len && !matches!(bytes[pos], b' ' | b'\t' | b'\r' | b'\n' | b'>') {
            pos += 1;
        }
        let name_end = pos;
        while pos < len && is_xml_ws_byte(bytes[pos]) {
            pos += 1;
        }
        if pos >= len || bytes[pos] != b'>' {
            self.pos = pos;
            return Err(self.syntax(source, tag_start, pos, "unclosed end tag"));
        }
        pos += 1;
        self.pos = pos;

        if let Some(open) = self.stack.last()
            && bytes[open.raw_start..open.raw_end] == bytes[name_start..name_end]
        {
            let elem_id = open.elem_id;
            if elem_id != NONE {
                arena.elems[elem_id as usize].raw_end = pos as u32;
            }
            let ns_decl_count = open.ns_decl_count;
            self.stack.pop();
            if ns_decl_count > 0 {
                let new_len = self.ns_bindings.len() - ns_decl_count as usize;
                self.ns_bindings.truncate(new_len);
                self.w_binding = (0, 0);
                self.prefix_cache = (0, 0, 0, 0);
            }
            return Ok(elem_id);
        }
        let raw_end = source.at(name_start..name_end);
        Err(self.syntax(
            source,
            tag_start,
            self.pos,
            weavon_ast::join_text!("Unexpected close tag ", raw_end),
        ))
    }
}
