use super::*;
use weavon_ast::slicing::EditExt as _;

pub(super) fn callout_colors(kind: &CalloutKind) -> (Rgb, Rgb) {
    const BLUE: (Rgb, Rgb) = ([0.16, 0.45, 0.85], [0.93, 0.96, 1.0]);
    const GREEN: (Rgb, Rgb) = ([0.15, 0.58, 0.33], [0.93, 0.98, 0.94]);
    const AMBER: (Rgb, Rgb) = ([0.86, 0.58, 0.08], [1.0, 0.97, 0.9]);
    const RED: (Rgb, Rgb) = ([0.8, 0.2, 0.2], [1.0, 0.94, 0.94]);
    const PURPLE: (Rgb, Rgb) = ([0.5, 0.3, 0.8], [0.96, 0.94, 1.0]);
    const GRAY: (Rgb, Rgb) = ([0.5, 0.53, 0.58], [0.96, 0.96, 0.97]);
    match kind {
        CalloutKind::Note | CalloutKind::Info | CalloutKind::Todo | CalloutKind::Custom(_) => BLUE,
        CalloutKind::Tip | CalloutKind::Success => GREEN,
        CalloutKind::Warning | CalloutKind::Question => AMBER,
        CalloutKind::Danger | CalloutKind::Caution | CalloutKind::Failure | CalloutKind::Bug => RED,
        CalloutKind::Abstract | CalloutKind::Example | CalloutKind::Important => PURPLE,
        CalloutKind::Quote => GRAY,
    }
}

/// Returns `true` when `block` is a `Div` with the `column` class.
pub(super) fn is_column_div(block: &Block) -> bool {
    matches!(block, Block::Div(b) if b.0.classes.iter().any(|class| class == "column"))
}

pub(super) fn parse_non_negative_points(value: &str) -> Option<f64> {
    parse_points(value).filter(|pts| pts.is_finite() && *pts >= 0.0)
}

/// Resolves box, flexbox, pagination, and text styling for a `Div` by
/// starting from a stylesheet [`BoxRule`] and overlaying direct attributes
/// and inline `style="..."` declarations.
pub(super) fn div_style_with_base(mut rule: BoxRule, attr: &Attr, body_size: f64) -> DivStyle {
    let mut decls: Vec<(String, String)> = Vec::new();
    for (key, value) in &attr.attributes {
        let lower = key.to_ascii_lowercase();
        weavon_ast::match_name! { lower.as_str(),
            "style" => decls.extend(css::declarations(value)),
            "dir" => decls.push(("direction".to_owned(), value.to_string())),
            "color" | "background" | "background-color" | "border" | "border-color"
            | "border-width" | "padding" | "border-radius" | "width" | "gap" | "column-gap"
            | "row-gap" => {
                decls.push((lower.into_string(), value.to_string()));
            },
            _ => {}
        }
    }
    if !decls.is_empty() {
        css::parse_box_declarations(&decls, &mut rule);
    }
    DivStyle {
        fill: rule.fill.flatten(),
        border: rule.resolved_border(CODE_BORDER),
        border_radius: rule.border_radius.unwrap_or(0.0).clamp(0.0, 36.0),
        pad_y: rule.pad_y,
        pad_x: rule.pad_x,
        margin_top: rule.margin_top.map(|sz| sz.resolve(body_size)),
        margin_bottom: rule.margin_bottom.map(|sz| sz.resolve(body_size)),
        text: DivTextStyle::of(&rule),
        display: rule.display,
        flex_direction: rule.flex_direction.unwrap_or_default(),
        flex_wrap: rule.flex_wrap.unwrap_or_default(),
        column_gap: rule.column_gap,
        row_gap: rule.row_gap,
        justify_content: rule.justify_content.unwrap_or_default(),
        align_items: rule.align_items.unwrap_or_default(),
        flex_grow: rule.flex_grow.unwrap_or(0.0),
        flex_shrink: rule.flex_shrink.unwrap_or(1.0),
        flex_basis: rule.flex_basis,
        width: rule.width,
        min_width: rule.min_width,
        string_set: rule.string_set,
        direction: rule.direction,
        page: rule.page,
    }
}

impl<'d> Layout<'d, '_> {
    pub(super) fn push_ancestors(&mut self, attr: &Attr) -> (usize, usize) {
        let prev_classes = self.ancestor_classes.len();
        let prev_ids = self.ancestor_ids.len();
        for cls in &attr.classes {
            self.ancestor_classes.push(cls.to_string());
        }
        if !attr.id.is_empty() {
            self.ancestor_ids.push(attr.id.to_string());
        }
        (prev_classes, prev_ids)
    }

    pub(super) fn pop_ancestors(&mut self, prev: (usize, usize)) {
        self.ancestor_classes.truncate(prev.0);
        self.ancestor_ids.truncate(prev.1);
    }

    pub(super) fn resolve_div_style(&self, attr: &Attr) -> DivStyle {
        let base = self
            .s
            .sheet
            .resolve_box("div", attr, &self.ancestor_classes);
        div_style_with_base(base, attr, self.s.font_size)
    }

    /// Applies a CSS `page` property. The name starts a page group at the
    /// current position, which is the page where the box begins.
    ///
    /// The page opened with the rules of the name before it. When the box
    /// starts the page, the flow moves to the top of the named page, so its
    /// size and top margin place the first line.
    pub(super) fn start_page_group(&mut self, page: Option<&Option<String>>) {
        if let Some(Some(name)) = page {
            let at_start = self.frames.is_empty() && self.at_physical_page_top();
            let old_top = self.top();
            self.page_names.start(self.page, name);
            if at_start {
                let dy = self.top() - old_top;
                self.y += dy;
                self.col_top += dy;
                self.page_top += dy;
            }
        }
    }

    pub(super) fn record_string_set(&mut self, name: &str, page: usize, value: &str) {
        let pos = self
            .page_strings
            .binary_search_by(|(k, _)| k.as_str().cmp(name));
        if pos.is_err() && self.page_strings.len() >= MAX_PAGE_STRING_NAMES {
            return;
        }
        let mut clean = String::new();
        for word in value.split_whitespace() {
            if !clean.is_empty() {
                push_bounded(&mut clean, " ", MAX_GENERATED_TEXT_BYTES);
            }
            push_bounded(&mut clean, word, MAX_GENERATED_TEXT_BYTES);
            if clean.len() >= MAX_GENERATED_TEXT_BYTES {
                break;
            }
        }
        match pos {
            Ok(i) => self.page_strings[i].1.push((page, clean)),
            Err(i) => self
                .page_strings
                .insert_at(i, (name.to_owned(), vec![(page, clean)])),
        }
    }

    pub(super) fn resolve_string(
        &self,
        name: &str,
        policy: StringPolicy,
        page_index: usize,
    ) -> String {
        let Ok(i) = self
            .page_strings
            .binary_search_by(|(k, _)| k.as_str().cmp(name))
        else {
            return String::new();
        };
        let entries = &self.page_strings[i].1;
        match policy {
            StringPolicy::First => {
                if let Some((_, text)) = entries.iter().find(|(p, _)| *p == page_index) {
                    return text.clone();
                }
                entries
                    .iter()
                    .rev()
                    .find(|(p, _)| *p < page_index)
                    .map(|(_, text)| text.clone())
                    .unwrap_or_default()
            }
            StringPolicy::Last => entries
                .iter()
                .rev()
                .find(|(p, _)| *p <= page_index)
                .map(|(_, text)| text.clone())
                .unwrap_or_default(),
            StringPolicy::Start => entries
                .iter()
                .rev()
                .find(|(p, _)| *p < page_index)
                .or_else(|| entries.iter().find(|(p, _)| *p == page_index))
                .map(|(_, text)| text.clone())
                .unwrap_or_default(),
        }
    }

    pub(super) fn block_breaks(
        &self,
        block: &Block,
    ) -> (Option<BreakBefore>, Option<BreakInside>, Option<BreakAfter>) {
        let (before, inside, after) = self.css_block_breaks(block);
        let source = &self.s.source;
        let before = before.or(source.break_before(block).then_some(BreakBefore::Page));
        let Some(format) = source.block(block) else {
            return (before, inside, after);
        };
        let page_after = format.break_after.then_some(BreakAfter::Page);
        let keep_next = format.keep_next.then_some(BreakAfter::Avoid);
        let keep_lines = format.keep_lines.then_some(BreakInside::Avoid);
        (
            before,
            inside.or(keep_lines),
            after.or(page_after).or(keep_next),
        )
    }

    fn css_block_breaks(
        &self,
        block: &Block,
    ) -> (Option<BreakBefore>, Option<BreakInside>, Option<BreakAfter>) {
        let empty = Attr::default();
        let (tag, attr) = match block {
            Block::Div(b) => ("div", &b.0),
            Block::Figure(b) => ("figure", &b.0),
            Block::Table(table) => ("table", &table.attr),
            Block::CodeBlock(b) => ("pre", &b.0),
            Block::Header(b) => {
                let (level, attr, _) = &**b;
                let idx = usize::try_from((*level).clamp(1, 6)).unwrap_or(1) - 1;
                let h = &self.s.headings[idx];
                const HTAGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];
                let rule = self.resolve_element_box_rule(HTAGS[idx], attr);
                return (
                    rule.break_before.or(h.break_before),
                    rule.break_inside,
                    rule.break_after.or(h.break_after),
                );
            }
            Block::BlockQuote(_) => ("blockquote", &empty),
            Block::BulletList(_) => ("ul", &empty),
            Block::OrderedList(_) => ("ol", &empty),
            Block::Para(_) | Block::Plain(_) => {
                return (
                    self.s.sheet.para.break_before,
                    self.s.sheet.para.break_inside,
                    self.s.sheet.para.break_after,
                );
            }
            _ => return (None, None, None),
        };
        let rule = self.resolve_element_box_rule(tag, attr);
        (rule.break_before, rule.break_inside, rule.break_after)
    }

    pub(super) fn resolve_element_box_rule(&self, tag: &str, attr: &Attr) -> BoxRule {
        let mut rule = self.s.sheet.resolve_box(tag, attr, &self.ancestor_classes);
        for (key, value) in &attr.attributes {
            if key.eq_ignore_ascii_case("style") {
                let decls = css::declarations(value);
                css::parse_box_declarations(&decls, &mut rule);
            }
        }
        rule
    }

    pub(super) fn apply_break_before(&mut self, br: Option<BreakBefore>) -> Result<()> {
        match br {
            Some(BreakBefore::Page) => {
                if !self.at_physical_page_top() {
                    self.new_physical_page()?;
                    self.pending_gap = 0.0;
                }
            }
            Some(BreakBefore::Left) => {
                // Target an even 1-based physical page (`page_index % 2 == 1`).
                if !self.at_physical_page_top() || self.page_index().is_multiple_of(2) {
                    self.new_physical_page()?;
                    self.pending_gap = 0.0;
                }
                if self.page_index().is_multiple_of(2) {
                    self.new_physical_page()?;
                    self.pending_gap = 0.0;
                }
            }
            Some(BreakBefore::Right) => {
                // Target an odd 1-based physical page (`page_index % 2 == 0`).
                if !self.at_physical_page_top() || !self.page_index().is_multiple_of(2) {
                    self.new_physical_page()?;
                    self.pending_gap = 0.0;
                }
                if !self.page_index().is_multiple_of(2) {
                    self.new_physical_page()?;
                    self.pending_gap = 0.0;
                }
            }
            Some(BreakBefore::Auto) | None => {}
        }
        Ok(())
    }

    fn fresh_room(&self) -> f64 {
        let next_g = self.page_geom(self.page + 1);
        (next_g.height - next_g.top - next_g.bottom - 2.0 * self.reserved_bottom_pad()).max(1.0)
    }

    pub(super) fn kept_height(
        &mut self,
        blocks: &'d [Block],
        idx: usize,
        w: f64,
        depth: usize,
    ) -> Result<f64> {
        let source = &self.s.source;
        let keeps = |block| source.block(block).filter(|f| f.keep_next).copied();
        let room = self.fresh_room();
        let (mut height, mut at) = (0.0, idx);
        while let Some(next) = blocks.get(at + 1) {
            let format = blocks.get(at).and_then(keeps);
            let gap = format.map_or(0.0, |f| f.after);
            let chained = format.is_some() && keeps(next).is_some() && at + 2 < blocks.len();
            if !chained || height > room {
                let (first, _) = self.block_initial_fit_height(next, w, 0.0, depth)?;
                return Ok(height + gap + first);
            }
            height += gap + self.measure_block_height(next, w, depth)?;
            at += 1;
        }
        Ok(height)
    }

    /// Moves to a fresh page when `full_height` does not fit in the remaining
    /// space on the current page AND DOES fit on a fresh page. Blocks taller
    /// than a full page render normally without causing infinite page breaks.
    pub(super) fn ensure_keep_together(&mut self, full_height: f64) -> Result<()> {
        self.flush_gap();
        if self.at_top() || full_height <= 0.0 {
            return Ok(());
        }
        let avail = self.y - self.content_bottom();
        if full_height <= avail + 0.01 {
            return Ok(());
        }
        if full_height <= self.fresh_room() + 0.01 {
            self.new_page()?;
            self.pending_gap = 0.0;
        }
        Ok(())
    }

    pub(super) fn div(
        &mut self,
        attr: &Attr,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        let style = self.resolve_div_style(attr);
        if style.display == Some(Display::None) {
            return Ok(());
        }
        let pushed_dir = style.direction;
        if let Some(d) = pushed_dir {
            self.dir_stack.push(d);
        }
        self.start_page_group(style.page.as_ref());
        let res = if let Some(callout) = Callout::from_block(&Block::div(attr.clone(), Vec::new()))
        {
            let prev = self.push_ancestors(attr);
            let res = self.callout(&callout, children, x, w, depth);
            self.pop_ancestors(prev);
            res
        } else if attr.classes.iter().any(|class| class == "columns") {
            let prev = self.push_ancestors(attr);
            let res = self.columns_div(attr, children, x, w, depth);
            self.pop_ancestors(prev);
            res
        } else if style.display == Some(Display::Flex) {
            let prev = self.push_ancestors(attr);
            let res = self.flex_div(attr, &style, children, x, w, depth);
            self.pop_ancestors(prev);
            res
        } else {
            let prev = self.push_ancestors(attr);
            let res = self.styled_div_with(attr, &style, children, x, w, depth, false);
            self.pop_ancestors(prev);
            res.map(|_| ())
        };
        if pushed_dir.is_some() {
            self.dir_stack.pop();
        }
        res
    }

    pub(super) fn styled_div(
        &mut self,
        attr: &Attr,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        let style = self.resolve_div_style(attr);
        let pushed_dir = style.direction;
        if let Some(d) = pushed_dir {
            self.dir_stack.push(d);
        }
        self.start_page_group(style.page.as_ref());
        let prev = self.push_ancestors(attr);
        let res = self.styled_div_with(attr, &style, children, x, w, depth, false);
        self.pop_ancestors(prev);
        if pushed_dir.is_some() {
            self.dir_stack.pop();
        }
        res.map(|_| ())
    }

    pub(super) fn push_div_mods(
        &mut self,
        attr: &Attr,
        style: &DivStyle,
        track_changes: bool,
    ) -> usize {
        let mut pushed = 0usize;
        if track_changes {
            if attr.classes.iter().any(|c| c == INSERTION_CLASS) {
                self.mods.push(Mod::Inserted);
                pushed += 1;
            } else if attr.classes.iter().any(|c| c == DELETION_CLASS) {
                self.mods.push(Mod::Deleted);
                pushed += 1;
            }
        }
        if style.text.has_any() {
            self.mods.push(Mod::Style(style.text.clone()));
            pushed += 1;
        }
        pushed
    }

    pub(super) fn open_div_box(
        &mut self,
        attr: &Attr,
        style: &DivStyle,
        x: f64,
        w: f64,
        min_height_override: Option<f64>,
        pushed: usize,
    ) -> Result<(f64, f64, bool)> {
        let (cx, cw, framed) = if style.has_box() {
            let (pad_y, pad_x) = style.resolved_padding();
            let hpad = pad_x.min((w - MIN_COLUMN_WIDTH.min(w * 0.5)).max(0.0) / 2.0);
            let min_height = min_height_override.unwrap_or_else(|| 2.0 * pad_y + self.body_lh());
            if let Err(err) = self.begin_frame(
                FrameKind::Box {
                    fill: style.fill,
                    border: style.border,
                    pad_y,
                    radius: style.border_radius,
                },
                x,
                w,
                min_height,
            ) {
                self.mods.truncate(self.mods.len().saturating_sub(pushed));
                return Err(err);
            }
            (x + hpad, (w - 2.0 * hpad).max(1.0), true)
        } else {
            (x, w, false)
        };
        let anchor_y = if framed {
            self.frames.last().map_or(self.y, |frame| frame.top)
        } else {
            self.y
        };
        let sx = self.shift_x(x);
        self.anchor_at(&attr.id, sx, anchor_y);
        Ok((cx, cw, framed))
    }

    pub(super) fn detach_outer_frames(&mut self) -> (FlowPos, Vec<Frame>, usize, f64) {
        let start_pos = self.flow_pos();
        let outer_frames = std::mem::take(&mut self.frames);
        let prev_frame_z = self.frame_z;
        let prev_outer_pad = self.outer_frame_pad;
        let detached_pad: f64 = outer_frames.iter().map(|f| f.kind.padding()).sum();
        self.frame_z += outer_frames.len();
        self.outer_frame_pad = prev_outer_pad + detached_pad;
        (start_pos, outer_frames, prev_frame_z, prev_outer_pad)
    }

    pub(super) fn restore_outer_frames(
        &mut self,
        outer_frames: Vec<Frame>,
        prev_frame_z: usize,
        prev_outer_pad: f64,
        start_pos: FlowPos,
        furthest: FlowPos,
    ) {
        self.frame_z = prev_frame_z;
        self.outer_frame_pad = prev_outer_pad;
        let restored =
            self.draw_outer_frames_across(outer_frames, prev_outer_pad, start_pos, furthest);
        self.switch_pos(furthest);
        self.frames = restored;
    }

    /// Renders a styled div, optionally returning its outer box `Frame`
    /// undrawn (when `defer_box_frame` is true and the div stayed on its
    /// starting page/column) so a stretched flex row can equalize heights.
    #[expect(
        clippy::too_many_arguments,
        reason = "styled div needs style, geometry, depth and optional deferred frame flag"
    )]
    pub(super) fn styled_div_with(
        &mut self,
        attr: &Attr,
        style: &DivStyle,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
        defer_box_frame: bool,
    ) -> Result<Option<Frame>> {
        if let Some(mt) = style.margin_top {
            self.gap(mt);
        }
        self.flush_gap();
        let pushed = self.push_div_mods(attr, style, true);
        let start_page = self.page;
        let start_col = self.col;
        let (cx, cw, framed) = self.open_div_box(attr, style, x, w, None, pushed)?;
        if let Some(name) = &style.string_set {
            let text = stringify_blocks(children);
            self.record_string_set(name, self.page_index(), &text);
        }
        let result = self.blocks(children, cx, cw, depth + 1);
        let mut deferred = None;
        if framed {
            self.pending_gap = 0.0;
            if let Some(frame) = self.frames.pop() {
                self.y -= frame.kind.padding();
                if defer_box_frame && self.page == start_page && self.col == start_col {
                    deferred = Some(frame);
                } else {
                    self.draw_frame(frame, frame.top, self.y);
                }
            }
            if !defer_box_frame {
                let gap = style.margin_bottom.unwrap_or_else(|| self.para_gap());
                self.gap(gap);
            }
        } else if let Some(mb) = style.margin_bottom {
            self.gap(mb);
        }
        self.mods.truncate(self.mods.len().saturating_sub(pushed));
        result?;
        Ok(deferred)
    }

    pub(super) fn callout(
        &mut self,
        callout: &Callout,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        self.tagged("Div", |layout| {
            layout.callout_body(callout, children, x, w, depth)
        })
    }

    pub(super) fn callout_body(
        &mut self,
        callout: &Callout,
        children: &'d [Block],
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        let (accent, tint) = callout_colors(&callout.kind);
        let size = self.s.font_size;
        let lh = self.body_lh();
        let pad = FrameKind::Callout { accent, fill: tint }.padding();
        self.begin_frame(
            FrameKind::Callout { accent, fill: tint },
            x,
            w,
            2.0 * pad + 2.0 * lh,
        )?;
        let anchor_y = self.frames.last().map_or(self.y, |frame| frame.top);
        let sx = self.shift_x(x);
        self.anchor_at(&callout.id, sx, anchor_y);
        let (cx, cw) = if w - 20.0 >= MIN_WIDTH {
            (x + 12.0, w - 20.0)
        } else {
            (x, w)
        };
        let title = callout
            .title
            .clone()
            .unwrap_or_else(|| text_owned(callout.kind.title()));
        let mut style = self.style(size);
        style.bold = true;
        style.color = accent;
        let mut pieces = Vec::new();
        self.words(&mut pieces, &title, &style)?;
        self.tagged("P", |layout| {
            layout.paragraph(&pieces, cx, cw, size, lh, Align::Left, size * 0.3)
        })?;
        self.blocks(children, cx, cw, depth + 1)?;
        self.end_frame();
        Ok(())
    }
}
