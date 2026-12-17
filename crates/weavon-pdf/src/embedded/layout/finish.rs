use super::*;

impl<'d> Layout<'d, '_> {
    /// Draws the end section with the notes from index `first` on.
    pub(super) fn endnotes(&mut self, first: usize) -> Result<()> {
        if self.notes.len() <= first {
            return Ok(());
        }
        let size = self.s.font_size;
        let lh = self.body_lh();
        self.gap(size * 1.2);
        self.flush_gap();
        self.ensure(3.0 * lh)?;
        let (x, w) = self.content_box();
        self.x_ref_left = x;
        self.w_ref = w;
        let y = self.y;
        line_to(self.fg(Mark::Artifact), RULE, 0.6, x, y, x + w * 0.3);
        self.y -= size * 0.6;
        let mut style = self.style(size);
        style.bold = true;
        let mut pieces = Vec::new();
        let heading = self.s.notes_title.as_deref().unwrap_or("Notes");
        self.words(&mut pieces, heading, &style)?;
        self.tagged("P", |layout| {
            layout.paragraph(&pieces, x, w, size, lh, Align::Left, size * 0.4)
        })?;
        let gutter = 22.0;
        let mut index = first;
        while index < self.notes.len() {
            let blocks = self.notes[index];
            self.flush_gap();
            let (_, cur_w) = self.content_box();
            let pre_stacked = cur_w - gutter < MIN_LIST_BODY_WIDTH;
            self.ensure(if pre_stacked { 2.0 * lh } else { lh })?;
            let (x, w) = self.content_box();
            self.x_ref_left = x;
            self.w_ref = w;
            let stacked_marker = w - gutter < MIN_LIST_BODY_WIDTH;
            let (cx, cw) = if stacked_marker {
                (x, w)
            } else {
                (x + gutter, w - gutter)
            };
            if self.note_anchors.len() <= index {
                self.note_anchors.resize(index + 1, None);
            }
            let pos = (self.page_index(), x + self.col_dx, self.y);
            if let Some(slot) = self.note_anchors.get_mut(index) {
                *slot = Some(pos);
            }
            let note = self.tags.begin("Note");
            let style = self.style(size);
            let lbl_elem = self.tags.create("Lbl", note);
            let note_dir = self.effective_dir().unwrap_or(Direction::Ltr);
            if stacked_marker {
                self.marker = Some(Marker {
                    kind: MarkerKind::Text(cat_u("", (index + 1) as u64, ".")),
                    style: self.ts.intern(&style)?,
                    pos: MarkerPos::LeftAligned { x, max_w: w },
                    elem: lbl_elem,
                    dir: note_dir,
                });
                self.place_marker()?;
                self.y -= lh;
            } else {
                self.marker = Some(Marker {
                    kind: MarkerKind::Text(cat_u("", (index + 1) as u64, ".")),
                    style: self.ts.intern(&style)?,
                    pos: MarkerPos::RightAligned {
                        right: cx - 6.0,
                        min_x: x,
                    },
                    elem: lbl_elem,
                    dir: note_dir,
                });
            }
            self.blocks(blocks, cx, cw, 1)?;
            if self.marker.is_some() {
                self.place_marker()?;
                self.y -= lh;
            }
            self.tags.end();
            self.gap(size * 0.3);
            index += 1;
        }
        Ok(())
    }

    /// Gives the deferred pass diagnostics and raw HTML warnings.
    /// Font missing-glyph and complex-script diagnostics are reported by the
    /// caller after watermark/Bates stamps have also shaped their text.
    pub(super) fn report(&mut self) {
        let mut nodes = std::mem::take(&mut self.pending_nodes);
        for (index, diagnostic) in std::mem::take(&mut self.pending_diagnostics)
            .into_iter()
            .enumerate()
        {
            match nodes.remove(&index) {
                Some(node) => self.ctx.emit_node_diagnostic(diagnostic, node),
                None => self.ctx.emit_diagnostic(diagnostic),
            }
        }
        if let Some((original, replacement)) = self.math_alphabet_fallback {
            let install = if super::super::pack_coverage::covers("math", original) {
                "Run `weavon setup --fonts math`, or set"
            } else {
                "Set"
            };
            self.ctx.emit_diagnostic(
                Diagnostic::warning(
                    "W_PDF_MATH_ALPHABET_FALLBACK",
                    { let mut b1 = [0u8; 4]; let mut b2 = [0u8; 4]; concat_parts(&["The PDF shows some mathematical letters or digits in plain form, for example ", replacement.encode_utf8(&mut b1), " for ", original.encode_utf8(&mut b2), "."]) },
                )
                .with_help(cat2(install, " `pdf-font` to a local font file that has the mathematical glyphs.")),
            );
        }
        if !self.html_ignored.is_empty() {
            self.html_ignored.sort_cold();
            self.html_ignored.dedup();
            let shown: Vec<String> = self
                .html_ignored
                .iter()
                .take(MAX_SHOWN_TAGS)
                .map(|name| cat3("<", name, ">"))
                .collect();
            let more = if self.html_ignored.len() > MAX_SHOWN_TAGS {
                ", ..."
            } else {
                ""
            };
            self.ctx.emit_diagnostic(
                Diagnostic::warning(
                    "W_PDF_RAW_HTML_IGNORED",
                    concat_parts(&["The embedded PDF engine does not show this raw HTML: ", &shown.join(", "), more, "."]),
                )
                .with_help("Use Markdown, or the supported inline tags such as <sup>, <sub>, <mark> and <span style>."),
            );
        }
    }

    /// Writes the page number, the header, the footer, and any CSS `@page`
    /// margin boxes (`@top-left`, `@top-center`, `@top-right`, `@bottom-left`,
    /// `@bottom-center`, `@bottom-right`) as PDF/UA pagination `/Artifact`s.
    pub(super) fn decorations(
        &mut self,
        index: usize,
        count: usize,
        counters: &PageCounter,
        family_faces: &[MarginFamily],
    ) -> String {
        let mut out = String::new();
        let geom = self.page_geom(index);
        let group = self.page_names.group(index);
        let page_rule = self.s.sheet.page.resolve(index, group);
        let default_size = (self.s.font_size * 0.8).max(6.0);
        let pages_str = (self.s.prepend_pages + count + self.s.append_pages).to_string();
        let counter_value = self.s.prepend_pages as u64 + counters.get(index);
        let page_text = PageText {
            index,
            count,
            counter_value,
            pages_str,
            default_size,
            family_faces,
        };

        let css_places_page_counter = page_rule.boxes.iter().any(|opt| {
            opt.as_ref().is_some_and(|rule| {
                rule.content.as_ref().is_some_and(|c| {
                    c.as_ref().is_some_and(|items| {
                        items
                            .iter()
                            .any(|item| matches!(item, ContentItem::CounterPage(_)))
                    })
                })
            })
        });

        let default_page_num = (self.s.page_numbers && !css_places_page_counter)
            .then(|| page_text.format_page(CounterStyle::Decimal));
        let suppress_first_header = index == 0 && self.has_title_on_page_1;
        let rows = [
            (
                "Header",
                true,
                [
                    (
                        MarginBoxPos::TopLeft,
                        Align::Left,
                        (!suppress_first_header)
                            .then_some(self.s.header[0].as_ref())
                            .flatten(),
                    ),
                    (MarginBoxPos::TopCenter, Align::Center, None),
                    (
                        MarginBoxPos::TopRight,
                        Align::Right,
                        (!suppress_first_header)
                            .then_some(self.s.header[1].as_ref())
                            .flatten(),
                    ),
                ],
            ),
            (
                "Footer",
                false,
                [
                    (
                        MarginBoxPos::BottomLeft,
                        Align::Left,
                        self.s.footer[0].as_ref(),
                    ),
                    (
                        MarginBoxPos::BottomCenter,
                        Align::Center,
                        default_page_num.as_ref(),
                    ),
                    (
                        MarginBoxPos::BottomRight,
                        Align::Right,
                        self.s.footer[1].as_ref(),
                    ),
                ],
            ),
        ];

        let left_x = geom.left;
        let right_x = geom.width - geom.right;

        for (kind, is_header, slots) in rows {
            let mut items: Vec<BoxEntry> = Vec::new();
            for (pos, slot_align, fallback) in slots {
                let entry = match &page_rule.boxes[pos.index()] {
                    Some(mbox) if mbox.content.is_some() => {
                        self.margin_box_entry(mbox, slot_align, &page_text)
                    }
                    _ => fallback_box_entry(fallback, slot_align, &page_text),
                };
                if let Some(entry) = entry {
                    items.push(entry);
                }
            }
            if items.is_empty() {
                continue;
            }
            let max_size = items
                .iter()
                .map(|item| item.size)
                .fold(default_size, f64::max);
            let y = if is_header {
                geom.height - (geom.top * 0.5).max(max_size + 4.0)
            } else {
                (geom.bottom * 0.5 - max_size * 0.3).max(4.0)
            };
            self.draw_decoration_row(&mut out, kind, items, y, (left_x, right_x));
        }
        out
    }

    fn margin_box_entry(
        &self,
        mbox: &MarginBoxRule,
        slot_align: Align,
        page: &PageText<'_>,
    ) -> Option<BoxEntry> {
        let content = mbox.content.as_ref()?;
        let items = content.as_ref()?;
        let has_page_counter = items.iter().any(|item| {
            matches!(
                item,
                ContentItem::CounterPage(_)
                    | ContentItem::CounterPages
                    | ContentItem::CounterGroupPages
            )
        });
        let border_top = mbox.border_top.flatten();
        let border_bottom = mbox.border_bottom.flatten();
        // Avoid colliding CSS page counters with Bates stamps on body pages.
        let text = if self.s.has_bates && has_page_counter {
            String::new()
        } else {
            let mut text = String::new();
            for item in items {
                if text.len() >= MAX_GENERATED_TEXT_BYTES {
                    break;
                }
                match item {
                    ContentItem::Text(s) => {
                        push_bounded(&mut text, s, MAX_GENERATED_TEXT_BYTES);
                    }
                    ContentItem::CounterPage(style) => {
                        let formatted = page.format_page(*style);
                        push_bounded(&mut text, &formatted, MAX_GENERATED_TEXT_BYTES);
                    }
                    ContentItem::CounterPages => {
                        push_bounded(&mut text, &page.pages_str, MAX_GENERATED_TEXT_BYTES);
                    }
                    ContentItem::CounterGroupPages => {
                        let len = self
                            .page_names
                            .group_len(page.index, page.count)
                            .unwrap_or(page.count);
                        let s = len.to_string();
                        push_bounded(&mut text, &s, MAX_GENERATED_TEXT_BYTES);
                    }
                    ContentItem::StringRef(name, policy) => {
                        let resolved = self.resolve_string(name, *policy, page.index);
                        push_bounded(&mut text, &resolved, MAX_GENERATED_TEXT_BYTES);
                    }
                    ContentItem::TargetCounterPage(_) => {}
                    // A margin box has no line to fill between.
                    ContentItem::Leader(_) => {}
                }
            }
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        if text.is_empty() && border_top.is_none() && border_bottom.is_none() {
            return None;
        }
        let size = mbox
            .font_size
            .map_or(page.default_size, |sz| sz.resolve(self.s.font_size))
            .clamp(4.0, 48.0);
        let (css, mono) = mbox
            .family
            .as_ref()
            .and_then(|family| page.family_faces.iter().find(|(known, ..)| known == family))
            .map_or((None, false), |&(_, css, mono)| (css, mono));
        let font = Font::pick(
            mbox.bold.unwrap_or(false),
            mbox.italic.unwrap_or(false),
            mono,
        )
        .with_family(css);
        let color = mbox.color.unwrap_or(MUTED);
        let text_align = mbox.text_align.unwrap_or(slot_align);
        Some(BoxEntry {
            text,
            slot_align,
            text_align,
            font,
            size,
            color,
            border_top,
            border_bottom,
        })
    }

    fn draw_decoration_row(
        &mut self,
        out: &mut String,
        kind: &str,
        items: Vec<BoxEntry>,
        y: f64,
        (left_x, right_x): (f64, f64),
    ) {
        let content_w = (right_x - left_x).max(1.0);
        push_parts(
            out,
            &["/Artifact <</Type /Pagination /Subtype /", kind, ">> BDC\n"],
        );
        let single = items.len() == 1;
        let has_center = items.iter().any(|item| item.slot_align == Align::Center);
        for item in items {
            let width = if item.text.is_empty() {
                0.0
            } else {
                measure_text_with_checkboxes(&mut self.ts.fonts, &item.text, item.font, item.size)
            };
            let (box_x1, box_x2) = if single {
                (left_x, right_x)
            } else if !has_center {
                match item.slot_align {
                    Align::Left | Align::Start | Align::Justify => {
                        (left_x, left_x + content_w * 0.5)
                    }
                    Align::Right | Align::End => (left_x + content_w * 0.5, right_x),
                    Align::Center => (left_x + content_w / 3.0, left_x + 2.0 * content_w / 3.0),
                }
            } else {
                match item.slot_align {
                    Align::Left | Align::Start | Align::Justify => {
                        (left_x, left_x + content_w / 3.0)
                    }
                    Align::Center => (left_x + content_w / 3.0, left_x + 2.0 * content_w / 3.0),
                    Align::Right | Align::End => (left_x + 2.0 * content_w / 3.0, right_x),
                }
            };
            if !item.text.is_empty() {
                let box_w = (box_x2 - box_x1).max(1.0);
                let box_dir = self
                    .s
                    .dir
                    .unwrap_or_else(|| paragraph_direction(&item.text));
                let x = match item.text_align.resolve(box_dir) {
                    Align::Left | Align::Start | Align::Justify => box_x1,
                    Align::Center => box_x1 + ((box_w - width) * 0.5).max(0.0),
                    Align::Right | Align::End => (box_x2 - width).max(box_x1),
                };
                let clip = width > box_w + 0.01;
                if clip {
                    let clip_y = y - item.size * 0.5;
                    let clip_h = item.size * 2.0;
                    {
                        out.push_str("q ");
                        push_pdf_op(out, &[box_x1, clip_y, box_w, clip_h], "re W n");
                    }
                }
                draw_text_with_checkboxes(
                    &mut self.ts.fonts,
                    out,
                    &item.text,
                    item.font,
                    item.size,
                    item.color,
                    (x, y),
                    true,
                    box_dir,
                );
                if clip {
                    out.push_str("Q\n");
                }
            }
            if let Some((color, bwidth)) = item.border_bottom {
                line_to(out, color, bwidth, box_x1, y - item.size * 0.35, box_x2);
            }
            if let Some((color, bwidth)) = item.border_top {
                line_to(out, color, bwidth, box_x1, y + item.size * 1.1, box_x2);
            }
        }
        out.push_str("EMC\n");
    }

    pub(super) fn finish(mut self) -> Result<Rendered> {
        let last = self.page_index();
        if let Some(p) = self.pages.get_mut(last) {
            self.tags.set_offset(&mut p.fg, 0.0);
        }
        self.check_size()?;
        let count = self.pages.len();
        let counters = PageCounter::compute(&self.s.sheet.page, &self.page_names, count);
        // The margin boxes resolve each `font-family` list once, before the
        // pages borrow the layout.
        let rules = &self.s.sheet.page;
        let mut families: Vec<FontFamily> = rules
            .named
            .iter()
            .flat_map(|(_, named)| {
                std::iter::once(&named.base)
                    .chain([&named.first, &named.left, &named.right])
                    .chain(named.nth.iter().map(|(_, rule)| rule))
            })
            .chain(rules.nth.iter().map(|(_, _, rule)| rule))
            .chain([&rules.default, &rules.first, &rules.left, &rules.right])
            .flat_map(|rule| rule.boxes.iter().flatten())
            .filter_map(|mbox| mbox.family.clone())
            .collect();
        families.sort_cold();
        families.dedup();
        let mut family_faces: Vec<MarginFamily> = Vec::with_capacity(families.len());
        for family in families {
            let fonts = self.ts.fonts_mut();
            let css = fonts.resolve_family(&family.names);
            let mono = css.map_or(family.mono, |id| fonts.family_mono(id));
            for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
                fonts.prepare_stack(Font::pick(bold, italic, mono).with_family(css))?;
            }
            family_faces.push((family, css, mono));
        }
        let mut pages = Vec::with_capacity(count);
        let mut total_bytes = 0usize;
        for (index, mut page) in std::mem::take(&mut self.pages).into_iter().enumerate() {
            self.ctx.check_deadline()?;
            page.bg.sort_cold_by_key(|(z, _, _)| *z);
            let mut content = String::with_capacity(page.len() + 160);
            if page.bg.iter().any(|(_, _, ops)| !ops.is_empty()) {
                content.push_str("/Artifact BMC\n");
                for (_, dx, ops) in &page.bg {
                    if ops.is_empty() {
                        continue;
                    }
                    if *dx != 0.0 {
                        {
                            content.push_str("q 1 0 0 1 ");
                            push_num(&mut content, *dx);
                            content.push_str(" 0 cm\n");
                        }
                        content.push_str(ops);
                        content.push_str("Q\n");
                    } else {
                        content.push_str(ops);
                    }
                }
                content.push_str("EMC\n");
            }
            content.push_str(&page.fg);
            content.push_str(&self.decorations(index, count, &counters, &family_faces));
            total_bytes = total_bytes.saturating_add(content.len());
            if total_bytes > self.output_limit {
                return Err(pdf_err(cat_u(
                    "The PDF output exceeds ",
                    self.output_limit as u64,
                    " bytes.",
                )));
            }
            pages.push(content);
        }
        let mut images = self.images.take_images();
        for image in &mut images {
            if let Some(Form::Svg {
                data,
                limits,
                source,
            }) = &image.form
            {
                self.ctx.check_deadline()?;
                let mut ops = String::new();
                let budget = self.output_limit.saturating_sub(total_bytes);
                let emitted = parse_svg(data, limits).ok().and_then(|(scene, _)| {
                    emit_pdf_with_gstates_bounded(
                        &scene,
                        &mut ops,
                        Some(&mut SvgText(&mut self.ts.fonts)),
                        budget,
                    )
                    .ok()
                    .map(|gstates| (scene.width, scene.height, gstates))
                });
                let (width, height, gstates) = match emitted {
                    Some(emitted) => emitted,
                    None => {
                        total_bytes += budget.min(MAX_PDF_OPS_BYTES);
                        self.ctx.emit_diagnostic(
                            Diagnostic::warning(
                                "W_PDF_IMAGE_FALLBACK",
                                cat3("The SVG image ", source, " exceeds the PDF content stream limit. The PDF shows a placeholder."),
                            )
                            .with_help("Simplify the SVG image, or convert it to PNG."),
                        );
                        ops.push_str("q 0.5 G 0.01 w 0.01 0.01 0.98 0.98 re S 0.01 0.01 m 0.99 0.99 l 0.01 0.99 m 0.99 0.01 l S Q\n");
                        (1.0, 1.0, Vec::new())
                    }
                };
                total_bytes = total_bytes.saturating_add(ops.len());
                image.form = Some(Form::Vector {
                    ops,
                    width,
                    height,
                    gstates,
                });
            }
        }
        let page_sizes: Vec<(f64, f64)> = (0..count)
            .map(|i| {
                let g = self.page_geom(i);
                (g.width, g.height)
            })
            .collect();
        let mut annots = Vec::new();
        for (page, rect, link, elem) in self.link_areas {
            let Some(link_info) = self.links.get(link) else {
                continue;
            };
            let dest = |(page, x, y): (usize, f64, f64)| Action::Dest { page, x, y };
            let action = match &link_info.target {
                LinkTarget::Uri(uri) => Some(Action::Uri(uri.clone())),
                LinkTarget::Anchor(id) => self
                    .anchors
                    .binary_search_by(|(k, _)| k.as_str().cmp(id.as_str()))
                    .ok()
                    .and_then(|i| self.anchors.get(i))
                    .map(|a| dest(a.1)),
                LinkTarget::Note(index) => {
                    self.note_anchors.get(*index).copied().flatten().map(dest)
                }
            };
            let Some(action) = action else {
                // The target is not in the document, so the PDF has no
                // annotation. A `/Link` element needs one, so the element
                // becomes a `/Span`.
                if let Some(elem) = elem {
                    self.tags.retag(elem, "Span");
                }
                continue;
            };
            if let Some(elem) = elem {
                self.tags.add_annot(elem, annots.len());
            }
            annots.push(Annot {
                page,
                rect,
                action,
                contents: link_info.text.clone(),
                elem,
            });
        }
        let (width, height) = page_sizes
            .first()
            .copied()
            .unwrap_or((self.s.width, self.s.height));
        let mut named_dests: Vec<(String, usize, f64, f64)> = self
            .anchors
            .into_iter()
            .filter(|(id, _)| !id.is_empty() && !id.starts_with("__weavon_"))
            .map(|(id, (page, x, y))| (id, page, x, y))
            .collect();
        named_dests.sort_cold_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        Ok(Rendered {
            width,
            height,
            page_sizes,
            pages,
            annots,
            outlines: self.outlines,
            named_dests,
            images,
            tree: self.tags.finish(count),
            fonts: self.ts.fonts,
        })
    }
}

struct BoxEntry {
    text: String,
    slot_align: Align,
    text_align: Align,
    font: Font,
    size: f64,
    color: Rgb,
    border_top: Option<(Rgb, f64)>,
    border_bottom: Option<(Rgb, f64)>,
}

/// A `font-family` list of a margin box, its interned list and its
/// monospaced spacing.
type MarginFamily = (FontFamily, Option<FamilyId>, bool);

struct PageText<'a> {
    index: usize,
    count: usize,
    counter_value: u64,
    pages_str: String,
    default_size: f64,
    family_faces: &'a [MarginFamily],
}

impl PageText<'_> {
    fn format_page(&self, style: CounterStyle) -> String {
        style.format(self.counter_value)
    }
}

fn fallback_box_entry(
    raw: Option<&String>,
    slot_align: Align,
    page: &PageText<'_>,
) -> Option<BoxEntry> {
    let raw = raw?;
    let text = raw
        .replace("{page}", &page.format_page(CounterStyle::Decimal))
        .replace("{pages}", &page.pages_str);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    Some(BoxEntry {
        text,
        slot_align,
        text_align: slot_align,
        font: Font::REGULAR,
        size: page.default_size,
        color: MUTED,
        border_top: None,
        border_bottom: None,
    })
}
