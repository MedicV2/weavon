use super::*;
use weavon_ast::slicing::CellExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'e> Parser<'a, 'e> {
    /// Emits the nodes from `first` up to `until`, and applies attribute nodes
    /// to the node before them. Returns the inlines and their nesting depth.
    pub(super) fn emit_seq(
        &mut self,
        first: Option<usize>,
        until: Option<usize>,
        unlink: bool,
    ) -> (Vec<Inline>, usize) {
        let mut out = Inlines(Vec::with_capacity(self.count_up_to(first, until)));
        let check_attrs = self.env.config.attributes;
        let mut depth = 0;
        let mut cursor = first;
        while let Some(index) = cursor {
            crate::steps::add(1);
            if Some(index) == until {
                break;
            }
            cursor = self.nodes.get(index).and_then(|n| n.next);
            depth = depth.max(self.node_depth(index));
            if check_attrs
                && cursor != until
                && let Some(Node {
                    kind: Kind::Attrs(pairs),
                    ..
                }) = cursor.and_then(|c| self.nodes.get(c))
            {
                let pairs = (**pairs).clone();
                let bang = matches!(
                    self.nodes.get(index).map(|n| &n.kind),
                    Some(Kind::Bracket("!["))
                );
                if bang && self.positions.is_some() {
                    let node = &mut self.nodes[index];
                    node.kind = Kind::Removed;
                    let start = node.source.start;
                    let positions = self.positions.as_ref();
                    for (offset, symbol) in [(start, "!"), (start + 1, "[")] {
                        let pairs_pos = vec![(
                            "data-pos".into(),
                            positions.map_or_else(String::new, |p| p.render(offset..offset + 1)),
                        )];
                        let inline = add_inline_attrs(&pairs_pos, Inline::Str(symbol.into_text()));
                        out.push(if offset == start {
                            inline
                        } else {
                            add_inline_attrs(&pairs, inline)
                        });
                    }
                } else if bang {
                    if let Some(node) = self.nodes.get_mut(index) {
                        node.kind = Kind::Removed;
                    }
                    out.text("!");
                    out.push(add_inline_attrs(&pairs, Inline::Str("[".into())));
                } else {
                    let mut one = Inlines::new();
                    self.emit(index, &mut one);
                    for inline in one.into_vec() {
                        out.push(add_inline_attrs(&pairs, inline));
                    }
                }
            } else {
                self.emit(index, &mut out);
            }
            if unlink {
                self.unlink(index);
            }
        }
        (out.into_vec(), depth)
    }

    /// Returns an O(nodes) capacity estimate for the inlines that `emit_seq`
    /// makes from `first` up to `until` without rescanning every text byte.
    fn count_up_to(&self, first: Option<usize>, until: Option<usize>) -> usize {
        let mut count = 0;
        let mut cursor = first;
        while let Some(index) = cursor {
            if Some(index) == until {
                break;
            }
            let Some(node) = self.nodes.get(index) else {
                break;
            };
            count += match &node.kind {
                Kind::Slice(s, e) => (e - s) / 3 + 2,
                Kind::OwnedText(text) | Kind::Token(text) => text.len() / 3 + 2,
                // An image opener that stays text can be two inlines.
                Kind::Bracket(_) => 2,
                Kind::Many(inlines, _) => inlines.len(),
                Kind::Inline(..) | Kind::Delim(_) => 1,
                Kind::Attrs(_) | Kind::Removed => 0,
            };
            cursor = node.next;
        }
        count
    }

    /// Splits the last token of a text node into its own node, so that attributes apply to it only.
    pub(super) fn split_last_token(&mut self) {
        if self.positions.is_some() {
            return;
        }
        let Some(tail) = self.tail else { return };
        let split_kind = match self.nodes.get_mut(tail).map(|n| &mut n.kind) {
            Some(Kind::Slice(s, e)) => {
                let text = self.text.get(*s..*e).unwrap_or("");
                let Some(last) = text.chars().next_back() else {
                    return;
                };
                let split = if last == ' ' {
                    text.trim_end_matches(' ').len()
                } else if is_word_char(last) {
                    text.trim_end_matches(is_word_char).len()
                } else {
                    text.len() - last.len_utf8()
                };
                if split == 0 {
                    return;
                }
                let mid = *s + split;
                let end = *e;
                *e = mid;
                Kind::Slice(mid, end)
            }
            Some(Kind::OwnedText(owned)) => {
                let Some(last) = owned.chars().next_back() else {
                    return;
                };
                let split = if last == ' ' {
                    owned.trim_end_matches(' ').len()
                } else if is_word_char(last) {
                    owned.trim_end_matches(is_word_char).len()
                } else {
                    owned.len() - last.len_utf8()
                };
                if split == 0 {
                    return;
                }
                let suffix = text_from(owned.get(split..).unwrap_or(""));
                owned.truncate(split);
                Kind::OwnedText(suffix)
            }
            _ => return,
        };
        self.append(split_kind);
    }

    pub(super) fn emit(&mut self, index: usize, out: &mut Inlines) {
        let Some(node) = self.nodes.get_mut(index) else {
            return;
        };
        let mut kind = std::mem::replace(&mut node.kind, Kind::Removed);
        if let (Some(sink), Kind::Inline(inline, _)) = (self.env.spans, &kind)
            && !matches!(inline, Inline::Str(_) | Inline::Space | Inline::SoftBreak)
        {
            sink.write_ref().push((
                weavon_core::NodeKind::of_inline(inline),
                node.source.clone(),
            ));
        }
        let all_text = self.text;
        if let Some(positions) = &self.positions {
            let mut range = node.source.clone();
            if matches!(kind, Kind::Inline(Inline::LineBreak | Inline::SoftBreak, _))
                && self.text.as_bytes().get(range.end.saturating_sub(1)) == Some(&b'\n')
            {
                range.end -= 1;
            }
            let position = ("data-pos".to_owned(), positions.render(range));
            match &mut kind {
                Kind::Bracket("![") => {
                    let start = node.source.start;
                    for (offset, symbol) in [(start, "!"), (start + 1, "[")] {
                        let pairs = vec![("data-pos".into(), positions.render(offset..offset + 1))];
                        out.push(add_inline_attrs(&pairs, Inline::Str(symbol.into_text())));
                    }
                }
                Kind::Inline(Inline::Link(b) | Inline::Image(b), _) => {
                    b.0.attributes
                        .push(("data-pos".into(), text_from(&position.1)));
                    Self::emit_kind(all_text, kind, out);
                }
                _ => {
                    let mut inlines = Inlines::new();
                    Self::emit_kind(all_text, kind, &mut inlines);
                    let pairs = vec![position];
                    for inline in inlines.0 {
                        out.push(add_inline_attrs(&pairs, inline));
                    }
                }
            }
        } else {
            Self::emit_kind(all_text, kind, out);
        }
    }

    fn emit_kind(all_text: &str, kind: Kind, out: &mut Inlines) {
        match kind {
            Kind::Slice(s, e) => out.text(all_text.get(s..e).unwrap_or("")),
            Kind::OwnedText(text) => out.text(&text),
            Kind::Bracket(text) => out.text(text),
            Kind::Token(text) => out.text(&text),
            Kind::Inline(inline, _) => out.push(inline),
            Kind::Many(inlines, _) => out.extend(inlines),
            Kind::Attrs(_) => {}
            // The delimiter characters are not white space, so the run is one word.
            Kind::Delim(run) if run.count > 0 => {
                out.push(Inline::Str(
                    std::iter::repeat_n(run.spec.unmatched, run.count).collect(),
                ));
            }
            Kind::Delim(_) => {}
            Kind::Removed => {}
        }
    }
}
