use super::*;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'b> Converter<'a, 'b> {
    #[inline]
    pub(in crate::convert) fn para_list_info<'s, 'p>(
        &'s self,
        p: &'p ParsedPara,
    ) -> Option<(&'p str, i64, ResolvedListItem<'s>)> {
        if p.style_names.is_heading() {
            return None;
        }
        let num_pr = p.props.num_pr.as_ref()?;
        let resolved = self.numbering.resolve_full(&num_pr.num_id, num_pr.ilvl)?;
        Some((num_pr.num_id.as_str(), num_pr.ilvl, resolved))
    }

    pub(super) fn consume_list<'s>(
        &'s self,
        items: &mut [BodyItem],
        start_idx: usize,
        root: ListRoot<'_, 's>,
        counters: &mut ListCounters,
        list_depth: usize,
    ) -> Result<(Block, usize)> {
        let max_depth = self.context.limits.max_nesting_depth;
        if list_depth >= max_depth {
            return Err(Error::Parse(
                weavon_ast::join_text!(
                    "DOCX list nesting exceeded limit of ",
                    max_depth,
                    " levels"
                )
                .into_text(),
            )
            .into());
        }
        let ListRoot {
            num_id: root_num_id,
            ilvl: root_ilvl,
            resolved: root_resolved,
        } = root;
        let mut list_items: Vec<Vec<Block>> = Vec::new();
        let mut idx = start_idx;
        let root_kind = root_resolved.kind;
        let abstract_id = root_resolved.abstract_id;
        let effective_start = list_start_number(&root_resolved, root_ilvl, counters);

        let mut item_count = 0i64;
        // The left indent of the paragraph of the open item: its direct
        // indent, else the indent of its list level, else the indent of its
        // style. `None` (no indent) does not match an explicit zero.
        let mut item_indent = None;
        while idx < items.len() {
            let BodyItem::Para(p) = &mut items[idx] else {
                break;
            };
            let list_info = if idx == start_idx {
                Some((root_num_id, root_ilvl, root_resolved))
            } else {
                self.para_list_info(p)
            };
            if let Some((num_id, ilvl, resolved)) = list_info {
                let kind = resolved.kind;
                if ilvl < root_ilvl {
                    break;
                }
                if ilvl == root_ilvl {
                    let compatible = match (&root_kind, &kind) {
                        (ListKind::Bullet { checkbox: c1 }, ListKind::Bullet { checkbox: c2 }) => {
                            num_id == root_num_id || (c1.is_some() && c2.is_some())
                        }
                        (
                            ListKind::Ordered {
                                style: s1,
                                delim: d1,
                                ..
                            },
                            ListKind::Ordered {
                                style: s2,
                                delim: d2,
                                ..
                            },
                        ) => s1 == s2 && d1 == d2 && resolved.abstract_id == abstract_id,
                        _ => false,
                    };
                    if !compatible && idx > start_idx {
                        break;
                    }
                    reset_deeper_lists(counters, root_ilvl);
                    list_items.push(self.list_item_entry(p, kind));
                    item_indent = p
                        .props
                        .direct_indent_left
                        .or(resolved.indent)
                        .or(p.props.indent_left);
                    item_count += 1;
                    idx += 1;
                } else {
                    let nested_num_id = text_from(num_id);
                    let nested_root = ListRoot {
                        num_id: &nested_num_id,
                        ilvl,
                        resolved,
                    };
                    let (nested, next_idx) =
                        self.consume_list(items, idx, nested_root, counters, list_depth + 1)?;
                    if let Some(last) = list_items.last_mut() {
                        last.push(nested);
                    } else {
                        list_items.push(vec![nested]);
                    }
                    idx = next_idx;
                }
            } else if !self.empty_paragraphs()
                && !p.rule
                && !p.has_extra_blocks()
                && !p.is_bibl_start
                && !is_source_code_style(&p.style_names)
                && p.inlines
                    .iter()
                    .all(|inline| is_space(inline) || matches!(inline, Inline::LineBreak))
            {
                idx += 1;
            } else if !p.inlines.is_empty()
                && is_list_continuation(p, root_ilvl, item_indent)
                && let Some(last) = list_items.last_mut()
            {
                // Continuation block inside a list item (deleted bullet,
                // dummy bullet, or follow-up whose direct or style indent is
                // the indent of the open item: an outer level takes the
                // indent of its own item).
                let open = OpenItem {
                    root_ilvl,
                    indent: item_indent,
                };
                if is_source_code_style(&p.style_names) && !p.style_names.is_blockquote() {
                    idx = self.continue_with_code(items, idx, open, last);
                } else if p.style_names.is_blockquote() {
                    idx = self.continue_with_quote(items, idx, open, last);
                } else {
                    continue_with_para(p, last);
                    idx += 1;
                }
            } else {
                break;
            }
        }

        let block = match root_kind {
            ListKind::Bullet { .. } => Block::BulletList(list_items),
            ListKind::Ordered { style, delim, .. } => {
                if item_count > 0 {
                    counters
                        .entry(root_ilvl)
                        .or_default()
                        .insert(text_from(abstract_id), effective_start + item_count - 1);
                }
                Block::ordered_list(
                    ListAttributes {
                        start: effective_start,
                        style,
                        delim,
                    },
                    list_items,
                )
            }
        };
        Ok((block, idx))
    }

    fn list_item_entry(&self, p: &mut ParsedPara, kind: ListKind) -> Vec<Block> {
        let mut inlines = std::mem::take(&mut p.inlines);
        if let ListKind::Bullet {
            checkbox: Some(box_sym),
        } = kind
        {
            let mut prefixed = vec![Inline::Str(box_sym.into_text()), Inline::Space];
            prefixed.extend(inlines);
            inlines = prefixed;
        }
        if !p.holds_moved_text {
            trim_para_edges_in_place(&mut inlines);
        }
        let mut entry = Vec::new();
        if !inlines.is_empty() || self.empty_paragraphs() {
            let block = if is_compact_style(&p.style_names) {
                Block::Plain(inlines)
            } else {
                Block::Para(inlines)
            };
            entry.push(match definition_class(&p.style_names) {
                Some(class) => definition_div(class, block),
                None => block,
            });
        }
        if p.rule {
            entry.push(Block::HorizontalRule);
        }
        entry.extend(p.take_extra_blocks());
        entry
    }

    fn continue_with_code(
        &self,
        items: &mut [BodyItem],
        idx: usize,
        open: OpenItem,
        last: &mut Vec<Block>,
    ) -> usize {
        let BodyItem::Para(p) = &items[idx] else {
            return idx + 1;
        };
        if self.keep_styles() {
            let name = primary_style_name(&p.style_names).unwrap_or("Source Code");
            let name_text: Text = name.into_text();
            let rule = p.rule;
            let code = take_source_code_text(items, idx);
            let extra = take_extra(items, idx);
            last.push(Block::div(
                Attr::new("", vec![], vec![("custom-style".into_text(), name_text)]),
                vec![Block::code_block(Attr::default(), code)],
            ));
            if rule {
                last.push(Block::HorizontalRule);
            }
            last.extend(extra);
            return idx + 1;
        }
        let mut rule = p.rule;
        let mut joined = take_source_code_text(items, idx);
        let extra = take_extra(items, idx);
        let mut end = idx + 1;
        while !rule && let Some(BodyItem::Para(next_p)) = items.get_mut(end) {
            if self.para_list_info(next_p).is_none()
                && is_source_code_style(&next_p.style_names)
                && !next_p.style_names.is_blockquote()
                && is_list_continuation(next_p, open.root_ilvl, open.indent)
            {
                joined.push('\n');
                append_source_code_inlines(&mut next_p.inlines, &mut joined);
                rule = next_p.rule;
                end += 1;
            } else {
                break;
            }
        }
        if !joined.is_empty() || self.empty_paragraphs() {
            last.push(Block::code_block(Attr::default(), joined));
        }
        if rule {
            last.push(Block::HorizontalRule);
        }
        last.extend(extra);
        end
    }

    fn continue_with_quote(
        &self,
        items: &mut [BodyItem],
        idx: usize,
        open: OpenItem,
        last: &mut Vec<Block>,
    ) -> usize {
        let BodyItem::Para(p) = items.at(idx) else {
            return idx + 1;
        };
        let is_cont_para =
            |cand: &ParsedPara| is_list_continuation(cand, open.root_ilvl, open.indent);
        let style_name = primary_style_name(&p.style_names).map(Text::new);
        let explicit = p.props.has_explicit_style;
        let mut rule = p.rule;
        let mut quote_paras: Vec<Block> = Vec::new();
        let mut extras: Vec<Block> = Vec::new();
        let mut end = idx;
        if self.keep_styles() {
            if is_source_code_style(&p.style_names) {
                let code = take_source_code_text(items, idx);
                quote_paras.push(Block::code_block(Attr::default(), code));
            } else {
                let mut first_inlines = take_inlines(items, idx);
                trim_para_edges_in_place(&mut first_inlines);
                quote_paras.push(Block::Para(first_inlines));
            }
            extras.extend(take_extra(items, idx));
            end = idx + 1;
        } else {
            while let Some(BodyItem::Para(cur_p)) = items.get(end) {
                if end > idx
                    && !(self.para_list_info(cur_p).is_none()
                        && cur_p.style_names.is_blockquote()
                        && is_cont_para(cur_p)
                        && (is_source_code_style(&cur_p.style_names) || !cur_p.inlines.is_empty()))
                {
                    break;
                }
                let is_code = is_source_code_style(&cur_p.style_names);
                rule = cur_p.rule;
                if is_code {
                    let mut joined = take_source_code_text(items, end);
                    extras.extend(take_extra(items, end));
                    end += 1;
                    while !rule && let Some(BodyItem::Para(next_p)) = items.get_mut(end) {
                        if self.para_list_info(next_p).is_none()
                            && is_source_code_style(&next_p.style_names)
                            && next_p.style_names.is_blockquote()
                            && is_cont_para(next_p)
                        {
                            joined.push('\n');
                            append_source_code_inlines(&mut next_p.inlines, &mut joined);
                            rule = next_p.rule;
                            extras.extend(next_p.take_extra_blocks());
                            end += 1;
                        } else {
                            break;
                        }
                    }
                    if !joined.is_empty() || self.empty_paragraphs() {
                        quote_paras.push(Block::code_block(Attr::default(), joined));
                    }
                } else {
                    let mut inlines = take_inlines(items, end);
                    trim_para_edges_in_place(&mut inlines);
                    quote_paras.push(Block::Para(inlines));
                    extras.extend(take_extra(items, end));
                    end += 1;
                }
                if rule {
                    break;
                }
            }
        }
        let bq = Block::BlockQuote(quote_paras);
        if self.keep_styles()
            && explicit
            && let Some(sn) = style_name
            && !is_compact_style_name(&sn)
        {
            last.push(Block::div(
                Attr::new("", vec![], vec![("custom-style".into_text(), sn)]),
                vec![bq],
            ));
        } else {
            last.push(bq);
        }
        if rule {
            last.push(Block::HorizontalRule);
        }
        last.extend(extras);
        end
    }
}

pub(super) struct ListRoot<'n, 's> {
    pub(super) num_id: &'n str,
    pub(super) ilvl: i64,
    pub(super) resolved: ResolvedListItem<'s>,
}

#[derive(Clone, Copy)]
struct OpenItem {
    root_ilvl: i64,
    indent: Option<i64>,
}

fn list_start_number(resolved: &ResolvedListItem<'_>, ilvl: i64, counters: &ListCounters) -> i64 {
    match &resolved.kind {
        ListKind::Ordered { start, .. } => {
            if resolved.has_start_override {
                *start
            } else if let Some(&prev) = counters
                .get(&ilvl)
                .and_then(|ids| ids.get(resolved.abstract_id))
            {
                prev + 1
            } else {
                *start
            }
        }
        ListKind::Bullet { .. } => 1,
    }
}

fn is_list_continuation(p: &ParsedPara, root_ilvl: i64, item_indent: Option<i64>) -> bool {
    !p.style_names.is_heading()
        && (p
            .props
            .num_pr
            .as_ref()
            .is_some_and(|np| np.num_id == "0" || np.ilvl >= root_ilvl)
            || (p.props.indent_left.is_some() && p.props.indent_left == item_indent))
}

fn continue_with_para(p: &mut ParsedPara, last: &mut Vec<Block>) {
    let mut inlines = std::mem::take(&mut p.inlines);
    trim_para_edges_in_place(&mut inlines);
    let cont = if is_compact_style(&p.style_names) {
        Block::Plain(inlines)
    } else {
        Block::Para(inlines)
    };
    let cont = match definition_class(&p.style_names) {
        Some(class) => definition_div(class, cont),
        None => cont,
    };
    let rule = p.rule;
    let extra = p.take_extra_blocks();
    last.push(cont);
    if rule {
        last.push(Block::HorizontalRule);
    }
    last.extend(extra);
}
