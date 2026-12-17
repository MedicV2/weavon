use super::plan::{GUTTER, UnitKind};
use super::*;

impl<'d> Layout<'d, '_> {
    /// Draws the note area of each page from the top of its reservation
    /// down to the bottom margin.
    pub(super) fn paint_notes(&mut self) -> Result<()> {
        if self.foot.pages.iter().all(|notes| notes.parts.is_empty()) {
            return Ok(());
        }
        let resume = self.flow_pos();
        let scope = self.enter_note();
        let result = self.paint_pages();
        self.leave_note(scope);
        self.switch_pos(resume);
        result
    }

    fn paint_pages(&mut self) -> Result<()> {
        let m = self.note_metrics();
        for page in 0..self.foot.pages.len() {
            let mut parts = match self.foot.pages.get_mut(page) {
                Some(notes) if !notes.parts.is_empty() => std::mem::take(&mut notes.parts),
                _ => continue,
            };
            parts.sort_cold_by_key(|part| part.note);
            let current = self.page;
            if let Some(buf) = self.pages.get_mut(current) {
                self.tags.set_offset(&mut buf.fg, 0.0);
            }
            self.switch_page(page);
            self.col = 0;
            self.col_dx = 0.0;
            let geom = self.page_geom(page);
            let x = geom.left;
            let full = (geom.width - geom.left - geom.right).max(1.0);
            self.x_ref_left = x;
            self.w_ref = full;
            let top = geom.bottom + self.foot.reserved(page);
            line_to(
                self.fg(Mark::Artifact),
                RULE,
                0.6,
                x,
                top - m.separator * 0.4,
                x + full * 0.3,
            );
            let mut y = top - m.separator;
            for (index, part) in parts.iter().enumerate() {
                if index > 0 {
                    y -= m.gap;
                }
                y = self.paint_part(part, x, y)?;
            }
            self.check_size()?;
        }
        Ok(())
    }

    /// Draws the units of one part with their top at `y` and returns the
    /// position under them.
    fn paint_part(&mut self, part: &Part, x: f64, mut y: f64) -> Result<f64> {
        let Some(elem) = self.foot.elems.get(part.note).copied().flatten() else {
            return Ok(y);
        };
        let Some(mut plan) = self.foot.plans.get_mut(part.note).and_then(Option::take) else {
            return Ok(y);
        };
        let m = self.note_metrics();
        let (body_x, label_right) = if plan.stacked {
            (x, x)
        } else {
            (x + GUTTER, x + GUTTER - 6.0)
        };
        self.tags.push(elem);
        if part.units.start == 0 {
            if self.note_anchors.len() <= part.note {
                self.note_anchors.resize(part.note + 1, None);
            }
            if let Some(slot) = self.note_anchors.get_mut(part.note) {
                *slot = Some((self.page, x, y));
            }
            let style = self.style(m.size);
            let pos = if plan.stacked {
                MarkerPos::LeftAligned {
                    x,
                    max_w: plan.width,
                }
            } else {
                MarkerPos::RightAligned {
                    right: label_right,
                    min_x: x,
                }
            };
            self.marker = Some(Marker {
                kind: MarkerKind::Text(cat_u("", (part.note + 1) as u64, ".")),
                style: self.ts.intern(&style)?,
                pos,
                elem: self.tags.create("Lbl", elem),
                dir: self.s.dir.unwrap_or(Direction::Ltr),
            });
        }
        let result = self.paint_units(&mut plan, part, elem, body_x, &mut y);
        self.marker = None;
        self.tags.end();
        if let Some(slot) = self.foot.plans.get_mut(part.note) {
            *slot = Some(plan);
        }
        result.map(|()| y)
    }

    fn paint_units(
        &mut self,
        plan: &mut NotePlan<'d>,
        part: &Part,
        elem: usize,
        x: f64,
        y: &mut f64,
    ) -> Result<()> {
        let m = self.note_metrics();
        let align = self.s.text_align;
        for unit in plan.units.get(part.units.clone()).unwrap_or(&[]) {
            *y -= unit.gap;
            match &unit.kind {
                UnitKind::Label => {
                    self.draw_marked_line(&Line::default(), x, plan.width, *y, m.lh, m.size, align);
                }
                UnitKind::Line { line, para, above } => {
                    let para_elem = match plan.paras.get(*para).copied().flatten() {
                        Some(para_elem) => para_elem,
                        None => {
                            let para_elem = self.tags.create("P", elem);
                            if let Some(slot) = plan.paras.get_mut(*para) {
                                *slot = Some(para_elem);
                            }
                            para_elem
                        }
                    };
                    self.tags.push(para_elem);
                    self.draw_marked_line(line, x, plan.width, *y - above, m.lh, m.size, align);
                    self.tags.end();
                }
                UnitKind::Block(block) => {
                    self.y = *y;
                    self.page_top = self.top();
                    self.pending_gap = 0.0;
                    self.block(block, x, plan.width, 1)?;
                }
            }
            *y -= unit.height;
        }
        Ok(())
    }
}
