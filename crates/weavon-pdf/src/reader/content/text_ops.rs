use super::*;
use weavon_ast::slicing::EditExt as _;

impl Interpreter<'_, '_> {
    pub(super) fn font(&mut self, resources: &Dict, name: &str) -> Result<Rc<Font>> {
        let fonts = self.document.lookup_dict(resources, "Font")?;
        let Some(entry) = fonts.get(name) else {
            return Ok(Rc::new(Font::fallback()));
        };
        let id = entry.ref_id();
        if let Some(id) = id
            && let Ok(i) = self.cache.fonts.binary_search_by_key(&id, |&(k, _)| k)
        {
            return Ok(Rc::clone(&self.cache.fonts[i].1));
        }
        let font = match self.document.resolve(entry)?.as_dict() {
            Some(dict) => Rc::new(Font::load(self.document, dict)?),
            None => Rc::new(Font::fallback()),
        };
        if let Some(id) = id
            && let Err(i) = self.cache.fonts.binary_search_by_key(&id, |&(k, _)| k)
        {
            self.cache.fonts.insert_at(i, (id, Rc::clone(&font)));
        }
        Ok(font)
    }

    pub(super) fn move_line(&mut self, tx: f64, ty: f64) {
        self.line_matrix = multiply(&[1.0, 0.0, 0.0, 1.0, tx, ty], &self.line_matrix);
        self.text_matrix = self.line_matrix;
    }

    pub(super) fn next_line(&mut self) {
        self.move_line(0.0, -self.state.leading);
    }

    pub(super) fn advance(&mut self, (tx, ty): (f64, f64)) {
        let matrix = &mut self.text_matrix;
        matrix[4] += tx * matrix[0] + ty * matrix[2];
        matrix[5] += tx * matrix[1] + ty * matrix[3];
    }

    /// Returns the current baseline point in page space.
    pub(super) fn point(&self) -> (f64, f64) {
        let full = multiply(&self.text_matrix, &self.state.ctm);
        let rise = self.state.rise;
        (full[2] * rise + full[4], full[3] * rise + full[5])
    }

    /// Shows a string. The text grows only to the text budget that is
    /// left, so a long CMap destination that repeats in one string cannot
    /// build a large string before the budget check.
    pub(super) fn show(&mut self, bytes: &[u8]) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        // One byte stays for the run itself, as in `push_run`.
        let left = self
            .budget
            .text_left(self.document.source_bytes())
            .saturating_sub(1);
        let font = match &self.state.font {
            Some(font) => Rc::clone(font),
            None => Rc::new(Font::fallback()),
        };
        let full = multiply(&self.text_matrix, &self.state.ctm);
        let font_size = (self.state.font_size * full[2].hypot(full[3])).abs();
        let (x, y) = self.point();
        let mut text = String::new();
        let size = self.state.font_size;
        let (char_spacing, word_spacing, scale) = (
            self.state.char_spacing,
            self.state.word_spacing,
            self.state.horizontal_scale,
        );
        let mut pen = (0.0, 0.0);
        let mut full_budget = false;
        let mut full_page = false;
        let recorder = self.recorder();
        let mut shown = recorder.and_then(|recorder| (recorder.start_glyphs)(self, &font));
        let geometry = &mut self.geometry;
        let steps = &mut self.steps;
        let document = &*self.document;
        let mut stop = Ok(());
        font.glyphs(bytes, |glyph| {
            stop = take_step(steps, document);
            if stop.is_err() {
                return false;
            }
            let from = text.len();
            for c in glyph.text.chars().filter(|c| !c.is_control() || *c == '\t') {
                if text.len() + c.len_utf8() > left {
                    full_budget = true;
                    return false;
                }
                text.push(c);
            }
            let spacing = char_spacing + if glyph.is_space { word_spacing } else { 0.0 };
            // Horizontal text moves by tx and vertical text by ty
            // (ISO 32000-1, 9.4.4).
            let (horizontal_origin, step) = match glyph.vertical {
                None => (pen, ((glyph.width * size + spacing) * scale, 0.0)),
                Some(vertical) => {
                    let (vx, vy) = vertical.origin;
                    let origin = (pen.0 - vx * size * scale, pen.1 - vy * size);
                    (origin, (0.0, vertical.advance * size + spacing))
                }
            };
            if let (Some(shown), Some(geometry)) = (&mut shown, geometry.as_mut()) {
                let place = Place {
                    pen,
                    horizontal_origin,
                    width: glyph.width * size * scale,
                    step,
                };
                let glyph_id = font.glyph_id(glyph.code);
                let push = geometry.recorder.push_glyph;
                if !push(shown, geometry, glyph_id, from..text.len(), place) {
                    text.truncate_at(from);
                    full_page = true;
                    return false;
                }
            }
            pen = (pen.0 + step.0, pen.1 + step.1);
            true
        });
        stop?;
        self.advance(pen);
        let (end_x, _) = self.point();
        if full_budget {
            // The text budget is for the whole document.
            self.budget.exhausted = true;
            self.stop();
        }
        if full_page {
            self.stop();
        }
        let from_actual_text = if let Some(actual) = self.take_active_actual_text() {
            text.clear();
            if let Some(replacement) = actual {
                for c in replacement
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\t')
                {
                    if text.len() + c.len_utf8() > left {
                        self.budget.exhausted = true;
                        self.stop();
                        break;
                    }
                    text.push(c);
                }
            }
            true
        } else {
            false
        };
        if let Some(recorder) = recorder {
            (recorder.record_text)(self, &font, &text, shown, from_actual_text);
        }
        if text.is_empty() {
            return Ok(());
        }
        let run = TextRun {
            text,
            x: x.min(end_x),
            y,
            end_x: x.max(end_x),
            font_size,
            bold: font.bold,
            italic: font.italic,
            monospace: font.monospace,
            mcid: self.mcid(),
            is_artifact: self.is_artifact(),
            rtl_ordered: false,
        };
        self.push_run(run, from_actual_text);
        Ok(())
    }

    /// Adds a run. A run that continues the last run on the same line,
    /// with the same style and marks, joins it. A small gap becomes a
    /// space, so the number of runs stays small. The text and each new run
    /// take from the budget of the document.
    pub(super) fn push_run(&mut self, run: TextRun, from_actual_text: bool) {
        let source = self.document.source_bytes();
        if !self.budget.take_text(run.text.len() + 1, source) {
            self.stop();
            return;
        }
        if let Some(last) = self.out.runs.last_mut() {
            let size = last.font_size.max(run.font_size).max(0.1);
            let gap = run.x - last.end_x;
            let last_has_rtl = last.text.chars().any(is_strong_rtl);
            let run_has_rtl = run.text.chars().any(is_strong_rtl);
            let last_has_ltr = last.text.chars().any(is_strong_ltr);
            let run_has_ltr = run.text.chars().any(is_strong_ltr);
            let split_trailing_digit = last_has_ltr
                && last.text.ends_with(char::is_whitespace)
                && !run_has_ltr
                && !run_has_rtl
                && !run.text.ends_with(char::is_whitespace)
                && run.text.chars().any(is_digit_char);
            if last.mcid == run.mcid
                && last.is_artifact == run.is_artifact
                && last_has_rtl == run_has_rtl
                && !split_trailing_digit
                && (last.bold, last.italic, last.monospace) == (run.bold, run.italic, run.monospace)
                && (last.font_size - run.font_size).abs() < 0.05 * size
                && (last.y - run.y).abs() < 0.05 * size
                && gap > -0.1 * size
                && gap < 0.9 * size
            {
                if gap > 0.18 * size
                    && !last.text.ends_with(char::is_whitespace)
                    && !run.text.starts_with(char::is_whitespace)
                {
                    last.text.push(' ');
                }
                let start = last.text.len();
                last.text.push_str(&run.text);
                let end = last.text.len();
                if from_actual_text && let Some(ranges) = self.run_actual_ranges.last_mut() {
                    ranges.push(start..end);
                }
                last.end_x = run.end_x;
                return;
            }
        }
        if !self.budget.take_run() {
            self.stop();
            return;
        }
        let mut actual_ranges = Vec::new();
        if from_actual_text {
            actual_ranges.push(0..run.text.len());
        }
        self.out.runs.push(run);
        self.run_actual_ranges.push(actual_ranges);
    }
}
