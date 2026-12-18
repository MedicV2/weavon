use super::*;
use weavon_ast::slicing::EditExt as _;

pub(super) fn matrix_of(operands: &[Object]) -> Option<Matrix> {
    if operands.len() < 6 {
        return None;
    }
    let mut matrix = [0.0; 6];
    for (slot, operand) in matrix.iter_mut().zip(&operands[operands.len() - 6..]) {
        *slot = operand.as_f64()?;
    }
    Some(matrix)
}

impl Interpreter<'_, '_> {
    pub(super) fn push_rule(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, horizontal: bool) {
        if self.out.rules.len() >= MAX_PAGE_RULES {
            return;
        }
        if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
            return;
        }
        self.out.rules.push(PageRule {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
            horizontal,
        });
    }

    pub(super) fn push_graphic(&mut self, bbox: [f64; 4], is_image: bool) {
        if self.out.graphics.len() >= MAX_PAGE_GRAPHICS {
            return;
        }
        if !bbox.iter().all(|v| v.is_finite()) {
            return;
        }
        let w = bbox[2] - bbox[0];
        let h = bbox[3] - bbox[1];
        if (is_image && w >= 4.0 && h >= 4.0) || (!is_image && w >= 20.0 && h >= 16.0) {
            self.out.graphics.push(PageGraphic { bbox, is_image });
        }
    }

    pub(super) fn paint_path(&mut self, close: bool, stroke: bool) {
        if let Some(path_bbox) = self.path.bbox {
            self.record_actual_path_bbox(path_bbox);
        }
        if !self.is_artifact() {
            if close
                && let (Some(cur), Some(start)) = (self.path.cur, self.path.start)
                && self.path.segments.len() < MAX_PATH_ITEMS
                && self.path.segments.last().is_none_or(|&(x0, y0, x1, y1)| {
                    !((x0 - start.0).abs() <= 1e-6
                        && (y0 - start.1).abs() <= 1e-6
                        && (x1 - cur.0).abs() <= 1e-6
                        && (y1 - cur.1).abs() <= 1e-6)
                })
            {
                self.path.segments.push((cur.0, cur.1, start.0, start.1));
            }
            let segments = std::mem::take(&mut self.path.segments);
            let rects = std::mem::take(&mut self.path.rects);
            let bbox = self.path.bbox;
            let has_curve = self.path.has_curve;

            const EDGE_EPS: f64 = 1.5;
            let mut had_non_axis_segment = false;
            for &(x0, y0, x1, y1) in &segments {
                let dx = (x1 - x0).abs();
                let dy = (y1 - y0).abs();
                if dx > EDGE_EPS && dy > EDGE_EPS {
                    had_non_axis_segment = true;
                } else if stroke {
                    if dy <= EDGE_EPS && dx >= 10.0 {
                        let ym = (y0 + y1) * 0.5;
                        self.push_rule(x0, ym, x1, ym, true);
                    } else if dx <= EDGE_EPS && dy >= 8.0 {
                        let xm = (x0 + x1) * 0.5;
                        self.push_rule(xm, y0, xm, y1, false);
                    }
                }
            }
            // Filled thin axis-aligned bar drawn with a closed multi-segment polygon
            // (never an open 2-point `m`+`l` segment painted with fill-only `f`/`F`/`f*`).
            if !stroke
                && segments.len() >= 3
                && !had_non_axis_segment
                && !has_curve
                && let Some([x0, y0, x1, y1]) = bbox
            {
                let w = x1 - x0;
                let h = y1 - y0;
                if h <= 4.0 && w >= 10.0 {
                    let ym = (y0 + y1) * 0.5;
                    self.push_rule(x0, ym, x1, ym, true);
                } else if w <= 4.0 && h >= 8.0 {
                    let xm = (x0 + x1) * 0.5;
                    self.push_rule(xm, y0, xm, y1, false);
                }
            }
            let mut emitted_rect_graphic = false;
            for [p0, p1, p2, p3] in rects {
                let edges = [(p0, p1), (p1, p2), (p2, p3), (p3, p0)];
                let x0 = p0.0.min(p1.0).min(p2.0).min(p3.0);
                let y0 = p0.1.min(p1.1).min(p2.1).min(p3.1);
                let x1 = p0.0.max(p1.0).max(p2.0).max(p3.0);
                let y1 = p0.1.max(p1.1).max(p2.1).max(p3.1);
                let w = x1 - x0;
                let h = y1 - y0;
                let all_axis_aligned = edges
                    .iter()
                    .all(|&(a, b)| (b.0 - a.0).abs() <= EDGE_EPS || (b.1 - a.1).abs() <= EDGE_EPS);
                if all_axis_aligned && h <= 4.0 && w >= 10.0 {
                    let ym = (y0 + y1) * 0.5;
                    self.push_rule(x0, ym, x1, ym, true);
                } else if all_axis_aligned && w <= 4.0 && h >= 8.0 {
                    let xm = (x0 + x1) * 0.5;
                    self.push_rule(xm, y0, xm, y1, false);
                } else {
                    if stroke {
                        for (a, b) in edges {
                            let dx = (b.0 - a.0).abs();
                            let dy = (b.1 - a.1).abs();
                            if dy <= EDGE_EPS && dx >= 10.0 {
                                let ym = (a.1 + b.1) * 0.5;
                                self.push_rule(a.0, ym, b.0, ym, true);
                            } else if dx <= EDGE_EPS && dy >= 8.0 {
                                let xm = (a.0 + b.0) * 0.5;
                                self.push_rule(xm, a.1, xm, b.1, false);
                            }
                        }
                    }
                    if w >= 20.0 && h >= 16.0 {
                        self.push_graphic([x0, y0, x1, y1], false);
                        emitted_rect_graphic = true;
                    }
                }
            }
            if (has_curve || had_non_axis_segment)
                && !emitted_rect_graphic
                && let Some(path_bbox) = bbox
            {
                self.push_graphic(path_bbox, false);
            }
        }
        self.path.clear();
    }

    pub(super) fn image(&mut self, key: &str, size: (u32, u32)) {
        if let Some(recorder) = self.recorder() {
            (recorder.record_image)(self, key, size);
        }
        if !self.is_artifact() {
            self.out.image_count += 1;
            let corners = [
                transform(&self.state.ctm, 0.0, 0.0),
                transform(&self.state.ctm, 1.0, 0.0),
                transform(&self.state.ctm, 0.0, 1.0),
                transform(&self.state.ctm, 1.0, 1.0),
            ];
            let mut x0 = f64::INFINITY;
            let mut y0 = f64::INFINITY;
            let mut x1 = f64::NEG_INFINITY;
            let mut y1 = f64::NEG_INFINITY;
            for (cx, cy) in corners {
                x0 = x0.min(cx);
                y0 = y0.min(cy);
                x1 = x1.max(cx);
                y1 = y1.max(cy);
            }
            self.push_graphic([x0, y0, x1, y1], true);
        } else {
            self.out.artifact_image_count += 1;
        }
    }

    pub(super) fn draw_xobject(
        &mut self,
        name: &str,
        resources: &Rc<Dict>,
        depth: usize,
    ) -> Result<()> {
        let xobjects = self.document.lookup_dict(resources, "XObject")?;
        let Some(entry) = xobjects.get(name) else {
            return Ok(());
        };
        let id = entry.ref_id();
        let Object::Stream(stream) = self.document.resolve(entry)? else {
            return Ok(());
        };
        match stream.dict.get("Subtype").and_then(Object::as_name) {
            Some("Image") => {
                let (key, size) = if self.geometry.is_some() {
                    let key = match entry {
                        Object::Ref(number, generation) => {
                            weavon_ast::join_text!(number, " ", generation, " R")
                        }
                        _ => name.to_owned(),
                    };
                    let mut pixels = |key| -> Result<u32> {
                        let value = self.document.lookup(&stream.dict, key)?.as_i64();
                        Ok(value
                            .and_then(|value| u32::try_from(value).ok())
                            .unwrap_or(0))
                    };
                    (key, (pixels("Width")?, pixels("Height")?))
                } else {
                    (String::new(), (0, 0))
                };
                self.image(&key, size);
            }
            Some("Form") => {
                // A form that draws itself, directly or through other
                // forms, stops here.
                if depth >= MAX_FORM_DEPTH || id.is_some_and(|id| self.forms.contains(&id)) {
                    return Ok(());
                }
                // Each run of a form takes from the budget, also when the
                // form data is in the cache.
                if !self.budget.take_form_run() {
                    self.stop();
                    return Ok(());
                }
                let cached = id.and_then(|id| {
                    self.cache
                        .forms
                        .binary_search_by_key(&id, |&(k, _)| k)
                        .ok()
                        .map(|i| Rc::clone(&self.cache.forms[i].1))
                });
                let data = match cached {
                    Some(data) => data,
                    None => match self.document.decode_stream(&stream)? {
                        Ok(data) => {
                            let data = Rc::new(data);
                            if let Some(id) = id
                                && let Err(i) =
                                    self.cache.forms.binary_search_by_key(&id, |&(k, _)| k)
                            {
                                self.cache.forms.insert_at(i, (id, Rc::clone(&data)));
                            }
                            data
                        }
                        Err(_) => {
                            self.out.skipped_streams += 1;
                            return Ok(());
                        }
                    },
                };
                let form_resources = match self.document.lookup(&stream.dict, "Resources")? {
                    Object::Dict(dict) => dict,
                    _ => Rc::clone(resources),
                };
                let saved_state = self.state.clone();
                let saved_stack = self.stack.len();
                let saved_marked = self.marked.len();
                let saved_text = (self.text_matrix, self.line_matrix);
                let saved_path = std::mem::take(&mut self.path);
                if let Some(matrix) = self
                    .document
                    .lookup(&stream.dict, "Matrix")?
                    .as_array()
                    .and_then(matrix_of)
                {
                    self.state.ctm = multiply(&matrix, &self.state.ctm);
                }
                if let Some(recorder) = self.recorder()
                    && let Some(bbox) = stream.dict.get("BBox")
                    && let Some(bbox) = self.document.rectangle(bbox)?
                {
                    (recorder.clip_to_form)(self, bbox);
                }
                if let Some(id) = id {
                    self.forms.push(id);
                }
                let result = self.run(&data, &form_resources, depth + 1);
                if id.is_some() {
                    self.forms.pop();
                }
                self.state = saved_state;
                self.stack.truncate(saved_stack);
                self.marked.truncate(saved_marked);
                (self.text_matrix, self.line_matrix) = saved_text;
                self.path = saved_path;
                result?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Skips an inline image: the key and value pairs, `ID`, the data
    /// and `EI`.
    pub(super) fn inline_image(&mut self, parser: &mut Parser<'_>) {
        let mut key = None;
        let mut size = (0, 0);
        loop {
            match parser.lexer.next() {
                Ok(Some(Token::Keyword(b"ID"))) => break,
                Ok(Some(Token::Name(name))) => key = Some(name),
                Ok(Some(Token::Int(value))) => {
                    let value = u32::try_from(value).unwrap_or(0);
                    match key.take().as_deref() {
                        Some("W" | "Width") => size.0 = value,
                        Some("H" | "Height") => size.1 = value,
                        _ => {}
                    }
                }
                Ok(Some(_)) => key = None,
                Ok(None) | Err(_) => return,
            }
        }
        let data = parser.lexer.data;
        let mut position = parser.lexer.pos + 1;
        while position + 2 <= data.len() {
            if data.get(position - 1).is_some_and(|&b| is_white(b))
                && data.get(position..).is_some_and(|s| s.starts_with(b"EI"))
                && data
                    .get(position + 2)
                    .is_none_or(|&b| is_white(b) || is_delimiter(b))
            {
                parser.lexer.pos = position + 2;
                self.image("inline", size);
                return;
            }
            position += 1;
        }
        parser.lexer.pos = data.len();
        self.image("inline", size);
    }
}
