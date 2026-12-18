use super::*;
use weavon_ast::slicing::EditExt as _;

impl ParserState {
    pub(super) fn parse_text(
        &mut self,
        source: &str,
        arena: &mut Arena,
        materialize: bool,
    ) -> Result<(), XmlError> {
        let bytes = source.as_bytes();
        let len = bytes.len();
        let start = self.pos;
        let mut pos = start;
        let mut needs_decode = false;
        if len - pos >= 8 {
            let (chunks, _) = bytes.at(pos..).as_chunks::<8>();
            for &chunk in chunks {
                let w = u64::from_ne_bytes(chunk);
                let m = swar_eq_mask(w, 0x3C3C_3C3C_3C3C_3C3C)
                    | swar_eq_mask(w, 0x2626_2626_2626_2626)
                    | swar_eq_mask(w, 0x0D0D_0D0D_0D0D_0D0D);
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
            let b = bytes[pos];
            if b <= b'<' {
                if b == b'<' {
                    break;
                }
                if b == b'&' || b == b'\r' {
                    needs_decode = true;
                }
            }
            pos += 1;
        }
        self.pos = pos;
        let end = pos;
        if end == start {
            return Ok(());
        }
        if self.stack.is_empty() {
            if !is_xml_whitespace(source.at(start..end)) {
                return Err(self.syntax(source, start, end, "character data outside root element"));
            }
            return Ok(());
        }

        let (span, text_len) = if !needs_decode {
            (TextRef::from_source(start, end - start), end - start)
        } else {
            let raw = source.at(start..end);
            let dec_start = arena.decoded.len();
            self.decode_entities_into(source, arena, raw, start, true, None)?;
            let dec_len = arena.decoded.len() - dec_start;
            if arena.decoded.len() > MAX_INDEX {
                return Err(XmlError::DomBudget);
            }
            if !materialize {
                arena.decoded.truncate_at(dec_start);
            }
            (TextRef::from_decoded(dec_start, dec_len), dec_len)
        };
        if text_len > 0 {
            self.push_text_node(arena, span, text_len, materialize)?;
        }
        Ok(())
    }

    #[inline]
    pub(super) fn push_text_node(
        &mut self,
        arena: &mut Arena,
        span: TextRef,
        text_len: usize,
        materialize: bool,
    ) -> Result<(), XmlError> {
        let adding_node = self
            .stack
            .last()
            .map_or(1, |frame| usize::from(!frame.last_is_text));
        self.charge_dom(adding_node, text_len)?;
        if !materialize {
            if let Some(parent) = self.stack.last_mut() {
                parent.last_is_text = true;
            }
            return Ok(());
        }
        if arena.texts.len() >= MAX_INDEX {
            return Err(XmlError::DomBudget);
        }
        let t_id = arena.texts.len() as u32;
        arena.texts.push(TextData {
            span,
            next_sibling: NONE,
        });
        let node = t_id | TEXT_TAG;
        if let Some(parent) = self.stack.last_mut()
            && parent.elem_id != NONE
        {
            let last = parent.last_child;
            if last == NONE {
                arena.elems[parent.elem_id as usize].first_child = node;
            } else if (last & TEXT_TAG) == 0 {
                arena.elems[last as usize].next_sibling = node;
            } else {
                arena.texts[(last & !TEXT_TAG) as usize].next_sibling = node;
            }
            parent.last_child = node;
            parent.last_is_text = true;
        }
        Ok(())
    }

    pub(super) fn decode_entities_into(
        &self,
        source: &str,
        arena: &mut Arena,
        raw: &str,
        base_offset: usize,
        normalize_cr: bool,
        max_out_bytes: Option<usize>,
    ) -> Result<(), XmlError> {
        let out_start = arena.decoded.len();
        let bytes = raw.as_bytes();
        let mut i = 0;
        let mut copy_start = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\r' && normalize_cr {
                if i > copy_start {
                    arena.decoded.push_str(raw.at(copy_start..i));
                }
                arena.decoded.push('\n');
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 2;
                } else {
                    i += 1;
                }
                copy_start = i;
            } else if b == b'&' {
                if i > copy_start {
                    arena.decoded.push_str(raw.at(copy_start..i));
                }
                let amp_pos = i;
                let after = raw.at(i + 1..);
                let Some(semi) = after.find(';') else {
                    return Err(self.syntax(
                        source,
                        base_offset + amp_pos,
                        base_offset + bytes.len(),
                        "unterminated entity reference",
                    ));
                };
                let name = after.at(..semi);
                let ref_end = i + 1 + semi + 1;
                match xml_scan::predefined_or_char_reference(name) {
                    Some(Ok(ch)) => arena.decoded.push(ch),
                    Some(Err(_)) => {
                        return Err(self.syntax(
                            source,
                            base_offset + amp_pos,
                            base_offset + ref_end,
                            "invalid XML character reference",
                        ));
                    }
                    None => {
                        return Err(self.unknown_entity(
                            source,
                            base_offset + amp_pos,
                            base_offset + ref_end,
                            name,
                        ));
                    }
                }
                if let Some(limit) = max_out_bytes
                    && arena.decoded.len() - out_start > limit
                {
                    return Err(XmlError::EntityBudget);
                }
                i = ref_end;
                copy_start = i;
            } else {
                i += 1;
            }
        }
        if copy_start < bytes.len() {
            arena.decoded.push_str(raw.at(copy_start..));
        }
        if let Some(limit) = max_out_bytes
            && arena.decoded.len() - out_start > limit
        {
            return Err(XmlError::EntityBudget);
        }
        Ok(())
    }
}
