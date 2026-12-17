use weavon_scene::LabelSuffix;

use super::*;

pub(super) fn indent(x: f64, w: f64, by: f64) -> (f64, f64) {
    if w - by < MIN_WIDTH {
        (x, w)
    } else {
        (x + by, w - by)
    }
}

pub(super) fn ordered_markers(attributes: &ListAttributes, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| {
            let number = attributes.start.saturating_add(index as i64);
            let label = match attributes.style {
                ListNumberStyle::LowerAlpha => alpha(number).to_lowercase(),
                ListNumberStyle::UpperAlpha => alpha(number),
                ListNumberStyle::LowerRoman => roman(number).to_lowercase(),
                ListNumberStyle::UpperRoman => roman(number),
                ListNumberStyle::DefaultStyle
                | ListNumberStyle::Example
                | ListNumberStyle::Decimal => number.to_string(),
            };
            match attributes.delim {
                ListNumberDelim::OneParen => cat2(&label, ")"),
                ListNumberDelim::TwoParens => cat3("(", &label, ")"),
                ListNumberDelim::Period | ListNumberDelim::DefaultDelim => cat2(&label, "."),
            }
        })
        .collect()
}

pub(super) fn alpha(number: i64) -> String {
    if number < 1 {
        return number.to_string();
    }
    let mut number = number;
    let mut letters = Vec::new();
    while number > 0 {
        number -= 1;
        letters.push(b'A' + (number % 26) as u8);
        number /= 26;
    }
    letters.reverse();
    String::from_utf8(letters).unwrap_or_default()
}

pub(super) fn roman(number: i64) -> String {
    if !(1..4000).contains(&number) {
        return number.to_string();
    }
    const VALS: [u16; 13] = [1000, 900, 500, 400, 100, 90, 50, 40, 10, 9, 5, 4, 1];
    const SYMS: &str = "M CM D CD C XC L XL X IX V IV I";
    let mut number = number;
    let mut out = String::new();
    for (&value, letters) in VALS.iter().zip(SYMS.split(' ')) {
        let value = i64::from(value);
        while number >= value {
            out.push_str(letters);
            number -= value;
        }
    }
    out
}

/// Checks whether a bullet-list item starts with a task checkbox
/// (`☐`, `☑`, or `☒`) followed by end-of-text or a space.
///
/// Returns the checkbox kind, any remaining text of the first `Str` after
/// trimming one leading space, the remaining inlines of the first block, and
/// whether that block is `Block::Plain`.
pub(super) fn split_task_item(item: &[Block]) -> Option<(Checkbox, &str, &[Inline], bool)> {
    let (inlines, is_plain) = match item.first()? {
        Block::Plain(inlines) => (inlines.as_slice(), true),
        Block::Para(inlines) => (inlines.as_slice(), false),
        _ => return None,
    };
    let Inline::Str(first) = inlines.first()? else {
        return None;
    };
    let mut chars = first.chars();
    let checkbox = Checkbox::from_char(chars.next()?)?;
    let rest_str = chars.as_str();
    if rest_str.is_empty() {
        let rest_inlines = match inlines.get(1) {
            None => inlines.get(1..).unwrap_or(&[]),
            Some(Inline::Space | Inline::SoftBreak) => inlines.get(2..).unwrap_or(&[]),
            Some(_) => return None,
        };
        Some((checkbox, "", rest_inlines, is_plain))
    } else if let Some(after_space) = rest_str.strip_prefix(' ') {
        Some((
            checkbox,
            after_space,
            inlines.get(1..).unwrap_or(&[]),
            is_plain,
        ))
    } else {
        None
    }
}

impl<'d> Layout<'d, '_> {
    pub(super) fn list(
        &mut self,
        items: &'d [Vec<Block>],
        entries: Vec<(ListBody<'d>, MarkerKind)>,
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        let style = self.style(self.s.font_size);
        let id = self.ts.intern(&style)?;
        let marker_size = self.ts.style(id).font_size();
        let widest = entries
            .iter()
            .map(|(_, marker)| match marker {
                MarkerKind::Text(text) => self.ts.measure(text, id),
                MarkerKind::Checkbox(_) => Checkbox::advance(marker_size),
            })
            .fold(0.0, f64::max);
        let gutter = (widest + 8.0).max(18.0);
        // A Word list item draws at its own indent, which counts from the
        // margin, so the list adds no gutter.
        let word = items
            .iter()
            .filter_map(|item| item.first())
            .any(|first| self.s.source.block(first).is_some());
        let stacked_marker = !word && w - gutter < MIN_LIST_BODY_WIDTH;
        let list_dir = self
            .effective_dir()
            .unwrap_or_else(|| list_blocks_direction(items));
        let rtl_list = list_dir == Direction::Rtl;
        let (cx, cw) = if stacked_marker || word {
            (x, w)
        } else if rtl_list {
            (x, w - gutter)
        } else {
            (x + gutter, w - gutter)
        };
        let tight = items
            .iter()
            .all(|item| !matches!(item.first(), Some(Block::Para(_))));
        let item_gap = if word {
            0.0
        } else if tight {
            self.s.font_size * 0.25
        } else {
            self.para_gap()
        };
        self.list_depth += 1;
        self.tags.begin("L");
        for (body, marker) in entries {
            self.ctx.check_deadline()?;
            let list_item = self.tags.begin("LI");
            let lbl_elem = self.tags.create("Lbl", list_item);
            let (kind, style, pos) = if stacked_marker {
                let (body_h, body_break) = match &body {
                    ListBody::Blocks(blocks) => match blocks.first() {
                        Some(first) => self.block_initial_fit_height(first, cw, 0.0, depth + 1)?,
                        None => (0.0, false),
                    },
                    ListBody::Task {
                        rest_str,
                        rest_inlines,
                        tail,
                        ..
                    } => {
                        if !rest_str.is_empty() || !rest_inlines.is_empty() {
                            (
                                self.task_first_fit_height(
                                    rest_str,
                                    rest_inlines,
                                    &style,
                                    id,
                                    cw,
                                    0.0,
                                )?,
                                false,
                            )
                        } else {
                            match tail.first() {
                                Some(first) => {
                                    self.block_initial_fit_height(first, cw, 0.0, depth + 1)?
                                }
                                None => (0.0, false),
                            }
                        }
                    }
                };
                self.flush_gap();
                if body_break && !self.at_top() {
                    self.new_page()?;
                    self.pending_gap = 0.0;
                } else {
                    self.ensure(self.body_lh() + body_h + 0.05)?;
                }
                let pos = if rtl_list {
                    MarkerPos::RightAligned {
                        right: x + w,
                        min_x: x,
                    }
                } else {
                    MarkerPos::LeftAligned { x, max_w: w }
                };
                (marker, id, pos)
            } else if let ListBody::Blocks([first, ..]) = body
                && let Some(format) = self.s.source.block(first).copied()
            {
                let style = self.para_style(format.size, Some(format));
                let kind = match (self.s.source.label(first), marker) {
                    (Some(label), MarkerKind::Text(_)) => MarkerKind::Text(label.text.clone()),
                    (_, marker) => marker,
                };
                let (_, _, text_x, _) = format.frame(x, w);
                let pos = MarkerPos::LeftAligned {
                    x: text_x + format.first_line,
                    max_w: w,
                };
                (kind, self.ts.intern(&style)?, pos)
            } else {
                let pos = if rtl_list {
                    MarkerPos::LeftAligned {
                        x: x + cw + 6.0,
                        max_w: (gutter - 6.0).max(1.0),
                    }
                } else {
                    MarkerPos::RightAligned {
                        right: cx - 6.0,
                        min_x: x,
                    }
                };
                (marker, id, pos)
            };
            self.marker = Some(Marker {
                kind,
                style,
                pos,
                elem: lbl_elem,
                dir: list_dir,
            });
            if stacked_marker {
                self.place_marker()?;
                self.y -= self.body_lh();
            }
            self.tagged("LBody", |layout| match body {
                ListBody::Blocks(blocks) => layout.blocks(blocks, cx, cw, depth + 1),
                ListBody::Task {
                    rest_str,
                    rest_inlines,
                    is_plain,
                    tail,
                } => {
                    if !rest_str.is_empty() || !rest_inlines.is_empty() {
                        layout.task_first_block(
                            rest_str,
                            rest_inlines,
                            is_plain,
                            cx,
                            cw,
                            depth + 1,
                        )?;
                    }
                    layout.blocks(tail, cx, cw, depth + 1)
                }
            })?;
            if self.marker.is_some() {
                self.place_marker()?;
                self.y -= self.body_lh();
            }
            self.tags.end();
            self.gap(item_gap);
        }
        self.tags.end();
        self.list_depth -= 1;
        if !word {
            let gap = self.para_gap();
            self.gap(gap);
        }
        Ok(())
    }

    /// Moves the first line of the Word list paragraph `block` with the
    /// format `format` after its label. A tab after the label goes to the
    /// indent when the label ends before it, else to the next default tab
    /// stop.
    #[inline(never)]
    pub(super) fn label_indent(
        &mut self,
        format: Option<&mut BlockFormat>,
        block: &Block,
        style: &RunStyle,
    ) -> Result<()> {
        let (Some(format), Some(label)) = (format, self.s.source.label(block)) else {
            return Ok(());
        };
        let id = self.ts.intern(style)?;
        let end = format.first_line + self.ts.measure(&label.text, id);
        let tab = self.s.source.tab;
        format.first_line = match label.suffix {
            LabelSuffix::Space => end + self.ts.measure(" ", id),
            LabelSuffix::Nothing => end,
            _ if end < 0.0 => 0.0,
            _ => (((format.start + end) / tab).floor() + 1.0) * tab - format.start,
        };
        Ok(())
    }

    pub(super) fn task_first_block(
        &mut self,
        rest_str: &str,
        rest_inlines: &'d [Inline],
        is_plain: bool,
        x: f64,
        w: f64,
        depth: usize,
    ) -> Result<()> {
        self.ctx.check_deadline()?;
        let size = self.s.font_size;
        let lh = self.body_lh();
        let gap = if is_plain {
            size * 0.25
        } else {
            self.para_gap()
        };
        if depth > self.max_depth {
            let style = self.style(size);
            let mut pieces = Vec::new();
            if !rest_str.is_empty() {
                self.words(&mut pieces, rest_str, &style)?;
            }
            let text = stringify(rest_inlines);
            if !text.is_empty() {
                self.words(&mut pieces, &text, &style)?;
            }
            return self.tagged("P", |layout| {
                layout.paragraph(&pieces, x, w, size, lh, Align::Left, gap)
            });
        }
        if rest_str.is_empty()
            && let Some((attr, alt, target)) = single_image(rest_inlines)
            && self.figure_image(attr, alt, target, x, w, depth)?
        {
            self.gap(gap);
            return Ok(());
        }
        let style = self.style(size);
        let align = self.s.text_align;
        self.tagged("P", |layout| {
            let mut pieces = Vec::new();
            if !rest_str.is_empty() {
                layout.words(&mut pieces, rest_str, &style)?;
            }
            layout.inlines(rest_inlines, &style, 0, &mut pieces)?;
            layout.paragraph(&pieces, x, w, size, lh, align, gap)
        })
    }
}
