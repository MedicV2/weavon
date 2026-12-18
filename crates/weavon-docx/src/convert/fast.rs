use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'b> Converter<'a, 'b> {
    fn render_fast_runs<'s>(
        &mut self,
        runs: &[FastRun],
        text: FastText<'s>,
        doc_rels: &parts::RelsIndex,
        mode: FastRunMode,
        deferred_heading_bms: &mut Vec<&'s str>,
    ) -> Result<Option<(Vec<Inline>, bool)>> {
        let mut scratch = std::mem::take(&mut self.inline_scratch);
        scratch.clear();
        let mut has_non_ws = false;
        let mut prev_is_fmt = false;
        let mut bailed = false;
        let mut str_merge_floor = 0usize;

        for (run_idx, &run) in runs.iter().enumerate() {
            match run {
                FastRun::Space => {
                    if !matches!(scratch.last(), Some(Inline::Space | Inline::SoftBreak)) {
                        scratch.push(Inline::Space);
                    }
                    prev_is_fmt = false;
                }
                FastRun::Text {
                    kind,
                    text_start,
                    text_len_and_flags,
                } => {
                    let (run_text, is_ascii) = text.text(text_start, text_len_and_flags);
                    if !is_ascii && has_pua_char(run_text) {
                        bailed = true;
                        break;
                    }
                    if run_text.is_empty() {
                        continue;
                    }
                    if kind == FastTextKind::Plain {
                        has_non_ws |= push_text_tokens(run_text, &mut scratch, str_merge_floor);
                        prev_is_fmt = false;
                    } else {
                        if prev_is_fmt || has_edge_ws(run_text) {
                            bailed = true;
                            break;
                        }
                        let mut inner = Vec::with_capacity(3);
                        push_text_tokens(run_text, &mut inner, 0);
                        scratch.push(if kind == FastTextKind::Bold {
                            Inline::Strong(inner)
                        } else {
                            Inline::Emph(inner)
                        });
                        has_non_ws = true;
                        prev_is_fmt = true;
                    }
                }
                FastRun::Styled {
                    style_start,
                    style_len,
                    text_start,
                    text_len_and_flags,
                } => {
                    let (run_text, is_ascii) = text.text(text_start, text_len_and_flags);
                    if !is_ascii && has_pua_char(run_text) {
                        bailed = true;
                        break;
                    }
                    if run_text.is_empty() {
                        continue;
                    }
                    let sid = text.slice(style_start, style_len);
                    match self
                        .styles
                        .classify_run_style_fast(sid, mode.keep_styles, false)
                    {
                        FastRunStyle::PlainCode => {
                            if matches!(scratch.last(), Some(Inline::Code(_))) {
                                bailed = true;
                                break;
                            }
                            scratch.push(Inline::code(Attr::default(), run_text.into_text()));
                            has_non_ws = true;
                            prev_is_fmt = false;
                        }
                        FastRunStyle::Plain => {
                            has_non_ws |= push_text_tokens(run_text, &mut scratch, str_merge_floor);
                            prev_is_fmt = false;
                        }
                        FastRunStyle::Other => {
                            bailed = true;
                            break;
                        }
                    }
                }
                FastRun::Hyperlink(link_idx) => {
                    let link = text.links.copy_at(link_idx as usize);
                    let Some(inline) = self.fast_link(link, text, doc_rels, mode.keep_styles)
                    else {
                        bailed = true;
                        break;
                    };
                    scratch.push(inline);
                    has_non_ws = true;
                    prev_is_fmt = false;
                }
                FastRun::LineBreak => {
                    scratch.push(Inline::LineBreak);
                    prev_is_fmt = false;
                }
                FastRun::OMath { start, end } => {
                    let body = text.source.at(start as usize..end as usize);
                    let tex = omml_fast_runs_to_tex(body);
                    scratch.push(Inline::Math(MathType::InlineMath, tex));
                    has_non_ws = true;
                    prev_is_fmt = false;
                }
                FastRun::Bookmark {
                    name_start,
                    name_len,
                } if mode.allow_notes_and_bookmarks => {
                    let name = text.slice(name_start, name_len);
                    if name.eq_ignore_ascii_case("_GoBack") {
                        bailed = true;
                        break;
                    }
                    let next_is_space = matches!(runs.get(run_idx + 1), Some(FastRun::Space));
                    let prev_is_space =
                        matches!(scratch.last(), Some(Inline::Space | Inline::SoftBreak));
                    if mode.defer_heading_bookmarks && !prev_is_space && !next_is_space {
                        deferred_heading_bms.push(name);
                        // Preserve inline boundary separation at the bookmark so adjacent
                        // plain text runs do not coalesce into a single `Str`.
                        str_merge_floor = scratch.len();
                    } else {
                        if prev_is_fmt {
                            bailed = true;
                            break;
                        }
                        self.has_anchors = true;
                        self.anchor_count += 1;
                        scratch.push(Inline::span(
                            Attr::new(name, vec!["anchor".into_text()], vec![]),
                            Vec::new(),
                        ));
                        has_non_ws = true;
                        prev_is_fmt = false;
                    }
                }
                FastRun::FootnoteRef { id_start, id_len } if mode.allow_notes_and_bookmarks => {
                    let note =
                        self.expand_note(NoteKind::Footnote, text.slice(id_start, id_len))?;
                    scratch.push(note);
                    has_non_ws = true;
                    prev_is_fmt = false;
                }
                FastRun::EndnoteRef { id_start, id_len } if mode.allow_notes_and_bookmarks => {
                    let note = self.expand_note(NoteKind::Endnote, text.slice(id_start, id_len))?;
                    scratch.push(note);
                    has_non_ws = true;
                    prev_is_fmt = false;
                }
                FastRun::Bookmark { .. }
                | FastRun::FootnoteRef { .. }
                | FastRun::EndnoteRef { .. } => {
                    bailed = true;
                    break;
                }
            }
        }

        if bailed {
            scratch.clear();
            self.inline_scratch = scratch;
            return Ok(None);
        }
        let exact = if scratch.is_empty() {
            Vec::new()
        } else {
            let mut exact = Vec::with_capacity(scratch.len());
            exact.append(&mut scratch);
            exact
        };
        self.inline_scratch = scratch;
        Ok(Some((exact, has_non_ws)))
    }

    fn fast_link(
        &mut self,
        link: FastLink,
        text: FastText<'_>,
        doc_rels: &parts::RelsIndex,
        keep_styles: bool,
    ) -> Option<Inline> {
        let (link_text, is_ascii) = text.text(link.text_start, link.text_len_and_flags);
        if link_text.is_empty() || (!is_ascii && has_pua_char(link_text)) || has_edge_ws(link_text)
        {
            return None;
        }
        let rel = doc_rels.get(text.slice(link.rid_start, link.rid_len))?;
        if rel.target.is_empty() {
            return None;
        }
        if rel.target.starts_with('#') {
            self.has_hash_links = true;
        }
        if link.style_len > 0 {
            let sid = text.slice(link.style_start, link.style_len);
            if self.styles.classify_run_style_fast(sid, keep_styles, true) != FastRunStyle::Plain {
                return None;
            }
        }
        let mut inner = Vec::with_capacity(3);
        push_text_tokens(link_text, &mut inner, 0);
        let tip = text.slice(link.tip_start, link.tip_len);
        Some(Inline::link(
            Attr::default(),
            inner,
            Target::new(rel.target, tip),
        ))
    }

    fn fast_snapshot(&self) -> FastSnapshot {
        FastSnapshot {
            anchor_count: self.anchor_count,
            has_anchors: self.has_anchors,
            has_hash_links: self.has_hash_links,
            has_notes: self.has_notes,
            has_comments: self.has_comments,
            expanded_nodes_used: self.expanded_nodes_used,
            expanded_text_bytes_used: self.expanded_text_bytes_used,
        }
    }

    fn restore_fast_snapshot(&mut self, snapshot: FastSnapshot) {
        self.anchor_count = snapshot.anchor_count;
        self.has_anchors = snapshot.has_anchors;
        self.has_hash_links = snapshot.has_hash_links;
        self.has_notes = snapshot.has_notes;
        self.has_comments = snapshot.has_comments;
        self.expanded_nodes_used = snapshot.expanded_nodes_used;
        self.expanded_text_bytes_used = snapshot.expanded_text_bytes_used;
    }

    pub(super) fn try_fast_table(
        &mut self,
        view: FastTableView<'_>,
        doc_rels: &parts::RelsIndex,
        out: &mut Vec<BodyItem>,
    ) -> Result<bool> {
        self.context.check_deadline()?;
        let FastTableView {
            table,
            grid_widths,
            rows,
            cells,
            runs,
            text,
        } = view;
        if self.shadow.is_some()
            || self.keep_styles()
            || self.empty_paragraphs()
            || self.context.limits.max_nesting_depth < 4
            || rows.is_empty()
            || grid_widths.len() >= self.context.limits.max_table_cells
            || self.loose_comments.as_ref().is_some_and(|l| !l.is_empty())
        {
            return Ok(false);
        }
        let num_cols = (rows[0].cell_end - rows[0].cell_start) as usize;
        if num_cols == 0 || (!grid_widths.is_empty() && num_cols > grid_widths.len()) {
            return Ok(false);
        }
        let num_rows = rows.len();
        let total_cells = num_rows.saturating_mul(num_cols);
        if self.table_cells_used.saturating_add(total_cells) > self.context.limits.max_table_cells {
            return Ok(false);
        }
        let Some(header_count) = fast_table_header_count(rows, num_cols, table.tbl_look_first_row)
        else {
            return Ok(false);
        };
        if !self.fast_cell_styles_ok(cells, text) {
            return Ok(false);
        }

        let snapshot = self.fast_snapshot();
        let mut head_rows = Vec::with_capacity(header_count);
        let mut body_rows = Vec::with_capacity(num_rows - header_count);
        let mut unused_bms = Vec::new();

        for (r_idx, row) in rows.iter().enumerate() {
            let mut out_cells = Vec::with_capacity(num_cols);
            for cell in cells.at(row.cell_start as usize..row.cell_end as usize) {
                let cell_runs = runs.at(cell.run_start as usize..cell.run_end as usize);
                let Some((mut inlines, _)) = self.render_fast_runs(
                    cell_runs,
                    text,
                    doc_rels,
                    FastRunMode::CELL,
                    &mut unused_bms,
                )?
                else {
                    self.restore_fast_snapshot(snapshot);
                    return Ok(false);
                };
                trim_para_edges_in_place(&mut inlines);
                let content = if inlines.is_empty() {
                    Vec::new()
                } else {
                    vec![Block::Plain(inlines)]
                };
                out_cells.push(weavon_ast::Cell {
                    attr: Attr::default(),
                    align: cell.align,
                    row_span: 1,
                    col_span: 1,
                    content,
                });
            }
            let ast_row = weavon_ast::Row {
                attr: Attr::default(),
                cells: out_cells,
            };
            if r_idx < header_count {
                head_rows.push(ast_row);
            } else {
                body_rows.push(ast_row);
            }
        }

        // Column alignments come from the first body row, else from the
        // first row.
        let body_cells = rows
            .get(if header_count < num_rows {
                header_count
            } else {
                0
            })
            .map(|r| cells.at(r.cell_start as usize..r.cell_end as usize));
        let grid_widths = if table.grid_widths_valid {
            grid_widths
        } else {
            &[]
        };
        let col_specs = fast_col_specs(grid_widths, body_cells, num_cols, self.page_width);

        self.table_cells_used += total_cells;
        let table = Box::new(Table {
            attr: Attr::default(),
            caption: weavon_ast::Caption::default(),
            col_specs,
            head: weavon_ast::TableHead {
                attr: Attr::default(),
                rows: head_rows,
            },
            bodies: vec![weavon_ast::TableBody {
                attr: Attr::default(),
                row_head_columns: 0,
                head: Vec::new(),
                body: body_rows,
            }],
            foot: weavon_ast::TableFoot::default(),
        });
        out.push(BodyItem::Table(table, None, Vec::new()));
        Ok(true)
    }

    fn fast_cell_styles_ok(&self, cells: &[FastTableCell], text: FastText<'_>) -> bool {
        let mut last_checked_style: Option<&str> = None;
        let mut checked_empty_style = false;
        for cell in cells {
            let sid = (cell.style_len > 0).then(|| text.slice(cell.style_start, cell.style_len));
            if let Some(s) = sid {
                if last_checked_style == Some(s) {
                    continue;
                }
            } else if checked_empty_style {
                continue;
            }
            let ok = self.styles.with_para_style(sid, |cached| match cached {
                Some((p, names, _)) => {
                    !p.drop_cap
                        && p.num_pr.is_none()
                        && p.indent_left.is_none()
                        && !is_caption_style(names)
                        && !is_source_code_style(names)
                        && !names.is_blockquote()
                        && !names.is_def_term()
                        && !names.is_def_body()
                        && !names.is_heading()
                        && sid
                            .or(p.style_id.as_deref())
                            .is_none_or(|id| self.numbering.by_style_id(id).is_none())
                }
                None => sid.is_none(),
            });
            if !ok {
                return false;
            }
            if let Some(s) = sid {
                last_checked_style = Some(s);
            } else {
                checked_empty_style = true;
            }
        }
        true
    }

    pub(super) fn try_fast_paragraph(
        &mut self,
        view: FastParaView<'_>,
        doc_rels: &parts::RelsIndex,
        out: &mut Vec<BodyItem>,
        direct: Option<(&mut Vec<Block>, &mut ListCounters)>,
    ) -> Result<bool> {
        self.context.check_deadline()?;
        if self.context.limits.max_nesting_depth < 1
            || self.loose_comments.as_ref().is_some_and(|l| !l.is_empty())
            || !self.moved_mark_text.is_empty()
        {
            return Ok(false);
        }
        let fp = view.para;
        let style_id = (fp.style_len > 0).then(|| view.text.slice(fp.style_start, fp.style_len));
        let can_direct = direct.is_some()
            && self.shadow.is_none()
            && !self.has_mergeable_para
            && !self.has_bibl
            && !self.keep_styles()
            && !fp.has_num_pr
            && self.loose_comments.as_ref().is_none_or(Vec::is_empty);
        let Some((is_code_para, route)) = self.fast_para_route(style_id, can_direct) else {
            return Ok(false);
        };

        let snapshot = self.fast_snapshot();
        let mut deferred_heading_bms: Vec<&str> = Vec::new();
        let defer_heading_bm =
            matches!(route, ParaRoute::DirectHeader(..)) && !self.context.compat_mode().is_native();
        let Some((mut inlines, has_non_ws)) = self.fast_para_inlines(
            view,
            doc_rels,
            is_code_para,
            defer_heading_bm,
            &mut deferred_heading_bms,
        )?
        else {
            self.restore_fast_snapshot(snapshot);
            if let Some(loose) = self.loose_comments.as_mut() {
                loose.clear();
            }
            return Ok(false);
        };

        let (mut props, style_names) = match (route, has_non_ws, direct) {
            (ParaRoute::DirectHeader(level, custom_class), true, Some((blocks, list_counters))) => {
                if !out.is_empty() {
                    self.build_blocks_into(out, true, true, None, list_counters, blocks)?;
                }
                self.has_headings = true;
                if !self.keep_heading_edges() {
                    trim_para_edges_in_place(&mut inlines);
                }
                let block_idx = blocks.len();
                for name in deferred_heading_bms {
                    self.heading_bookmarks.push((block_idx, text_from(name)));
                }
                blocks.push(Block::header(
                    level,
                    Attr::new("", custom_class.into_iter().collect(), Vec::new()),
                    inlines,
                ));
                return Ok(true);
            }
            (ParaRoute::DirectPara, true, Some((blocks, list_counters))) => {
                if !out.is_empty() {
                    self.build_blocks_into(out, true, true, None, list_counters, blocks)?;
                }
                trim_para_edges_in_place(&mut inlines);
                blocks.push(Block::Para(inlines));
                return Ok(true);
            }
            (ParaRoute::DirectPara, false, Some(_))
                if inlines.is_empty() && out.is_empty() && self.drops_empty_paragraph() =>
            {
                return Ok(true);
            }
            (ParaRoute::DirectPara | ParaRoute::DirectHeader(..), _, _) => {
                self.styles.resolve_para_by_id(style_id)
            }
            (ParaRoute::Buffered(pair), _, _) => *pair,
        };
        self.set_fast_para_num_pr(view, style_id, &mut props);

        if let Some(loose) = self
            .loose_comments
            .as_mut()
            .filter(|loose| !loose.is_empty())
        {
            inlines.splice(0..0, loose.drain(..));
        }

        out.push(BodyItem::Para(ParsedPara {
            props,
            style_names,
            inlines,
            mark_change: ParaMarkChange::None,
            extra: None,
            has_seq_any: false,
            is_bibl_start: false,
            is_bibl_end: false,
            rule: false,
            only_rule: false,
            needs_normalize: false,
            holds_moved_text: false,
        }));
        Ok(true)
    }

    fn fast_para_route(
        &self,
        style_id: Option<&str>,
        can_direct: bool,
    ) -> Option<(bool, ParaRoute)> {
        self.styles.with_para_style(style_id, |cached| {
            if let Some((p, names, style_left)) = cached {
                if p.drop_cap || is_caption_style(names) {
                    return None;
                }
                let is_code = is_source_code_style(names);
                if can_direct
                    && !is_code
                    && p.num_pr.is_none()
                    && p.indent_left.is_none()
                    && !names.is_blockquote()
                    && !names.is_def_term()
                    && !names.is_def_body()
                    && !names.is_compact()
                    && names.meta_key().is_none()
                    && style_id
                        .or(p.style_id.as_deref())
                        .is_none_or(|sid| self.numbering.by_style_id(sid).is_none())
                {
                    let route = if let Some((level, custom_class)) = heading_info(names) {
                        ParaRoute::DirectHeader(level, custom_class)
                    } else {
                        ParaRoute::DirectPara
                    };
                    Some((false, route))
                } else {
                    let mut props = p.clone();
                    props.has_explicit_style = style_id.is_some();
                    props.style_indent_left = style_left;
                    Some((
                        is_code,
                        ParaRoute::Buffered(Box::new((props, names.clone()))),
                    ))
                }
            } else if style_id.is_none() {
                let route = if can_direct {
                    ParaRoute::DirectPara
                } else {
                    ParaRoute::Buffered(Box::new((ParaProps::default(), StyleNames::new())))
                };
                Some((false, route))
            } else {
                let sid = style_id.unwrap_or_default();
                let names = StyleNames::from_vec(vec![text_from(sid)]);
                if is_caption_style(&names) {
                    return None;
                }
                let is_code = is_source_code_style(&names);
                let props = ParaProps {
                    has_explicit_style: true,
                    ..ParaProps::default()
                };
                Some((is_code, ParaRoute::Buffered(Box::new((props, names)))))
            }
        })
    }

    fn fast_para_inlines<'s>(
        &mut self,
        view: FastParaView<'s>,
        doc_rels: &parts::RelsIndex,
        is_code_para: bool,
        defer_heading_bookmarks: bool,
        deferred_heading_bms: &mut Vec<&'s str>,
    ) -> Result<Option<(Vec<Inline>, bool)>> {
        if is_code_para {
            let Some(code) = fast_code_text(view.runs, view.text) else {
                return Ok(None);
            };
            return Ok(Some(if code.is_empty() {
                (Vec::new(), false)
            } else {
                (vec![Inline::Str(code)], true)
            }));
        }
        let mode = FastRunMode {
            keep_styles: self.keep_styles(),
            allow_notes_and_bookmarks: true,
            defer_heading_bookmarks,
        };
        let Some((rendered, has_non_ws)) =
            self.render_fast_runs(view.runs, view.text, doc_rels, mode, deferred_heading_bms)?
        else {
            return Ok(None);
        };
        if self.loose_comments.as_ref().is_some_and(|l| !l.is_empty()) {
            // A note expanded inside this paragraph left pending loose comments;
            // fall back to the general path so attachment matches exact scope.
            return Ok(None);
        }
        if !deferred_heading_bms.is_empty() && !has_non_ws {
            // Empty heading with bookmark: bail to general path so bookmark semantics match.
            return Ok(None);
        }
        Ok(Some((rendered, has_non_ws)))
    }

    fn set_fast_para_num_pr(
        &self,
        view: FastParaView<'_>,
        style_id: Option<&str>,
        props: &mut ParaProps,
    ) {
        let fp = view.para;
        if fp.has_num_pr {
            props.num_pr = Some(crate::styles::NumPr {
                num_id: text_from(view.text.slice(fp.num_id_start, fp.num_id_len)),
                ilvl: fp.ilvl,
            });
        } else if props.num_pr.is_none()
            && let Some(sid) = style_id.or(props.style_id.as_deref())
            && let Some((nid, ilvl)) = self.numbering.by_style_id(sid)
        {
            props.num_pr = Some(crate::styles::NumPr {
                num_id: text_from(nid),
                ilvl,
            });
        }
    }
}

enum ParaRoute {
    DirectPara,
    DirectHeader(i64, Option<Text>),
    Buffered(Box<(ParaProps, StyleNames)>),
}

#[derive(Clone, Copy)]
struct FastRunMode {
    keep_styles: bool,
    allow_notes_and_bookmarks: bool,
    defer_heading_bookmarks: bool,
}

impl FastRunMode {
    const CELL: Self = Self {
        keep_styles: false,
        allow_notes_and_bookmarks: false,
        defer_heading_bookmarks: false,
    };
}

#[derive(Clone, Copy)]
struct FastSnapshot {
    anchor_count: usize,
    has_anchors: bool,
    has_hash_links: bool,
    has_notes: bool,
    has_comments: bool,
    expanded_nodes_used: usize,
    expanded_text_bytes_used: u64,
}

fn fast_table_header_count(
    rows: &[FastTableRow],
    num_cols: usize,
    look_first_row: bool,
) -> Option<usize> {
    let mut header_count = 0usize;
    let mut saw_body_row = false;
    for row in rows {
        if (row.cell_end - row.cell_start) as usize != num_cols {
            return None;
        }
        if row.is_header {
            if saw_body_row {
                return None;
            }
            header_count += 1;
        } else {
            saw_body_row = true;
        }
    }
    if header_count == 0 && look_first_row {
        header_count = 1;
    }
    Some(header_count)
}

fn fast_col_specs(
    grid_widths: &[f64],
    body_cells: Option<&[FastTableCell]>,
    num_cols: usize,
    page_width: f64,
) -> Vec<weavon_ast::ColSpec> {
    let align_of = |c_idx: usize| {
        body_cells.map_or(weavon_ast::Alignment::AlignDefault, |bc| bc.at(c_idx).align)
    };
    if grid_widths.is_empty() {
        return (0..num_cols)
            .map(|c_idx| weavon_ast::ColSpec {
                align: align_of(c_idx),
                width: weavon_ast::ColWidth::ColWidthDefault,
            })
            .collect();
    }
    let columns = grid_widths.len();
    let base = (page_width - 10.0 * ((columns.saturating_sub(1)) as f64)).max(1.0);
    let total: f64 = grid_widths.iter().map(|&w| w / base).sum();
    grid_widths
        .iter()
        .take(num_cols)
        .enumerate()
        .map(|(c_idx, &w)| {
            let mut f = w / base;
            if total > 1.0 {
                f /= total;
            }
            let width = if f == 0.0 {
                weavon_ast::ColWidth::ColWidthDefault
            } else {
                weavon_ast::ColWidth::ColWidth(f)
            };
            weavon_ast::ColSpec {
                align: align_of(c_idx),
                width,
            }
        })
        .collect()
}

fn fast_code_text(runs: &[FastRun], text: FastText<'_>) -> Option<Text> {
    let mut code = Text::with_capacity(runs.len().saturating_mul(16));
    for &run in runs {
        match run {
            FastRun::Space => code.push(' '),
            FastRun::LineBreak => code.push('\n'),
            FastRun::Bookmark { .. } => {}
            FastRun::Hyperlink(_)
            | FastRun::FootnoteRef { .. }
            | FastRun::EndnoteRef { .. }
            | FastRun::OMath { .. } => return None,
            FastRun::Text {
                text_start,
                text_len_and_flags,
                ..
            }
            | FastRun::Styled {
                text_start,
                text_len_and_flags,
                ..
            } => {
                let (run_text, is_ascii) = text.text(text_start, text_len_and_flags);
                if !is_ascii && has_pua_char(run_text) {
                    return None;
                }
                code.push_str(run_text);
            }
        }
    }
    Some(code)
}
