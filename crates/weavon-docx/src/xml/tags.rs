use super::*;
use weavon_ast::slicing::EditExt as _;

impl ParserState {
    pub(super) fn parse_start_tag(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
        materialize: bool,
    ) -> Result<(u32, bool), XmlError> {
        let bytes = source.as_bytes();
        let len = bytes.len();
        if self.stack.is_empty() && self.seen_root {
            return Err(self.syntax(source, tag_start, self.pos, "multiple root elements"));
        }
        if self.stack.len() >= self.budget.limits.max_depth {
            return Err(XmlError::Depth(self.budget.limits.max_depth));
        }

        let mut pos = self.pos;
        let name_start = pos;
        let mut name_colon: Option<usize> = None;
        while pos < len {
            let b = bytes[pos];
            if b <= b'>' {
                if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
                    break;
                }
                if b == b':' && name_colon.is_none() {
                    name_colon = Some(pos);
                } else if b == b'<' {
                    self.pos = pos;
                    return Err(self.syntax(
                        source,
                        tag_start,
                        pos + 1,
                        "unexpected '<' in start tag",
                    ));
                }
            }
            pos += 1;
        }
        let name_end = pos;
        if name_end == name_start {
            self.pos = pos;
            return Err(self.syntax(source, tag_start, pos, "empty element name"));
        }

        let mut ns_decl_count = 0u32;
        let mut has_pending_attrs = false;
        let empty;

        if pos < len && bytes[pos] == b'>' {
            pos += 1;
            self.pos = pos;
            empty = false;
        } else if pos + 1 < len && bytes.copy_at(pos) == b'/' && bytes[pos + 1] == b'>' {
            pos += 2;
            self.pos = pos;
            empty = true;
        } else {
            while pos < len && is_xml_ws_byte(bytes[pos]) {
                pos += 1;
            }
            if pos < len && bytes[pos] == b'>' {
                pos += 1;
                self.pos = pos;
                empty = false;
            } else if pos + 1 < len && bytes.copy_at(pos) == b'/' && bytes[pos + 1] == b'>' {
                pos += 2;
                self.pos = pos;
                empty = true;
            } else {
                let (is_empty, decls, pending) =
                    self.parse_general_attrs(source, arena, tag_start, pos, materialize)?;
                empty = is_empty;
                ns_decl_count = decls;
                has_pending_attrs = pending;
            }
        }

        if ns_decl_count > 0 {
            self.w_binding = (0, 0);
            self.prefix_cache = (0, 0, 0, 0);
        }

        let (prefix_id, ns_id, local_start, local_len) = match name_colon {
            Some(colon) => {
                let l_start = colon + 1;
                if l_start >= name_end {
                    return Err(self.syntax(
                        source,
                        tag_start,
                        name_end,
                        "empty element local name",
                    ));
                }
                let (p_id, n_id) = if colon == name_start + 1
                    && bytes.copy_at(name_start) == b'w'
                    && self.w_binding.0 != 0
                {
                    self.w_binding
                } else {
                    self.resolve_prefix_slice(source, arena, tag_start, name_start, colon)?
                };
                (p_id, n_id, l_start, name_end - l_start)
            }
            None => {
                let n_id = self.resolve_default_ns();
                (0, n_id, name_start, name_end - name_start)
            }
        };
        let local_ref = TextRef::from_source(local_start, local_len);
        self.charge_dom(1, ELEMENT_OVERHEAD_BYTES + local_len)?;

        // Resolve all attribute namespaces and verify `(ns_id, local_name)` uniqueness
        // in both stored and streamed/skipped subtrees.
        let attr_start = arena.attrs.len() as u32;
        let attr_len = if !has_pending_attrs {
            0
        } else if self.pending_attrs.len() == 1 {
            let (ks, ke, kc, val_ref) = self.pending_attrs.copy_at(0);
            let (a_ns, l_start, l_end) =
                self.resolve_attr_name_colon(source, arena, tag_start, ks, ke, kc)?;
            if materialize {
                arena.attrs.push(AttrEntry {
                    ns: a_ns,
                    local: TextRef::from_source(l_start, l_end - l_start),
                    val: val_ref,
                });
                1
            } else {
                0
            }
        } else {
            self.resolve_multi_attrs(source, arena, tag_start, materialize)?
        };

        let (elem_id, known_tag) = if materialize {
            if arena.elems.len() >= MAX_INDEX || attr_len > ATTR_LEN_MASK {
                return Err(XmlError::DomBudget);
            }
            let known_tag = classify_local_tag(bytes.at(local_start..local_start + local_len));
            if known_tag == KnownTag::Tbl {
                self.saw_tbl = true;
            }
            let id = arena.elems.len() as u32;
            arena.elems.push(ElemData {
                ns: ns_id,
                prefix: prefix_id,
                local: local_ref,
                attr_start,
                attr_meta: pack_attr_meta(attr_len, known_tag),
                raw_start: tag_start as u32,
                raw_end: self.pos as u32,
                first_child: NONE,
                next_sibling: NONE,
            });

            if let Some(parent) = self.stack.last_mut()
                && parent.elem_id != NONE
            {
                let last = parent.last_child;
                if last == NONE {
                    arena.elems[parent.elem_id as usize].first_child = id;
                } else if (last & TEXT_TAG) == 0 {
                    arena.elems[last as usize].next_sibling = id;
                } else {
                    arena.texts[(last & !TEXT_TAG) as usize].next_sibling = id;
                }
                parent.last_child = id;
                parent.last_is_text = false;
            }
            (id, known_tag)
        } else {
            (NONE, KnownTag::Other)
        };

        self.seen_root = true;
        if empty {
            if ns_decl_count > 0 {
                let new_len = self.ns_bindings.len() - ns_decl_count as usize;
                self.ns_bindings.truncate(new_len);
                self.w_binding = (0, 0);
                self.prefix_cache = (0, 0, 0, 0);
            }
        } else {
            self.stack.push(OpenFrame {
                elem_id,
                raw_start: name_start,
                raw_end: name_end,
                last_child: NONE,
                last_is_text: false,
                ns_decl_count,
            });
        }
        let _ = known_tag;
        Ok((elem_id, empty))
    }

    fn parse_general_attrs(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
        mut pos: usize,
        materialize: bool,
    ) -> Result<(bool, u32, bool), XmlError> {
        let bytes = source.as_bytes();
        let len = bytes.len();
        let is_root = !self.seen_root;
        let mut ns_decl_count = 0u32;
        let mut has_pending_attrs = false;
        self.pending_attrs.clear();
        self.attr_keys.clear();
        let mut large_attr_set: Option<HashSet<&str>> = None;

        let empty;
        loop {
            while pos < len && is_xml_ws_byte(bytes[pos]) {
                pos += 1;
            }
            if pos >= len {
                self.pos = pos;
                return Err(self.syntax(source, tag_start, len, "unclosed start tag"));
            }
            let b = bytes[pos];
            if b == b'>' {
                pos += 1;
                self.pos = pos;
                empty = false;
                break;
            }
            if b == b'/' {
                pos += 1;
                if pos < len && bytes[pos] == b'>' {
                    pos += 1;
                    self.pos = pos;
                    empty = true;
                    break;
                }
                self.pos = pos;
                return Err(self.syntax(source, tag_start, pos, "expected '>' after '/'"));
            }

            // Parse attribute name, remembering the first `:` offset to avoid re-scanning.
            let key_start = pos;
            let mut key_colon = usize::MAX;
            while pos < len {
                let kb = bytes[pos];
                if kb <= b'>' {
                    if matches!(kb, b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'/' | b'>' | b'<') {
                        break;
                    }
                    if kb == b':' && key_colon == usize::MAX {
                        key_colon = pos;
                    }
                }
                pos += 1;
            }
            let key_end = pos;
            if key_end == key_start {
                self.pos = pos;
                return Err(self.syntax(source, tag_start, pos, "expected attribute name"));
            }
            let key_bytes = bytes.at(key_start..key_end);
            let is_xmlns = key_bytes.len() >= 5
                && key_bytes[0] == b'x'
                && &key_bytes[..5] == b"xmlns"
                && (key_bytes.len() == 5 || key_bytes[5] == b':');

            if is_xmlns {
                self.check_xmlns_duplicate(
                    source,
                    tag_start,
                    key_start,
                    key_end,
                    &mut large_attr_set,
                )?;
            }

            let (val_start, val_end, has_amp, next) =
                self.scan_attr_value(source, tag_start, pos)?;
            pos = next;

            let (val_ref, val_len) = if !has_amp {
                let vlen = val_end - val_start;
                if vlen > self.budget.limits.max_attr_bytes {
                    self.pos = pos;
                    return Err(XmlError::EntityBudget);
                }
                (TextRef::from_source(val_start, vlen), vlen)
            } else {
                self.pos = pos;
                let dec_start = arena.decoded.len();
                let raw = source.at(val_start..val_end);
                self.decode_entities_into(
                    source,
                    arena,
                    raw,
                    val_start,
                    false,
                    Some(self.budget.limits.max_attr_bytes),
                )?;
                let dec_len = arena.decoded.len() - dec_start;
                if arena.decoded.len() > MAX_INDEX {
                    return Err(XmlError::DomBudget);
                }
                if !materialize && !is_xmlns {
                    arena.decoded.truncate_at(dec_start);
                }
                (TextRef::from_decoded(dec_start, dec_len), dec_len)
            };

            if is_xmlns {
                self.pos = pos;
                let prefix = (key_bytes.len() > 5).then(|| source.at(key_start + 6..key_end));
                let uri = val_ref.resolve(source, &arena.decoded);
                if let Err(msg) = check_xmlns_binding(prefix, uri) {
                    return Err(self.syntax(source, tag_start, key_end, msg));
                }
                let p_id = match prefix {
                    Some(p) => self.intern_charged(arena, p)?,
                    None => 0,
                };
                let uri_id = self.intern_text_ref(source, arena, val_ref)?;
                self.charge_dom(1, 0)?;
                self.ns_bindings.push((p_id, uri_id));
                ns_decl_count += 1;
                if is_root {
                    arena.root_ns_decls.push((p_id, uri_id));
                }
            } else {
                self.charge_dom(1, key_bytes.len().saturating_add(val_len))?;
                self.pending_attrs
                    .push((key_start, key_end, key_colon, val_ref));
                has_pending_attrs = true;
            }
        }
        Ok((empty, ns_decl_count, has_pending_attrs))
    }

    fn check_xmlns_duplicate<'s>(
        &mut self,
        source: &'s str,
        tag_start: usize,
        key_start: usize,
        key_end: usize,
        large_attr_set: &mut Option<HashSet<&'s str>>,
    ) -> Result<(), XmlError> {
        let key = source.at(key_start..key_end);
        if let Some(set) = large_attr_set {
            if !set.insert(key) {
                self.pos = key_end;
                return Err(self.syntax(
                    source,
                    tag_start,
                    key_end,
                    weavon_ast::join_text!("duplicated attribute ", key),
                ));
            }
        } else if self.attr_keys.len() < OWN_DUPLICATE_CHECK_MAX {
            for &(ps, pe) in &self.attr_keys {
                if source.as_bytes().at(ps..pe) == key.as_bytes() {
                    self.pos = key_end;
                    return Err(self.syntax(
                        source,
                        tag_start,
                        key_end,
                        weavon_ast::join_text!("duplicated attribute ", key),
                    ));
                }
            }
            self.attr_keys.push((key_start, key_end));
        } else {
            let mut set = HashSet::with_capacity(self.attr_keys.len() * 2);
            for &(ps, pe) in &self.attr_keys {
                set.insert(source.at(ps..pe));
            }
            if !set.insert(key) {
                self.pos = key_end;
                return Err(self.syntax(
                    source,
                    tag_start,
                    key_end,
                    weavon_ast::join_text!("duplicated attribute ", key),
                ));
            }
            *large_attr_set = Some(set);
        }
        Ok(())
    }

    fn scan_attr_value(
        &mut self,
        source: &str,
        tag_start: usize,
        mut pos: usize,
    ) -> Result<(usize, usize, bool, usize), XmlError> {
        let bytes = source.as_bytes();
        let len = bytes.len();
        while pos < len && is_xml_ws_byte(bytes[pos]) {
            pos += 1;
        }
        if pos >= len || bytes[pos] != b'=' {
            self.pos = pos;
            return Err(self.syntax(source, tag_start, pos, "expected '=' after attribute name"));
        }
        pos += 1;
        while pos < len && is_xml_ws_byte(bytes[pos]) {
            pos += 1;
        }
        if pos >= len {
            self.pos = pos;
            return Err(self.syntax(source, tag_start, len, "expected attribute value quote"));
        }
        let quote = bytes[pos];
        if quote != b'"' && quote != b'\'' {
            self.pos = pos;
            return Err(self.syntax(
                source,
                tag_start,
                pos,
                "expected '\"' or '\\'' for attribute value",
            ));
        }
        pos += 1;
        let val_start = pos;
        let mut has_amp = false;
        while pos < len {
            let vb = bytes[pos];
            if vb <= b'<' {
                if vb == quote {
                    break;
                }
                if vb == b'&' {
                    has_amp = true;
                } else if vb == b'<' {
                    self.pos = pos;
                    return Err(self.syntax(
                        source,
                        tag_start,
                        pos + 1,
                        "unescaped '<' in attribute value",
                    ));
                }
            }
            pos += 1;
        }
        if pos >= len {
            self.pos = pos;
            return Err(self.syntax(source, tag_start, len, "unclosed attribute value"));
        }
        let val_end = pos;
        pos += 1;
        Ok((val_start, val_end, has_amp, pos))
    }

    #[inline(always)]
    fn resolve_attr_name_colon(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
        ks: usize,
        ke: usize,
        kc: usize,
    ) -> Result<(SymId, usize, usize), XmlError> {
        if kc == usize::MAX {
            return Ok((0, ks, ke));
        }
        let l_start = kc + 1;
        if l_start >= ke {
            return Err(self.syntax(source, tag_start, ke, "empty attribute local name"));
        }
        let (_, n_id) = self.resolve_prefix_slice(source, arena, tag_start, ks, kc)?;
        Ok((n_id, l_start, ke))
    }

    #[inline(never)]
    fn resolve_multi_attrs(
        &mut self,
        source: &str,
        arena: &mut Arena,
        tag_start: usize,
        materialize: bool,
    ) -> Result<u32, XmlError> {
        let bytes = source.as_bytes();
        self.resolved_attrs.clear();
        let mut large_resolved_set: Option<HashSet<(SymId, &[u8])>> = None;
        for i in 0..self.pending_attrs.len() {
            let (ks, ke, kc, val_ref) = self.pending_attrs.copy_at(i);
            let (a_ns, l_start, l_end) =
                self.resolve_attr_name_colon(source, arena, tag_start, ks, ke, kc)?;
            let local_bytes = bytes.at(l_start..l_end);
            if let Some(set) = &mut large_resolved_set {
                if !set.insert((a_ns, local_bytes)) {
                    return Err(self.syntax(
                        source,
                        tag_start,
                        ke,
                        weavon_ast::join_text!("duplicated attribute ", &source[ks..ke]),
                    ));
                }
            } else if self.resolved_attrs.len() < OWN_DUPLICATE_CHECK_MAX {
                for &(p_ns, ps, pe, _) in &self.resolved_attrs {
                    if p_ns == a_ns && bytes.at(ps..pe) == local_bytes {
                        return Err(self.syntax(
                            source,
                            tag_start,
                            ke,
                            weavon_ast::join_text!("duplicated attribute ", &source[ks..ke]),
                        ));
                    }
                }
            } else {
                let mut set = HashSet::with_capacity(self.resolved_attrs.len() * 2);
                for &(p_ns, ps, pe, _) in &self.resolved_attrs {
                    set.insert((p_ns, bytes.at(ps..pe)));
                }
                if !set.insert((a_ns, local_bytes)) {
                    return Err(self.syntax(
                        source,
                        tag_start,
                        ke,
                        weavon_ast::join_text!("duplicated attribute ", &source[ks..ke]),
                    ));
                }
                large_resolved_set = Some(set);
            }
            self.resolved_attrs.push((a_ns, l_start, l_end, val_ref));
        }
        if materialize {
            let attr_len = self.resolved_attrs.len() as u32;
            for &(a_ns, l_start, l_end, val_ref) in &self.resolved_attrs {
                arena.attrs.push(AttrEntry {
                    ns: a_ns,
                    local: TextRef::from_source(l_start, l_end - l_start),
                    val: val_ref,
                });
            }
            Ok(attr_len)
        } else {
            Ok(0)
        }
    }
}
