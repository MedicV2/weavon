use std::sync::Arc;
use weavon_ast::slicing::EditExt as _;

use crate::VecResult;
use crate::scene::{ClipPath, Item, TextAnchor, TextChunk, TextItem, TextSpan, Transform};

use super::style::{BaselineAlign, StyleState, apply_properties, parse_first_length};
use super::{Child, SvgParser, limit_err};

struct RawTextSpan {
    span: TextSpan,
    preserve_space: bool,
}

struct TextChunkBuilder {
    chunk_x: f64,
    chunk_y: f64,
    chunk_anchor: TextAnchor,
    cur_dy: f64,
    pending_dx: f64,
    spans: Vec<RawTextSpan>,
    prev_ws: bool,
    has_text: bool,
}

fn baseline_align_offset(style: &StyleState) -> f64 {
    match style.dominant_baseline {
        BaselineAlign::Auto => 0.0,
        BaselineAlign::Central => style.font_size * 0.35,
        BaselineAlign::Hanging => style.font_size * 0.8,
        BaselineAlign::TextAfterEdge => -style.font_size * 0.2,
    }
}

enum EitherText {
    TextIndex(usize),
    Elem(usize),
}

fn normalize_chunk_text(
    raw: &str,
    preserve_space: bool,
    strip_leading: bool,
    mut prev_ws: bool,
    max_bytes: usize,
) -> VecResult<String> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::with_capacity(raw.len().min(max_bytes.min(4096)));
    if preserve_space {
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            let mapped = if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                ' '
            } else if ch == '\n' || ch == '\t' {
                ' '
            } else {
                ch
            };
            if out.len().saturating_add(mapped.len_utf8()) > max_bytes {
                return Err(limit_err("max_text_bytes"));
            }
            out.push(mapped);
        }
        return Ok(out);
    }
    let mut started = !strip_leading;
    for ch in raw.chars() {
        if ch.is_ascii_whitespace() {
            if !started || prev_ws {
                continue;
            }
            if out.len() >= max_bytes {
                return Err(limit_err("max_text_bytes"));
            }
            out.push(' ');
            prev_ws = true;
        } else {
            if out.len().saturating_add(ch.len_utf8()) > max_bytes {
                return Err(limit_err("max_text_bytes"));
            }
            out.push(ch);
            started = true;
            prev_ws = false;
        }
    }
    Ok(out)
}

impl SvgParser<'_> {
    pub(super) fn emit_text_element(
        &mut self,
        node_id: usize,
        style: &StyleState,
        xform: Transform,
        depth: usize,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        let (base_x, base_y) = {
            let Some(node) = self.nodes.get(node_id) else {
                return Ok(());
            };
            let x = node
                .attr("x")
                .and_then(|v| parse_first_length(v, self.viewport_w, style.font_size))
                .unwrap_or(0.0);
            let y = node
                .attr("y")
                .and_then(|v| parse_first_length(v, self.viewport_h, style.font_size))
                .unwrap_or(0.0);
            let dx = node
                .attr("dx")
                .and_then(|v| parse_first_length(v, self.viewport_w, style.font_size))
                .unwrap_or(0.0);
            let dy = node
                .attr("dy")
                .and_then(|v| parse_first_length(v, self.viewport_h, style.font_size))
                .unwrap_or(0.0);
            (x + dx, y + dy)
        };
        let mut builder = TextChunkBuilder {
            chunk_x: base_x,
            chunk_y: base_y,
            chunk_anchor: style.text_anchor,
            cur_dy: 0.0,
            pending_dx: 0.0,
            spans: Vec::new(),
            prev_ws: false,
            has_text: false,
        };
        self.visit_text_children(node_id, style, depth, &mut builder, xform, items)?;
        self.flush_text_chunk(&mut builder, style.clip.clone(), xform, items)
    }

    fn visit_text_children(
        &mut self,
        node_id: usize,
        style: &StyleState,
        depth: usize,
        builder: &mut TextChunkBuilder,
        xform: Transform,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        let child_count = self.nodes.get(node_id).map_or(0, |n| n.children.len());
        self.ancestors.push(node_id);
        let mut res = Ok(());
        for child_idx in 0..child_count {
            let child_kind = match self
                .nodes
                .get(node_id)
                .and_then(|n| n.children.get(child_idx))
            {
                Some(Child::Text(_)) => EitherText::TextIndex(child_idx),
                Some(Child::Element(id)) => EitherText::Elem(*id),
                None => continue,
            };
            match child_kind {
                EitherText::TextIndex(idx) => {
                    if !style.visible {
                        continue;
                    }
                    let normalized = {
                        let Some(Child::Text(raw)) =
                            self.nodes.get(node_id).and_then(|n| n.children.get(idx))
                        else {
                            continue;
                        };
                        match normalize_chunk_text(
                            raw,
                            style.preserve_space,
                            !builder.has_text,
                            builder.prev_ws,
                            self.remaining_text_bytes(),
                        ) {
                            Ok(s) => s,
                            Err(err) => {
                                res = Err(err);
                                break;
                            }
                        }
                    };
                    if normalized.is_empty() {
                        continue;
                    }
                    let y_offset =
                        builder.cur_dy + baseline_align_offset(style) + style.baseline_shift;
                    let dx = std::mem::take(&mut builder.pending_dx);
                    let fill = self.resolve_fill(style).map(|mut f| {
                        f.opacity *= style.opacity;
                        f
                    });
                    let stroke = self.resolve_stroke(style).map(|mut s| {
                        s.opacity *= style.opacity;
                        s
                    });
                    builder.has_text = true;
                    builder.prev_ws = !style.preserve_space && normalized.ends_with(' ');
                    builder.spans.push(RawTextSpan {
                        span: TextSpan {
                            text: normalized,
                            dx,
                            y_offset,
                            font_family: style.font_family.clone(),
                            font_size: style.font_size,
                            bold: style.bold,
                            italic: style.italic,
                            fill,
                            stroke,
                        },
                        preserve_space: style.preserve_space,
                    });
                }
                EitherText::Elem(cid) => {
                    let is_inline_text = self.nodes.get(cid).is_some_and(|n| {
                        n.tag.eq_ignore_ascii_case("tspan") || n.tag.eq_ignore_ascii_case("a")
                    });
                    if !is_inline_text {
                        continue;
                    }
                    if depth + 1 > self.limits.max_depth {
                        res = Err(limit_err("max_depth"));
                        break;
                    }
                    if let Err(err) = self.charge_visit() {
                        res = Err(err);
                        break;
                    }
                    let tprops = self.collect_properties(cid);
                    if tprops
                        .get("display")
                        .is_some_and(|v| v.eq_ignore_ascii_case("none"))
                    {
                        continue;
                    }
                    let tstyle = apply_properties(style, &tprops);
                    let (explicit_x, explicit_y, dx, dy) = {
                        let Some(tnode) = self.nodes.get(cid) else {
                            continue;
                        };
                        let x = tnode
                            .attr("x")
                            .and_then(|v| parse_first_length(v, self.viewport_w, tstyle.font_size));
                        let y = tnode
                            .attr("y")
                            .and_then(|v| parse_first_length(v, self.viewport_h, tstyle.font_size));
                        let dx = tnode
                            .attr("dx")
                            .and_then(|v| parse_first_length(v, self.viewport_w, tstyle.font_size))
                            .unwrap_or(0.0);
                        let dy = tnode
                            .attr("dy")
                            .and_then(|v| parse_first_length(v, self.viewport_h, tstyle.font_size))
                            .unwrap_or(0.0);
                        (x, y, dx, dy)
                    };
                    if explicit_x.is_some() || explicit_y.is_some() {
                        if let Err(err) =
                            self.flush_text_chunk(builder, style.clip.clone(), xform, items)
                        {
                            res = Err(err);
                            break;
                        }
                        let next_x = explicit_x.unwrap_or(builder.chunk_x) + dx;
                        let next_y = explicit_y.unwrap_or(builder.chunk_y + builder.cur_dy) + dy;
                        builder.chunk_x = next_x;
                        builder.chunk_y = next_y;
                        builder.chunk_anchor = tstyle.text_anchor;
                        builder.cur_dy = 0.0;
                        builder.pending_dx = 0.0;
                        builder.has_text = false;
                        builder.prev_ws = false;
                    } else {
                        builder.pending_dx += dx;
                        builder.cur_dy += dy;
                    }
                    if let Err(err) =
                        self.visit_text_children(cid, &tstyle, depth + 1, builder, xform, items)
                    {
                        res = Err(err);
                        break;
                    }
                }
            }
        }
        self.ancestors.pop();
        res
    }

    fn flush_text_chunk(
        &mut self,
        builder: &mut TextChunkBuilder,
        clip: Option<Arc<[ClipPath]>>,
        xform: Transform,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        let mut raw_spans = std::mem::take(&mut builder.spans);
        // Trim trailing collapsible whitespace at the end of the text chunk.
        while let Some(last) = raw_spans.last_mut() {
            if last.preserve_space {
                break;
            }
            let trimmed_len = last
                .span
                .text
                .trim_end_matches(|c: char| c.is_ascii_whitespace())
                .len();
            if trimmed_len == 0 {
                raw_spans.pop();
            } else {
                last.span.text.truncate_at(trimmed_len);
                break;
            }
        }
        if raw_spans.is_empty() {
            return Ok(());
        }
        self.charge_item()?;
        for raw in &raw_spans {
            self.charge_text_bytes(raw.span.text.len())?;
        }
        if raw_spans.len() == 1 {
            let single = raw_spans.remove_at(0).span;
            items.push(Item::Text(TextItem {
                text: single.text,
                x: builder.chunk_x + single.dx,
                y: builder.chunk_y + single.y_offset,
                font_family: single.font_family,
                font_size: single.font_size,
                bold: single.bold,
                italic: single.italic,
                anchor: builder.chunk_anchor,
                fill: single.fill,
                stroke: single.stroke,
                transform: xform,
                clip,
            }));
        } else {
            items.push(Item::TextChunk(TextChunk {
                x: builder.chunk_x,
                y: builder.chunk_y,
                anchor: builder.chunk_anchor,
                spans: raw_spans.into_iter().map(|r| r.span).collect(),
                transform: xform,
                clip,
            }));
        }
        Ok(())
    }
}
