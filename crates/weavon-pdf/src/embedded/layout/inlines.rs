use super::*;

impl<'d, 'c> Layout<'d, 'c> {
    #[expect(
        clippy::too_many_arguments,
        reason = "constructing one layout pass takes the shared resources and pass state"
    )]
    pub(super) fn new(
        settings: &'c Settings,
        context: &'c mut Context,
        fonts: Fonts,
        images: ImageStore,
        max_depth: usize,
        output_limit: usize,
        anchor_pages: HashMap<String, usize>,
        known_page_count: usize,
        known_page_names: PageNames,
        dry_run: bool,
    ) -> Self {
        let geom0 = settings.page_geom(0, &known_page_names);
        let top0 = geom0.height - geom0.top;
        let width0 = geom0.width - geom0.left - geom0.right;
        let initial_section_numbers = init_section_numbers(&settings.number_offset);
        Layout {
            s: settings,
            ctx: context,
            pages: vec![PageBuf::default()],
            page: 0,
            y: top0,
            pending_gap: 0.0,
            frames: Vec::new(),
            frame_z: 0,
            outer_frame_pad: 0.0,
            mods: Vec::new(),
            marker: None,
            list_depth: 0,
            anchors: Vec::new(),
            note_anchors: Vec::new(),
            outlines: Vec::new(),
            links: Vec::new(),
            link_areas: Vec::new(),
            link_elems: Vec::new(),
            notes: Vec::new(),
            foot: Footnotes::default(),
            max_depth,
            content_bytes: 0,
            output_limit,
            page_top: top0,
            images,
            tags: Tagger::default(),
            ts: Typeset {
                fonts,
                styles: Vec::new(),
                index: Vec::new(),
            },
            formulas: Vec::new(),
            math_alphabet_fallback: None,
            col: 0,
            col_dx: 0.0,
            col_top: top0,
            columns_on: false,
            html_ignored: Vec::new(),
            x_ref_left: geom0.left,
            w_ref: width0,
            ancestor_classes: Vec::new(),
            ancestor_ids: Vec::new(),
            page_strings: Vec::new(),
            anchor_pages,
            known_page_count,
            used_target_anchors: HashSet::new(),
            dry_run,
            pending_diagnostics: Vec::new(),
            pending_nodes: BTreeMap::new(),
            section_numbers: initial_section_numbers,
            min_heading_level: 1,
            heading_index: HashMap::new(),
            blocks: &[],
            math_paths: None,
            drawn_para_format: None,
            figure_counter: 0,
            table_counter: 0,
            has_title_on_page_1: false,
            dir_stack: settings.dir.into_iter().collect(),
            page_names: PageNames::default(),
            known_page_names,
            pending_leader: None,
        }
    }

    pub(super) fn run_document(
        &mut self,
        doc: &'d weavon_ast::Pandoc,
        info: &DocInfo,
    ) -> Result<()> {
        self.blocks = &doc.blocks;
        let has_nonzero_offset = self.s.number_offset.iter().any(|&v| v != 0);
        self.min_heading_level = if has_nonzero_offset {
            1
        } else {
            self.find_min_heading_level(&doc.blocks).unwrap_or(1)
        };
        self.title_block(info)?;
        self.abstract_block(doc, info)?;
        if self.s.table_of_contents {
            // The contents and the pages share one heading order, so a
            // heading without an id gets the same anchor on both sides.
            self.heading_index = heading_order(&doc.blocks)
                .into_iter()
                .enumerate()
                .map(|(index, key)| (key, index))
                .collect();
            self.toc_block(doc, info)?;
        }
        if self.s.list_of_figures {
            self.lof_block(doc)?;
        }
        if self.s.list_of_tables {
            self.lot_block(doc)?;
        }
        if self.s.columns > 1 {
            self.flush_gap();
            self.columns_on = true;
            self.col_top = self.y;
            self.page_top = self.y;
        }
        let (x, w) = self.content_box();
        self.x_ref_left = x;
        self.w_ref = w;
        self.blocks(&doc.blocks, x, w, 0)?;
        self.finish_notes()
    }
}

/// Applies the style change of a supported HTML tag.
impl Layout<'_, '_> {
    pub(super) fn apply_tag(&mut self, tag: &Tag, style: &mut RunStyle) {
        match tag {
            Tag::Sup => {
                style.rise += 0.33 * style.scale;
                style.scale *= 0.7;
            }
            Tag::Sub => {
                style.rise -= 0.15 * style.scale;
                style.scale *= 0.7;
            }
            Tag::Underline => style.underline = true,
            Tag::Bold => style.bold = true,
            Tag::Italic => style.italic = !style.italic,
            Tag::Strike => style.strike = true,
            Tag::Ruby | Tag::RubyBase | Tag::RubyText | Tag::RubyParen => {}
            Tag::Span(attr) => self.apply_classes(attr, style),
        }
    }
}

pub(super) fn redline_span_kind(inline: &Inline) -> Option<u8> {
    let Inline::Span(b) = inline else {
        return None;
    };
    let (attr, _) = &**b;
    if attr.classes.iter().any(|c| c == DELETION_CLASS) {
        Some(1)
    } else if attr.classes.iter().any(|c| c == INSERTION_CLASS) {
        Some(2)
    } else {
        None
    }
}

pub(super) fn first_inline_char(inline: &Inline) -> Option<char> {
    match inline {
        Inline::Str(s) => s.chars().next(),
        Inline::Code(b) => b.1.chars().next(),
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => Some(' '),
        Inline::Emph(xs)
        | Inline::Strong(xs)
        | Inline::Underline(xs)
        | Inline::Strikeout(xs)
        | Inline::Superscript(xs)
        | Inline::Subscript(xs)
        | Inline::SmallCaps(xs)
        | Inline::Quoted(_, xs) => xs.iter().find_map(first_inline_char),
        Inline::Span(b) => b.1.iter().find_map(first_inline_char),
        Inline::Link(b) => b.1.iter().find_map(first_inline_char),
        Inline::Cite(b) => b.1.iter().find_map(first_inline_char),
        _ => None,
    }
}

pub(super) fn needs_redline_gap(out: &[Piece], next: &Inline) -> bool {
    let prev_ends_word = match out.last() {
        Some(Piece::Text(text, _)) => text
            .chars()
            .last()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | '{' | '“' | '‘')),
        _ => false,
    };
    if !prev_ends_word {
        return false;
    }
    first_inline_char(next).is_some_and(|c| {
        !c.is_whitespace() && !matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
    })
}

impl Layout<'_, '_> {
    pub(super) fn apply_classes(&mut self, attr: &Attr, style: &mut RunStyle) {
        if let Some(bg) = self.apply_text_classes(attr, style) {
            style.bg = Some(bg);
        }
    }

    /// Applies the classes and the `style` attribute of `attr` to the text,
    /// and returns the `background` of the `style` attribute. A table cell
    /// fills its box with that background.
    pub(super) fn apply_text_classes(&mut self, attr: &Attr, style: &mut RunStyle) -> Option<Rgb> {
        for class in &attr.classes {
            match class.as_str() {
                INSERTION_CLASS => {
                    style.color = INSERTED;
                    style.underline = true;
                }
                DELETION_CLASS => {
                    style.color = DELETED;
                    style.strike = true;
                }
                "smallcaps" => style.caps = true,
                "underline" | "ul" => style.underline = true,
                "mark" => style.bg = Some(MARK),
                "small" => style.scale *= 0.85,
                "kbd" => {
                    style.mono = true;
                    style.bg = Some(PILL);
                    style.scale *= 0.92;
                }
                _ => {}
            }
        }
        let (_, value) = attr.attributes.iter().find(|(key, _)| key == "style")?;
        let css = css::inline_style(value);
        if let Some(bold) = css.bold {
            style.bold = bold;
        }
        if let Some(italic) = css.italic {
            style.italic = italic;
        }
        if let Some(family) = &css.family {
            style.set_family(self.ts.fonts_mut(), family);
        }
        style.underline |= css.underline;
        style.strike |= css.strike;
        if let Some(color) = css.color {
            style.color = color;
        }
        if let Some(em) = css.emphasis {
            style.emphasis = em;
        }
        css.background
    }
}

impl<'d> Layout<'d, '_> {
    // Styles and inline flattening.

    pub(super) fn style(&mut self, size: f64) -> RunStyle {
        let mut style = RunStyle {
            cjk: 0,
            size,
            bold: false,
            italic: false,
            mono: false,
            family: None,
            caps: false,
            color: self.s.color,
            underline: false,
            strike: false,
            bg: None,
            code_box: None,
            scale: 1.0,
            rise: 0.0,
            link: None,
            emphasis: self.s.text_emphasis,
        };
        let family = self
            .s
            .sheet
            .para
            .family
            .as_ref()
            .or(self.s.sheet.body.family.as_ref());
        if let Some(family) = family {
            style.set_family(self.ts.fonts_mut(), family);
        }
        for change in &self.mods {
            match change {
                Mod::Inserted => {
                    style.color = INSERTED;
                    style.underline = true;
                }
                Mod::Deleted => {
                    style.color = DELETED;
                    style.strike = true;
                }
                Mod::Caption => {
                    style.color = MUTED;
                    style.italic = true;
                }
                Mod::Style(div_style) => {
                    if let Some(color) = div_style.color {
                        style.color = color;
                    }
                    if let Some(bold) = div_style.bold {
                        style.bold = bold;
                    }
                    if let Some(italic) = div_style.italic {
                        style.italic = italic;
                    }
                    if let Some(family) = &div_style.family {
                        style.set_family(self.ts.fonts_mut(), family);
                    }
                    style.underline |= div_style.underline;
                    style.strike |= div_style.strike;
                }
            }
        }
        style
    }

    pub(super) fn inlines(
        &mut self,
        inlines: &'d [Inline],
        style: &RunStyle,
        depth: usize,
        out: &mut Vec<Piece>,
    ) -> Result<()> {
        self.inline_pieces(inlines, style, depth, out, false)
    }

    pub(super) fn inline_pieces(
        &mut self,
        inlines: &'d [Inline],
        style: &RunStyle,
        depth: usize,
        out: &mut Vec<Piece>,
        measure: bool,
    ) -> Result<()> {
        if depth > self.max_depth {
            return self.words(out, &stringify(inlines), style);
        }
        let first_piece = out.len();
        let mut st = InlineState {
            current: style.clone(),
            hidden: false,
            open: Vec::new(),
            ruby: None,
        };
        let mut prev_redline: Option<u8> = None;
        for inline in inlines {
            if let Inline::RawInline(b) = inline
                && inline_html::is_html(&b.0.0)
            {
                prev_redline = None;
                self.push_html_events(&b.1, &mut st, out, measure)?;
                continue;
            }
            if !st.hidden {
                if let Some(acc) = st.ruby.as_mut() {
                    if !acc.in_rp {
                        let s = stringify(slice::from_ref(inline));
                        if acc.in_rt {
                            acc.annotation.push_str(&s);
                        } else {
                            if acc.base.is_empty() {
                                acc.base_style = st.current.clone();
                            }
                            acc.base.push_str(&s);
                        }
                    }
                    continue;
                }
                let curr_redline = redline_span_kind(inline);
                if let (Some(prev), Some(curr)) = (prev_redline, curr_redline)
                    && prev != curr
                    && needs_redline_gap(out, inline)
                {
                    out.push(Piece::Space(self.ts.intern(&st.current)?));
                }
                self.inline(inline, &st.current, depth, out, measure)?;
                prev_redline = curr_redline;
            }
        }
        if let Some(mut acc) = st.ruby.take() {
            self.flush_ruby(&mut acc, out)?;
        }
        if depth == 0 {
            self.cjk_run_faces(out.get_mut(first_piece..).unwrap_or(&mut []))?;
        }
        Ok(())
    }

    fn flush_ruby(&mut self, acc: &mut RubyAccum, out: &mut Vec<Piece>) -> Result<()> {
        if acc.base.is_empty() && acc.annotation.is_empty() {
            return Ok(());
        }
        let base = normalize_nfc(&acc.base).into_owned();
        let annotation = normalize_nfc(&acc.annotation).into_owned();
        acc.base.clear();
        acc.annotation.clear();
        if annotation.is_empty() {
            return self.words(out, &base, &acc.base_style);
        }
        let style_id = self.ts.intern(&acc.base_style)?;
        let base_width = self.ts.measure(&base, style_id);
        let ruby_size = (acc.base_style.font_size() * 0.42).max(4.0);
        let ruby_width = self.ts.fonts.measure(&annotation, acc.base_style.font()) * ruby_size;
        let width = base_width.max(ruby_width);
        out.push(Piece::Ruby(RubyPiece {
            base,
            annotation,
            style: style_id,
            base_width,
            ruby_width,
            width,
            ruby_size,
            left_overhang: 0.0,
            right_overhang: 0.0,
        }));
        Ok(())
    }

    fn push_html_events(
        &mut self,
        html: &str,
        st: &mut InlineState,
        out: &mut Vec<Piece>,
        measure: bool,
    ) -> Result<()> {
        for event in inline_html::events(html) {
            match event {
                Event::Open(name, tag) => {
                    if !st.hidden {
                        match &tag {
                            Tag::Ruby => {
                                st.ruby = Some(RubyAccum {
                                    base: String::new(),
                                    annotation: String::new(),
                                    base_style: st.current.clone(),
                                    in_rt: false,
                                    in_rp: false,
                                });
                                continue;
                            }
                            Tag::RubyBase => {
                                if let Some(acc) = st.ruby.as_mut() {
                                    if !acc.base.is_empty() && !acc.annotation.is_empty() {
                                        self.flush_ruby(acc, out)?;
                                    }
                                    acc.in_rt = false;
                                    acc.in_rp = false;
                                }
                                continue;
                            }
                            Tag::RubyText => {
                                if let Some(acc) = st.ruby.as_mut() {
                                    acc.in_rt = true;
                                    acc.in_rp = false;
                                }
                                continue;
                            }
                            Tag::RubyParen => {
                                if let Some(acc) = st.ruby.as_mut() {
                                    acc.in_rp = true;
                                }
                                continue;
                            }
                            _ => {}
                        }
                    }
                    let mut next = st.current.clone();
                    self.apply_tag(&tag, &mut next);
                    let mut next_hidden = st.hidden;
                    if let Tag::Span(attr) = &tag
                        && self.is_hidden_attr("span", attr)
                    {
                        next_hidden = true;
                    }
                    st.open.push((
                        name,
                        std::mem::replace(&mut st.current, next),
                        std::mem::replace(&mut st.hidden, next_hidden),
                    ));
                }
                Event::Close(name) => {
                    if !st.hidden && st.ruby.is_some() {
                        weavon_ast::match_name! { name.as_str(),
                            "ruby" => {
                                if let Some(mut acc) = st.ruby.take() {
                                    self.flush_ruby(&mut acc, out)?;
                                }
                                continue;
                            },
                            "rt" => {
                                if let Some(acc) = st.ruby.as_mut() {
                                    acc.in_rt = false;
                                    if !acc.base.is_empty() {
                                        self.flush_ruby(acc, out)?;
                                    }
                                }
                                continue;
                            },
                            "rp" => {
                                if let Some(acc) = st.ruby.as_mut() {
                                    acc.in_rp = false;
                                }
                                continue;
                            },
                            "rb" => continue,
                            _ => {}
                        }
                    }
                    if let Some(position) = st.open.iter().rposition(|(tag, _, _)| *tag == name)
                        && let Some((_, saved_style, saved_hidden)) = st.open.get(position)
                    {
                        st.current = saved_style.clone();
                        st.hidden = *saved_hidden;
                        st.open.truncate(position);
                    }
                }
                Event::Break => {
                    if !st.hidden && st.ruby.is_none() {
                        out.push(Piece::Break);
                    }
                }
                Event::Text(text) => {
                    if !st.hidden {
                        if let Some(acc) = st.ruby.as_mut() {
                            if !acc.in_rp {
                                if acc.in_rt {
                                    acc.annotation.push_str(&text);
                                } else {
                                    if acc.base.is_empty() {
                                        acc.base_style = st.current.clone();
                                    }
                                    acc.base.push_str(&text);
                                }
                            }
                        } else {
                            self.words(out, &text, &st.current)?;
                        }
                    }
                }
                Event::Ignored(name) if !measure => {
                    self.html_ignored.push(name);
                }
                Event::Ignored(_) => {}
            }
        }
        Ok(())
    }

    /// Gives each run of CJK text in `pieces` one CJK face (see
    /// [`Fonts::cjk_run_font`]). A letter of a different script, such as a
    /// Latin word, ends a run.
    pub(super) fn cjk_run_faces(&mut self, pieces: &mut [Piece]) -> Result<()> {
        if !self.ts.fonts.cjk_runs() {
            return Ok(());
        }
        let mut run: Vec<usize> = Vec::new();
        for index in 0..=pieces.len() {
            let (ends_run, has_cjk) = match pieces.get(index) {
                Some(Piece::Text(text, _)) => (
                    text.chars()
                        .any(|c| cjk::classify_char(c) == cjk::CjkClass::Alpha),
                    cjk::has_cjk(text),
                ),
                Some(_) => (false, false),
                None => (true, false),
            };
            if ends_run {
                self.cjk_run_face(pieces, &run)?;
                run.clear();
            }
            if has_cjk {
                run.push(index);
            }
        }
        Ok(())
    }

    /// Gives the text pieces `run` of each font family one CJK face.
    pub(super) fn cjk_run_face(&mut self, pieces: &mut [Piece], run: &[usize]) -> Result<()> {
        let mut families: Vec<(Font, String)> = Vec::new();
        for &index in run {
            let Some(Piece::Text(text, id)) = pieces.get(index) else {
                continue;
            };
            let font = self.ts.style(*id).font();
            match families.iter_mut().find(|(f, _)| *f == font) {
                Some((_, all)) => all.push_str(text),
                None => families.push((font, text.clone())),
            }
        }
        for (font, text) in families {
            let cjk = self.ts.fonts.cjk_run_font(font, &text).cjk();
            if cjk == 0 {
                continue;
            }
            for &index in run {
                let Some(Piece::Text(_, id)) = pieces.get_mut(index) else {
                    continue;
                };
                let mut style = self.ts.style(*id).clone();
                if style.font() != font {
                    continue;
                }
                style.cjk = cjk;
                *id = self.ts.intern(&style)?;
            }
        }
        Ok(())
    }

    pub(super) fn inline(
        &mut self,
        inline: &'d Inline,
        style: &RunStyle,
        depth: usize,
        out: &mut Vec<Piece>,
        measure: bool,
    ) -> Result<()> {
        let mut inner = style.clone();
        match inline {
            Inline::Str(text) => self.words(out, text, style)?,
            Inline::Space | Inline::SoftBreak => out.push(Piece::Space(self.ts.intern(style)?)),
            Inline::LineBreak => out.push(Piece::Break),
            Inline::Emph(children) => {
                inner.italic = !inner.italic;
                self.inline_pieces(children, &inner, depth + 1, out, measure)?;
            }
            Inline::Strong(children) => {
                inner.bold = true;
                self.inline_pieces(children, &inner, depth + 1, out, measure)?;
            }
            Inline::Underline(children) => {
                inner.underline = true;
                self.inline_pieces(children, &inner, depth + 1, out, measure)?;
            }
            Inline::Strikeout(children) => {
                inner.strike = true;
                self.inline_pieces(children, &inner, depth + 1, out, measure)?;
            }
            Inline::Superscript(children) => {
                inner.rise += 0.33 * inner.scale;
                inner.scale *= 0.7;
                self.inline_pieces(children, &inner, depth + 1, out, measure)?;
            }
            Inline::Subscript(children) => {
                inner.rise -= 0.15 * inner.scale;
                inner.scale *= 0.7;
                self.inline_pieces(children, &inner, depth + 1, out, measure)?;
            }
            Inline::SmallCaps(children) => {
                inner.caps = true;
                self.inline_pieces(children, &inner, depth + 1, out, measure)?;
            }
            Inline::Quoted(kind, children) => {
                let (open, close) = match kind {
                    QuoteType::SingleQuote => ("\u{2018}", "\u{2019}"),
                    QuoteType::DoubleQuote => ("\u{201C}", "\u{201D}"),
                };
                self.words(out, open, style)?;
                self.inline_pieces(children, style, depth + 1, out, measure)?;
                self.words(out, close, style)?;
            }
            Inline::Cite(b) => {
                let (_, children) = &**b;
                self.inline_pieces(children, style, depth + 1, out, measure)?
            }
            Inline::Code(b) => {
                let (attr, text) = &**b;
                let rule = self.resolve_element_box_rule("code", attr);
                if rule.display == Some(Display::None) {
                    return Ok(());
                }
                inner.mono = true;
                inner.bg = Some(PILL);
                // The engine style above is the default; an author rule on
                // `code` (element, class or inline style) wins.
                if let Some(size) = rule.font_size {
                    let parent = inner.size * inner.scale;
                    let resolved = size.resolve(parent);
                    if inner.size > 0.0 {
                        inner.scale = (resolved / inner.size).max(0.01);
                    }
                } else {
                    inner.scale *= 0.92;
                }
                if let Some(bold) = rule.bold {
                    inner.bold = bold;
                }
                if let Some(italic) = rule.italic {
                    inner.italic = italic;
                }
                inner.underline |= rule.underline;
                inner.strike |= rule.strike;
                if let Some(color) = rule.color {
                    inner.color = color;
                }
                if let Some(fill) = rule.fill {
                    inner.bg = fill;
                }
                if let Some(family) = &rule.family {
                    inner.set_family(self.ts.fonts_mut(), family);
                }
                let border = rule.resolved_border(CODE_BORDER);
                if rule.pad_x.is_some()
                    || rule.pad_y.is_some()
                    || border.is_some()
                    || rule.border_radius.is_some()
                {
                    inner.code_box = Some(CodeBox {
                        pad_x: rule.pad_x.unwrap_or(1.5),
                        pad_y: rule.pad_y.unwrap_or(0.0),
                        border,
                        radius: rule.border_radius.unwrap_or(0.0),
                    });
                }
                self.words(out, text, &inner)?;
            }
            Inline::Math(kind, text) => {
                let display = *kind == MathType::DisplayMath;
                if display {
                    out.push(Piece::Break);
                }
                match self.formula(text, display, &inner, measure, node_key(inline))? {
                    Some(piece) => out.push(Piece::Math(piece)),
                    None => {
                        inner.italic = true;
                        self.words(out, &tex_to_text(text), &inner)?;
                    }
                }
                if display {
                    out.push(Piece::Break);
                }
            }
            Inline::RawInline(b) => {
                let (format, text) = &**b;
                if !measure && inline_html::is_html(&format.0) {
                    for name in inline_html::tag_names(text) {
                        self.html_ignored.push(name);
                    }
                } else if latex_boundary::is_latex(&format.0) {
                    self.raw_latex_inline(text, style, out, measure)?;
                }
            }
            Inline::Link(b) => {
                self.inline_link(b, style, depth, out, measure)?;
            }
            Inline::Image(b) => {
                let (attr, alt, target) = &**b;
                if self.is_hidden_attr("img", attr) {
                    return Ok(());
                }
                let alt = image_alt(alt, &target.title);
                if let Some(piece) = self.image_piece(attr, &alt, &target.url, style)? {
                    out.push(Piece::Image(piece));
                } else {
                    inner.color = MUTED;
                    inner.italic = true;
                    let label = if alt.is_empty() {
                        "[image]".to_owned()
                    } else {
                        cat3("[", &alt, "]")
                    };
                    self.words(out, &label, &inner)?;
                }
            }
            Inline::Note(_) if measure => {
                inner.scale *= 0.7;
                self.words(out, "9", &inner)?;
            }
            Inline::Note(blocks) => {
                self.notes.push(blocks);
                let number = self.notes.len();
                inner.link = Some(self.links.len());
                self.links.push(LinkInfo {
                    target: LinkTarget::Note(number - 1),
                    text: cat_u("Note ", number as u64, ""),
                });
                inner.color = LINK;
                inner.rise += 0.33 * inner.scale;
                inner.scale *= 0.7;
                inner.underline = false;
                inner.strike = false;
                out.push(Piece::Text(number.to_string(), self.ts.intern(&inner)?));
            }
            Inline::Span(b) => {
                self.inline_span(b, style, depth, out, measure)?;
            }
        }
        Ok(())
    }

    fn inline_link(
        &mut self,
        b: &'d (Attr, Vec<Inline>, Target),
        style: &RunStyle,
        depth: usize,
        out: &mut Vec<Piece>,
        measure: bool,
    ) -> Result<()> {
        let mut inner = style.clone();
        let (link_attr, children, target) = b;
        if self.is_hidden_attr("a", link_attr) {
            return Ok(());
        }
        let parsed_target = link_target(&target.url);
        let anchor_id = match &parsed_target {
            Some(LinkTarget::Anchor(id)) => Some(id.clone()),
            _ => None,
        };
        let link_idx = if let Some(parsed) = parsed_target.filter(|_| !measure) {
            let idx = self.links.len();
            inner.link = Some(idx);
            inner.color = LINK;
            let text = stringify(children);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            self.links.push(LinkInfo {
                target: parsed,
                text,
            });
            Some(idx)
        } else {
            None
        };
        let before_text = self.emit_link_pseudo(
            LinkPseudoPos::Before,
            link_attr,
            anchor_id.as_deref(),
            &inner,
            out,
            !measure,
        )?;
        self.inline_pieces(children, &inner, depth + 1, out, measure)?;
        self.pending_leader = None;
        let after_text = self.emit_link_pseudo(
            LinkPseudoPos::After,
            link_attr,
            anchor_id.as_deref(),
            &inner,
            out,
            !measure,
        )?;
        // A `leader()` at the start of `::after` marks the trailing page
        // number text as a table of contents page number.
        if let Some(Piece::Text(text, style)) = out.last_mut()
            && let Some(leader) = self.pending_leader.take()
            && !text.is_empty()
        {
            let page = Piece::TocPage(std::mem::take(text), *style, leader);
            out.pop();
            out.push(page);
        }
        if let Some(idx) = link_idx
            && let Some(link_info) = self.links.get_mut(idx)
            && link_info.text.is_empty()
        {
            let generated = cat3(&before_text, " ", &after_text);
            let generated = generated.split_whitespace().collect::<Vec<_>>().join(" ");
            if !generated.is_empty() {
                link_info.text = generated;
            } else if !target.title.trim().is_empty() {
                link_info.text = target
                    .title
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
            } else if !target.url.trim().is_empty() {
                link_info.text = target.url.trim().to_owned();
            }
        }
        Ok(())
    }

    fn inline_span(
        &mut self,
        b: &'d (Attr, Vec<Inline>),
        style: &RunStyle,
        depth: usize,
        out: &mut Vec<Piece>,
        measure: bool,
    ) -> Result<()> {
        let mut inner = style.clone();
        let (attr, children) = b;
        if self.is_hidden_attr("span", attr) {
            return Ok(());
        }
        if !measure && !attr.id.is_empty() {
            out.push(Piece::Anchor(attr.id.to_string()));
        }
        self.apply_classes(attr, &mut inner);
        let span_dir = attr_direction(attr);
        if let Some(dir) = span_dir {
            let iso = match dir {
                Direction::Rtl => "\u{2067}",
                Direction::Ltr => "\u{2066}",
            };
            out.push(Piece::Text(iso.to_owned(), self.ts.intern(&inner)?));
        }
        self.inline_pieces(children, &inner, depth + 1, out, measure)?;
        if span_dir.is_some() {
            out.push(Piece::Text("\u{2069}".to_owned(), self.ts.intern(&inner)?));
        }
        Ok(())
    }

    /// Loads an image and returns it at the size that its attributes ask
    /// for. Returns `None` when the PDF must show the alt text.
    pub(super) fn image_piece(
        &mut self,
        attr: &Attr,
        alt: &str,
        url: &str,
        style: &RunStyle,
    ) -> Result<Option<ImagePiece>> {
        let Some(index) = self.images.load(self.ctx, url)? else {
            return Ok(None);
        };
        let (_, content_w) = self.content_box();
        let content_h = self.top() - self.bottom();
        let image = self.images.get(index);
        let natural = image.natural;
        let (width, height) = requested_size(attr, natural, (content_w, content_h));
        let align = self.image_align(attr);
        let alt = if self.s.html.is_decorative(attr) {
            ImageAlt::Decorative
        } else {
            ImageAlt::Text(alt.to_owned())
        };
        Ok(Some(ImagePiece {
            index,
            width,
            height,
            alt,
            style: self.ts.intern(style)?,
            size: style.font_size(),
            align,
            baseline: image.baseline.map(|b| b * height / natural.1.max(0.01)),
        }))
    }

    pub(super) fn image_align(&self, attr: &Attr) -> Option<VerticalAlign> {
        let mut align = None;
        for (key, value) in &attr.attributes {
            if key.eq_ignore_ascii_case("style") {
                let decls = css::declarations(value);
                let mut rule = BoxRule::default();
                css::parse_box_declarations(&decls, &mut rule);
                align = rule.vertical_align.or(align);
            }
        }
        align.or_else(|| self.resolve_element_box_rule("img", attr).vertical_align)
    }
}

struct RubyAccum {
    base: String,
    annotation: String,
    base_style: RunStyle,
    in_rt: bool,
    in_rp: bool,
}

struct InlineState {
    current: RunStyle,
    hidden: bool,
    /// The styles and hidden state before each open HTML tag of this list.
    open: Vec<(String, RunStyle, bool)>,
    ruby: Option<RubyAccum>,
}
