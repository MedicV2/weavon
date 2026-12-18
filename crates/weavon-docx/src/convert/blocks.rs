use std::ops::Range;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use crate::Result;
use weavon_ast::{Attr, Block, Caption, Inline, ListAttributes, Text};
use weavon_core::shared::stringify;
use weavon_core::{Error, TrackChanges};

use super::formatting::{
    is_space, normalize_inline_list, push_normalized_inline, trim_para_edges_in_place,
};
use super::{BodyItem, Converter, ListCounters, ParaMarkChange, ParsedPara, reset_deeper_lists};
use crate::numbering::{ListKind, ResolvedListItem};
use crate::styles::{StyleNames, heading_info};

mod lists;
mod mark_merge;

use self::lists::ListRoot;

impl<'a, 'b> Converter<'a, 'b> {
    pub(super) fn build_blocks(
        &mut self,
        items: Vec<BodyItem>,
        allow_meta: bool,
        allow_lists: bool,
    ) -> Result<Vec<Block>> {
        self.build_blocks_with_origins(items, allow_meta, allow_lists, None)
    }

    pub(super) fn build_blocks_with_origins(
        &mut self,
        mut items: Vec<BodyItem>,
        allow_meta: bool,
        allow_lists: bool,
        origins: Option<&mut Vec<Option<Range<usize>>>>,
    ) -> Result<Vec<Block>> {
        let mut blocks = Vec::with_capacity(items.len());
        let mut list_counters = ListCounters::new();
        self.build_blocks_into(
            &mut items,
            allow_meta,
            allow_lists,
            origins,
            &mut list_counters,
            &mut blocks,
        )?;
        Ok(blocks)
    }

    pub(super) fn build_blocks_into(
        &mut self,
        items: &mut Vec<BodyItem>,
        allow_meta: bool,
        allow_lists: bool,
        mut origins: Option<&mut Vec<Option<Range<usize>>>>,
        list_counters: &mut ListCounters,
        blocks: &mut Vec<Block>,
    ) -> Result<()> {
        let mut item_origins = origins.is_some().then(Vec::new);
        let mut merged_storage: Vec<BodyItem>;
        // Each item gives its blocks one time, so the branches take the
        // inlines and blocks out of `merged` instead of cloning them.
        let merged: &mut [BodyItem] = if self.has_mergeable_para {
            merged_storage = self
                .merge_tracked_and_dropcap_paragraphs(std::mem::take(items), item_origins.as_mut());
            &mut merged_storage
        } else {
            if let Some(item_origins) = &mut item_origins {
                item_origins.extend((0..items.len()).map(|index| Some(index..index + 1)));
            }
            if self.has_needs_normalize {
                for item in items.iter_mut() {
                    if let BodyItem::Para(p) = item
                        && p.needs_normalize
                    {
                        p.inlines = normalize_inline_list(std::mem::take(&mut p.inlines));
                    }
                }
            }
            items.as_mut_slice()
        };
        blocks.reserve(merged.len());
        let mut in_bibl = false;
        let mut idx = 0usize;

        let mut previous = (0, 0);
        let first_block = blocks.len();
        let mut has_definitions = false;
        while idx < merged.len() {
            for_each_origin(
                &mut origins,
                item_origins.as_deref().unwrap_or_default(),
                &mut previous,
                idx,
                blocks.len(),
            );
            if in_bibl {
                if let BodyItem::Para(p) = &merged[idx]
                    && p.is_bibl_end
                {
                    in_bibl = false;
                }
                idx += 1;
                continue;
            }
            let current = &merged[idx];
            if let BodyItem::Para(p) = current
                && p.is_bibl_start
            {
                in_bibl = !p.is_bibl_end;
                idx += 1;
                continue;
            }
            let next = merged.get(idx + 1);
            // The index of the table, its list level, and the index of its
            // caption paragraph.
            let table = match (current, next) {
                (BodyItem::Para(p), Some(BodyItem::Table(_, level, _)))
                    if is_caption_style(&p.style_names) =>
                {
                    Some((idx + 1, *level, Some(idx)))
                }
                (BodyItem::Table(_, level, _), Some(BodyItem::Para(p)))
                    if is_caption_style(&p.style_names) =>
                {
                    Some((idx, *level, Some(idx + 1)))
                }
                (BodyItem::Table(_, level, _), _) => Some((idx, *level, None)),
                _ => None,
            };
            if let Some(place) = table {
                idx = self.emit_table(merged, idx, place, list_counters, blocks);
                continue;
            }

            let BodyItem::Para(p) = current else {
                idx += 1;
                continue;
            };

            if !p.caption_blocks().is_empty()
                && let Some(fig) = try_make_figure(&p.inlines, p.caption_blocks())
            {
                blocks.push(fig);
                blocks.extend(take_extra(merged, idx));
                self.needs_post_trim = true;
                idx += 1;
                continue;
            }
            if is_image_only_inlines(&p.inlines)
                && let Some(BodyItem::Para(next_p)) = merged.get(idx + 1)
                && is_caption_style(&next_p.style_names)
                && !next_p.inlines.is_empty()
                && let Some(fig) =
                    try_make_figure(&p.inlines, &[Block::Para(next_p.inlines.clone())])
            {
                blocks.extend(take_extra(merged, idx));
                blocks.push(fig);
                blocks.extend(take_extra(merged, idx + 1));
                self.needs_post_trim = true;
                idx += 2;
                continue;
            }

            if is_source_code_style(&p.style_names) && !p.style_names.is_blockquote() {
                idx = self.emit_source_code(merged, idx, blocks);
                continue;
            }

            // `trim_para_edges` gives an empty list. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps such
            // a heading (it counts for the identifiers of later headings)
            // and such a leading metadata paragraph, also with a bottom
            // border: neither gives a horizontal rule.
            if !is_source_code_style(&p.style_names)
                && p.inlines
                    .iter()
                    .all(|i| matches!(i, Inline::Space | Inline::SoftBreak | Inline::LineBreak))
                && !(allow_lists && self.para_list_info(p).is_some())
                && !(self.keep_heading_edges()
                    && (heading_info(&p.style_names).is_some()
                        || (allow_meta
                            && meta_style_key(&p.style_names).is_some()
                            && blocks.iter().all(is_meta_div))))
            {
                has_definitions |= self.emit_empty_para(merged, idx, allow_meta, blocks);
                idx += 1;
                continue;
            }

            if allow_meta && let Some(meta_key) = meta_style_key(&p.style_names) {
                self.has_meta_divs = true;
                blocks.push(Block::div(
                    Attr::new(
                        "",
                        vec!["__docx_meta".into_text()],
                        vec![("key".into_text(), meta_key.into_text())],
                    ),
                    vec![Block::Para(take_inlines(merged, idx))],
                ));
                blocks.extend(take_extra(merged, idx));
                idx += 1;
                continue;
            }

            if let Some(heading) = heading_info(&p.style_names) {
                self.emit_heading(merged, idx, heading, allow_meta, blocks);
                idx += 1;
                continue;
            }

            if allow_lists && let Some((num_id, ilvl, resolved)) = self.para_list_info(p) {
                let num_id = text_from(num_id);
                let root = ListRoot {
                    num_id: &num_id,
                    ilvl,
                    resolved,
                };
                let (list_block, next_idx) =
                    self.consume_list(merged, idx, root, list_counters, 0)?;
                blocks.push(list_block);
                idx = next_idx;
                continue;
            }

            if is_blockquote_para(p) {
                let (end, definition) = self.emit_blockquote(merged, idx, blocks);
                has_definitions |= definition;
                idx = end;
                continue;
            }

            has_definitions |= self.emit_para(merged, idx, blocks);
            idx += 1;
        }
        for_each_origin(
            &mut origins,
            item_origins.as_deref().unwrap_or_default(),
            &mut previous,
            idx,
            blocks.len(),
        );
        if has_definitions {
            join_definitions(blocks, first_block, origins);
            self.needs_post_trim = true;
        }
        items.clear();
        Ok(())
    }

    fn emit_table(
        &mut self,
        merged: &mut [BodyItem],
        idx: usize,
        place: (usize, Option<i64>, Option<usize>),
        list_counters: &mut ListCounters,
        blocks: &mut Vec<Block>,
    ) -> usize {
        let (table_idx, level, caption_idx) = place;
        if let Some(level) = level {
            reset_deeper_lists(list_counters, level);
        }
        let mut table = match merged.at_mut(table_idx) {
            BodyItem::Table(table, ..) => std::mem::take(table),
            BodyItem::Para(_) => Box::default(),
        };
        let mut caption_extra = Vec::new();
        if let Some(BodyItem::Para(p)) = caption_idx.map(|i| merged.at_mut(i)) {
            table.caption.long = caption_blocks(p);
            caption_extra = p.take_extra_blocks();
        }
        blocks.push(Block::Table(table));
        blocks.extend(caption_extra);
        self.needs_post_trim = true;
        idx + 1 + usize::from(caption_idx.is_some())
    }

    fn emit_source_code(
        &mut self,
        merged: &mut [BodyItem],
        idx: usize,
        blocks: &mut Vec<Block>,
    ) -> usize {
        let BodyItem::Para(p) = &merged[idx] else {
            return idx + 1;
        };
        if self.keep_styles() {
            let name = primary_style_name(&p.style_names).unwrap_or("Source Code");
            let name_text: Text = name.into_text();
            let rule = p.rule;
            let code = take_source_code_text(merged, idx);
            blocks.push(Block::div(
                Attr::new("", vec![], vec![("custom-style".into_text(), name_text)]),
                vec![Block::code_block(Attr::default(), code)],
            ));
            if rule {
                blocks.push(Block::HorizontalRule);
            }
            blocks.extend(take_extra(merged, idx));
            return idx + 1;
        }
        let mut rule = p.rule;
        let mut joined = take_source_code_text(merged, idx);
        let mut end = idx + 1;
        while !rule && let Some(BodyItem::Para(next_p)) = merged.get_mut(end) {
            if is_source_code_style(&next_p.style_names) && !next_p.style_names.is_blockquote() {
                joined.push('\n');
                append_source_code_inlines(&mut next_p.inlines, &mut joined);
                rule = next_p.rule;
                end += 1;
            } else {
                break;
            }
        }
        if !joined.is_empty() || self.empty_paragraphs() {
            blocks.push(Block::code_block(Attr::default(), joined));
        }
        if rule {
            blocks.push(Block::HorizontalRule);
        }
        blocks.extend(take_extra(merged, idx));
        end
    }

    fn emit_empty_para(
        &mut self,
        merged: &mut [BodyItem],
        idx: usize,
        allow_meta: bool,
        blocks: &mut Vec<Block>,
    ) -> bool {
        let BodyItem::Para(p) = &merged[idx] else {
            return false;
        };
        let rule = p.rule;
        let only_rule = p.only_rule;
        let definition = definition_class(&p.style_names);
        blocks.extend(take_extra(merged, idx));
        // Pandoc drops the empty paragraphs at the start of the body.
        let starts_body = self.shadow.is_none() && allow_meta && blocks.iter().all(is_meta_div);
        let mut has_definition = false;
        if starts_body {
            if rule && only_rule {
                blocks.push(Block::HorizontalRule);
            }
        } else {
            if self.empty_paragraphs() && !(rule && only_rule) {
                let para = Block::Para(Vec::new());
                if let Some(class) = definition {
                    blocks.push(definition_div(class, para));
                    has_definition = true;
                } else {
                    blocks.push(para);
                }
            }
            if rule {
                blocks.push(Block::HorizontalRule);
            }
        }
        has_definition
    }

    fn emit_heading(
        &mut self,
        merged: &mut [BodyItem],
        idx: usize,
        heading: (i64, Option<Text>),
        allow_meta: bool,
        blocks: &mut Vec<Block>,
    ) {
        let BodyItem::Para(p) = &merged[idx] else {
            return;
        };
        let (level, custom_class) = heading;
        self.has_headings = true;
        if !allow_meta {
            self.has_nested_headings = true;
        }
        let attributes = if self.shadow.is_some() && custom_class.is_some() {
            primary_style_name(&p.style_names)
                .map(|name| ("custom-style".into_text(), name.into_text()))
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        let classes = custom_class.into_iter().collect();
        let mut inlines = take_inlines(merged, idx);
        if !self.keep_heading_edges() {
            trim_para_edges_in_place(&mut inlines);
        }
        blocks.push(Block::header(
            level,
            Attr::new("", classes, attributes),
            inlines,
        ));
        blocks.extend(take_extra(merged, idx));
    }

    fn emit_blockquote(
        &mut self,
        merged: &mut [BodyItem],
        idx: usize,
        blocks: &mut Vec<Block>,
    ) -> (usize, bool) {
        let BodyItem::Para(p) = &merged[idx] else {
            return (idx + 1, false);
        };
        let style_name = primary_style_name(&p.style_names).map(Text::new);
        let definition = definition_class(&p.style_names);
        let explicit = p.props.has_explicit_style;
        let mut rule = p.rule;
        let mut quote_paras: Vec<Block> = Vec::new();
        let mut extras: Vec<Block> = Vec::new();
        let mut end = idx;
        if self.keep_styles() {
            if is_source_code_style(&p.style_names) {
                let code = take_source_code_text(merged, idx);
                quote_paras.push(Block::code_block(Attr::default(), code));
            } else {
                let mut first_inlines = take_inlines(merged, idx);
                trim_para_edges_in_place(&mut first_inlines);
                quote_paras.push(Block::Para(first_inlines));
            }
            extras.extend(take_extra(merged, idx));
            end = idx + 1;
        } else {
            while let Some(BodyItem::Para(cur_p)) = merged.get(end) {
                if end > idx
                    && (definition.is_some()
                        || definition_class(&cur_p.style_names).is_some()
                        || !(is_blockquote_para(cur_p)
                            && (is_source_code_style(&cur_p.style_names)
                                || !cur_p.inlines.is_empty())))
                {
                    break;
                }
                let is_code = is_source_code_style(&cur_p.style_names);
                rule = cur_p.rule;
                if is_code {
                    let mut joined = take_source_code_text(merged, end);
                    extras.extend(take_extra(merged, end));
                    end += 1;
                    while !rule && let Some(BodyItem::Para(next_p)) = merged.get_mut(end) {
                        if is_source_code_style(&next_p.style_names)
                            && next_p.style_names.is_blockquote()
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
                    let mut inlines = take_inlines(merged, end);
                    trim_para_edges_in_place(&mut inlines);
                    quote_paras.push(Block::Para(inlines));
                    extras.extend(take_extra(merged, end));
                    end += 1;
                }
                if rule {
                    break;
                }
            }
        }
        let bq = Block::BlockQuote(quote_paras);
        let mut has_definition = false;
        if let Some(class) = definition {
            blocks.push(definition_div(class, bq));
            has_definition = true;
        } else if self.keep_styles()
            && explicit
            && let Some(sn) = style_name
            && !is_compact_style_name(&sn)
        {
            blocks.push(Block::div(
                Attr::new("", vec![], vec![("custom-style".into_text(), sn)]),
                vec![bq],
            ));
        } else {
            blocks.push(bq);
        }
        if rule {
            blocks.push(Block::HorizontalRule);
        }
        blocks.extend(extras);
        (end, has_definition)
    }

    fn emit_para(&mut self, merged: &mut [BodyItem], idx: usize, blocks: &mut Vec<Block>) -> bool {
        let BodyItem::Para(p) = &merged[idx] else {
            return false;
        };
        let is_compact = is_compact_style(&p.style_names);
        let definition = definition_class(&p.style_names);
        let custom_style = if definition.is_some() {
            None
        } else if self.keep_styles() && p.props.has_explicit_style && !is_compact {
            primary_style_name(&p.style_names).map(Text::from)
        } else {
            None
        };
        let rule = p.rule;
        let holds_moved_text = p.holds_moved_text;
        blocks.extend(take_extra(merged, idx));
        let mut inlines = take_inlines(merged, idx);
        if !holds_moved_text {
            trim_para_edges_in_place(&mut inlines);
        }
        let para = if is_compact {
            Block::Plain(inlines)
        } else {
            Block::Para(inlines)
        };
        let mut has_definition = false;
        if let Some(class) = definition {
            blocks.push(definition_div(class, para));
            has_definition = true;
        } else if let Some(sn) = custom_style {
            blocks.push(Block::div(
                Attr::new("", vec![], vec![("custom-style".into_text(), sn)]),
                vec![para],
            ));
        } else {
            blocks.push(para);
        }
        if rule {
            blocks.push(Block::HorizontalRule);
        }
        has_definition
    }
}

/// Takes the inlines of the paragraph at `idx`.
fn take_inlines(items: &mut [BodyItem], idx: usize) -> Vec<Inline> {
    match items.get_mut(idx) {
        Some(BodyItem::Para(p)) => std::mem::take(&mut p.inlines),
        _ => Vec::new(),
    }
}

/// Takes the extra blocks of the paragraph at `idx`.
fn take_extra(items: &mut [BodyItem], idx: usize) -> Vec<Block> {
    match items.get_mut(idx) {
        Some(BodyItem::Para(p)) => p.take_extra_blocks(),
        _ => Vec::new(),
    }
}

/// The part of `inlines` that `trim_para_edges` keeps.
fn trimmed_para_edges(inlines: &[Inline]) -> &[Inline] {
    let is_edge = |i: &Inline| matches!(i, Inline::Space | Inline::SoftBreak | Inline::LineBreak);
    let start = inlines.iter().take_while(|i| is_edge(i)).count();
    let end = inlines.len()
        - inlines
            .at(start..)
            .iter()
            .rev()
            .take_while(|i| is_edge(i))
            .count();
    inlines.at(start..end)
}

fn is_image_only_inlines(inlines: &[Inline]) -> bool {
    matches!(trimmed_para_edges(inlines), [Inline::Image(..)])
}

fn try_make_figure(inlines: &[Inline], caption_blocks: &[Block]) -> Option<Block> {
    let trimmed = trimmed_para_edges(inlines);
    let has_image = trimmed.iter().any(|i| matches!(i, Inline::Image(..)));
    if !has_image {
        return None;
    }
    Some(Block::figure(
        Attr::default(),
        Caption {
            short: None,
            long: caption_blocks.to_vec(),
        },
        vec![Block::Plain(trimmed.to_vec())],
    ))
}

fn primary_style_name(names: &StyleNames) -> Option<&str> {
    names.first()
}

fn is_compact_style_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("Compact")
}

#[inline]
fn is_compact_style(names: &StyleNames) -> bool {
    names.is_compact()
}

#[inline]
pub(super) fn is_source_code_style(names: &StyleNames) -> bool {
    names.is_source_code()
}

fn caption_blocks(p: &ParsedPara) -> Vec<Block> {
    let text = (!p.inlines.is_empty()).then(|| Block::Para(p.inlines.clone()));
    let rule = p.rule.then_some(Block::HorizontalRule);
    text.into_iter().chain(rule).collect()
}

#[inline]
pub(super) fn is_caption_style(names: &StyleNames) -> bool {
    names.is_caption()
}

/// The class of the Div of a `Definition Term` or `Definition` paragraph:
/// the style name with `-` for each space.
fn definition_class(names: &StyleNames) -> Option<Text> {
    if names.is_def_term() || names.is_def_body() {
        primary_style_name(names).map(|name| name.replace(' ', "-").into_text())
    } else {
        None
    }
}

fn definition_div(class: Text, block: Block) -> Block {
    Block::div(Attr::new("", vec![class], vec![]), vec![block])
}

/// The content of a Div whose only class is `class`.
fn definition_part<'b>(block: &'b Block, class: &str) -> Option<&'b [Block]> {
    let Block::Div(div) = block else {
        return None;
    };
    let (attr, content) = &**div;
    (attr.id.is_empty() && attr.attributes.is_empty() && attr.classes.as_slice() == [class])
        .then_some(content.as_slice())
}

/// Joins each `Definition-Term` Div and the `Definition` Divs after it into
/// a definition list entry, and adjacent entries into one list, from
/// `blocks[first..]`. A Div without a partner stays. `origins` holds the
/// source range of each block and changes with it.
fn join_definitions(
    blocks: &mut Vec<Block>,
    first: usize,
    mut origins: Option<&mut Vec<Option<Range<usize>>>>,
) {
    let tail = blocks.split_from(first);
    let tail_origins = origins
        .as_mut()
        .map(|origins| origins.split_off(first.min(origins.len())))
        .unwrap_or_default();
    let origin = |index: usize| tail_origins.get(index).cloned().flatten();
    let mut joined_last = false;
    let mut index = 0;
    while index < tail.len() {
        let end = (index + 1..tail.len())
            .find(|&next| definition_part(tail.at(next), "Definition").is_none())
            .unwrap_or(tail.len());
        let Some(term) =
            definition_part(tail.at(index), "Definition-Term").filter(|_| end > index + 1)
        else {
            blocks.push(tail.at(index).clone());
            if let Some(origins) = origins.as_mut() {
                origins.push(origin(index));
            }
            joined_last = false;
            index += 1;
            continue;
        };
        let term = match term {
            [Block::Para(inlines) | Block::Plain(inlines)] => inlines.clone(),
            _ => Vec::new(),
        };
        let definition: Vec<Block> = tail[index + 1..end]
            .iter()
            .filter_map(|block| definition_part(block, "Definition"))
            .flatten()
            .cloned()
            .collect();
        let range = (index..end)
            .map(origin)
            .collect::<Option<Vec<_>>>()
            .and_then(|ranges| Some(ranges.first()?.start..ranges.last()?.end));
        match blocks.last_mut() {
            Some(Block::DefinitionList(entries)) if joined_last => {
                entries.push((term, vec![definition]));
                if let Some(last) = origins.as_mut().and_then(|origins| origins.last_mut()) {
                    *last = last
                        .clone()
                        .zip(range)
                        .map(|(before, after)| before.start..after.end);
                }
            }
            _ => {
                blocks.push(Block::DefinitionList(vec![(term, vec![definition])]));
                if let Some(origins) = origins.as_mut() {
                    origins.push(range);
                }
            }
        }
        joined_last = true;
        index = end;
    }
}

#[inline]
fn is_blockquote_para(p: &ParsedPara) -> bool {
    if p.style_names.is_blockquote() {
        return true;
    }
    // Direct paragraph left indent relative to the style's own indent (oracle-verified):
    // Only triggers when `w:pPr/w:ind/@w:left` is directly present on the paragraph,
    // `direct_left - direct_hanging > 0`, and `direct_left - direct_hanging > style_indent_left`.
    // Both indents come from the document, so the difference uses `i128`.
    if p.props.num_pr.is_none()
        && let Some(direct_left) = p.props.direct_indent_left
    {
        let eff = i128::from(direct_left) - i128::from(p.props.direct_indent_hanging.unwrap_or(0));
        if eff > 0 && eff > i128::from(p.props.style_indent_left) {
            return true;
        }
    }
    false
}

#[inline(always)]
fn meta_style_key(names: &StyleNames) -> Option<&'static str> {
    names.meta_key()
}

/// Returns true for the `__docx_meta` division of a metadata paragraph.
fn is_meta_div(block: &Block) -> bool {
    matches!(block, Block::Div(b) if b.0.classes.iter().any(|c| c == "__docx_meta"))
}

fn for_each_origin(
    origins: &mut Option<&mut Vec<Option<Range<usize>>>>,
    item_origins: &[Option<Range<usize>>],
    previous: &mut (usize, usize),
    item_end: usize,
    block_end: usize,
) {
    if let Some(origins) = origins {
        let block_count = block_end - previous.1;
        if block_count == 1 {
            let items = item_origins.at(previous.0..item_end);
            let contiguous = items.iter().all(Option::is_some);
            let range = items
                .first()
                .zip(items.last())
                .and_then(|(first, last)| Some(first.as_ref()?.start..last.as_ref()?.end))
                .filter(|_| contiguous);
            origins.push(range);
        } else {
            origins.resize(block_end, None);
        }
        *previous = (item_end, block_end);
    }
}

fn take_source_code_text(items: &mut [BodyItem], idx: usize) -> Text {
    let BodyItem::Para(p) = items.at_mut(idx) else {
        return Text::default();
    };
    let mut inlines = std::mem::take(&mut p.inlines);
    if inlines.len() == 1
        && let Some(Inline::Str(text)) = inlines.pop()
    {
        return text;
    }
    stringify(&inlines)
}

fn append_source_code_inlines(inlines: &mut Vec<Inline>, out: &mut Text) {
    let taken = std::mem::take(inlines);
    if let [Inline::Str(text)] = taken.as_slice() {
        out.push_str(text);
    } else if !taken.is_empty() {
        out.push_str(&stringify(&taken));
    }
}

fn has_surviving_text(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inl| match inl {
        Inline::Space | Inline::SoftBreak => false,
        Inline::Span(b) => has_surviving_text(&b.1),
        _ => true,
    })
}
