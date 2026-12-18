use super::*;
use weavon_core::shared::text_from;

impl<'a> Parser<'a> {
    /// Fast path for `<tag>text</tag>` avoiding `nested`/`ends`/`inline` loop
    /// overhead and direct-splitting plain text with zero pool-copy overhead.
    pub(super) fn inlines_in_trimmed_exact(&mut self, tag: &str) -> Parse<Vec<Inline>> {
        if self.depth < self.max_depth
            && let Some(&t1) = self.tokens.tokens.get(self.pos + 1)
            && t1.kind() == CompactKind::Text
            && let Some(&t2) = self.tokens.tokens.get(self.pos + 2)
            && t2.kind() == CompactKind::Close
            && self.tokens.resolve(self.input, t2.text) == tag
        {
            self.step()?;
            let text_pos = self.pos + 1;
            self.furthest_failure = self.furthest_failure.max(text_pos);
            self.ended_at_eof = false;
            self.pos += 3;
            let text = self.tokens.resolve(self.input, t1.text);
            if let Some((_, items, _)) = plain_words_trimmed_edges(text, self.mode, self.extensions)
            {
                return Ok(items);
            }
            let mut content = self.take_inlines();
            self.text(text, &mut content);
            return Ok(self.finish_inlines_trimmed(content));
        }
        let content = self.inlines_in(tag)?;
        Ok(self.finish_inlines_trimmed(content))
    }

    /// Reads the inline content of an element whose open tag is the current token.
    pub(super) fn inlines_in(&mut self, tag: &str) -> Parse<Inlines> {
        self.nested(|parser| {
            parser.pos += 1;
            let mut content = parser.take_inlines();
            loop {
                if let Some(&tok) = parser.tokens.tokens.get(parser.pos)
                    && tok.kind() == CompactKind::Text
                {
                    parser.ended_at_eof = false;
                    if let Err(stop) = parser.step() {
                        parser.recycle_inlines(content);
                        return Err(stop);
                    }
                    parser.furthest_failure = parser.furthest_failure.max(parser.pos);
                    parser.pos += 1;
                    let text = parser.tokens.resolve(parser.input, tok.text);
                    parser.text(text, &mut content);
                    continue;
                }
                if parser.ends(tag) {
                    break;
                }
                if let Err(stop) = parser.inline(&mut content) {
                    parser.recycle_inlines(content);
                    return Err(stop);
                }
            }
            Ok(content)
        })
    }

    pub(super) fn inline(&mut self, out: &mut Inlines) -> Parse<()> {
        self.step()?;
        let Some(kind) = self.peek() else {
            return Err(Stop::Fail);
        };
        self.furthest_failure = self.furthest_failure.max(self.pos);
        match kind {
            CompactTokenView::Text(text) => {
                self.pos += 1;
                self.text(text, out);
                Ok(())
            }
            CompactTokenView::Comment(_) => {
                self.raw_inline(out);
                Ok(())
            }
            CompactTokenView::Close(name) => {
                if !self.raw_inline_allowed(name) {
                    return Err(Stop::Fail);
                }
                self.raw_inline(out);
                Ok(())
            }
            CompactTokenView::Open(name, attr_range) => {
                let flag = if self.in_plain {
                    FAILED_IN_PLAIN
                } else {
                    FAILED_IN_PARA
                };
                let (start, before) = (self.pos, out.0.len());
                self.try_rule(flag, |parser| parser.inline_element(name, attr_range, out))?;
                if self.spans.is_some()
                    && out.0.len() == before + 1
                    && let Some(inline) = out.0.last()
                    && !matches!(inline, Inline::Str(_) | Inline::Space | Inline::SoftBreak)
                {
                    let kind = weavon_core::NodeKind::of_inline(inline);
                    self.record_span(Some(kind), start);
                }
                Ok(())
            }
        }
    }

    pub(super) fn text(&self, text: &str, out: &mut Inlines) {
        quoted_text_inlines(text, self.mode, self.extensions, self.quote_context, out);
    }

    fn raw_inline_allowed(&self, name: &str) -> bool {
        if self.in_plain {
            !is_block_name(name) && !is_either_name(name)
        } else {
            // An XML declaration is a processing instruction here, and the
            // close tag of a `style` or `script` element is raw HTML.
            !is_block_name(name) || weavon_ast::is_name!(name, "?xml" | "style" | "script")
        }
    }

    /// Consumes one tag or comment as unknown markup inside inline content.
    pub(super) fn raw_inline(&mut self, out: &mut Inlines) {
        if let Some(raw) = self.skip_raw(self.pos + 1) {
            out.push(Inline::raw_inline(Format::new("html"), raw));
        }
    }

    pub(super) fn is_math_script(&self) -> bool {
        match self.peek() {
            Some(CompactTokenView::Open("script", attr_range)) => self
                .raw_attr(attr_range, "type")
                .is_some_and(|kind| kind.starts_with("math/tex")),
            _ => false,
        }
    }

    fn inline_element(
        &mut self,
        name: &'a str,
        attr_range: AttrRange,
        out: &mut Inlines,
    ) -> Parse<()> {
        match name {
            "br" => {
                self.pos += 1;
                self.skip_close("br");
                out.push(Inline::LineBreak);
                Ok(())
            }
            "em" | "i" => self.wrapped(name, out, Inline::Emph),
            "strong" | "b" => self.wrapped(name, out, Inline::Strong),
            "u" | "ins" => self.wrapped(name, out, Inline::Underline),
            "s" | "strike" | "del" => self.wrapped(name, out, Inline::Strikeout),
            "sub" => self.wrapped(name, out, Inline::Subscript),
            "sup" => self.wrapped(name, out, Inline::Superscript),
            "small" => {
                let attr = Attr::new("", vec![text_from(name)], Vec::new());
                self.wrapped(name, out, |content| Inline::span(attr, content))
            }
            "mark" | "kbd" | "dfn" | "abbr" => {
                let mut attr = to_attr(&self.clean_attrs(attr_range));
                attr.classes.insert(0, text_from(name));
                let content = self.inlines_or_stop(name)?;
                let exact = self.finish_inlines(content);
                out.push(Inline::span(attr, exact));
                Ok(())
            }
            "bdo" => {
                let direction = attribute(&self.clean_attrs(attr_range), "dir").map(Text::new);
                let mut content = self.inlines_in(name)?;
                match direction {
                    Some(direction) => {
                        let pair = (text_from("dir"), direction);
                        let attr = Attr::new("", Vec::new(), vec![pair]);
                        let exact = self.finish_inlines(content);
                        out.push(Inline::span(attr, exact));
                    }
                    None => {
                        out.append_from(&mut content);
                        self.recycle_inlines(content);
                    }
                }
                Ok(())
            }
            "q" => self.quoted(attr_range, out),
            "a" => self.link(attr_range, out),
            "img" => self.image(attr_range, out),
            "code" | "tt" | "samp" | "var" => self.code(name, attr_range, out),
            "span" => self.span(attr_range, out),
            "svg" if self.has(Extension::RawHtml) => Err(Stop::Fail),
            "svg" => self.svg(attr_range, out),
            "script" => self.script_math(attr_range, out),
            "input"
                if self
                    .raw_attr(attr_range, "type")
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox")) =>
            {
                self.checkbox(attr_range, out)
            }
            "style" | "math" => {
                let close = if name == "math" {
                    self.next_close("math")
                } else {
                    self.next_close("style")
                };
                let Some(close) = close else {
                    return Err(if name == "math" {
                        self.fail_at_end()
                    } else {
                        Stop::Fail
                    });
                };
                let end = close + 1;
                if name == "math"
                    && let Some(math) = self
                        .math(attr_range, end)
                        .or_else(|| self.long_division_fallback(attr_range, end))
                {
                    self.pos = end;
                    out.push(math);
                    return Ok(());
                }
                if let Some(raw) = self.skip_raw(end) {
                    out.push(Inline::raw_inline(Format::new("html"), raw));
                }
                Ok(())
            }
            _ if self.raw_inline_allowed(name) => {
                self.raw_inline(out);
                Ok(())
            }
            _ => Err(Stop::Fail),
        }
    }

    /// Uses the TeX annotation when present. Otherwise converts the MathML.
    fn math(&self, attr_range: AttrRange, end: usize) -> Option<Inline> {
        let tex = self.tex_annotation(end).or_else(|| {
            let first = self.tokens.tokens.get(self.pos)?.start_byte();
            let last = self.tokens.tokens.get(end.checked_sub(1)?)?.end_byte();
            let source = self.input.get(first..last)?;
            let options = XmlOptions {
                html_entities: true,
                ..XmlOptions::default()
            };
            let doc = self.xml_budget.parse(source, options).ok()?;
            mathml_to_tex(&doc.root, self.xml_budget.limits.max_depth).map(|s| text_from(&s))
        })?;
        let kind = if self.raw_attr(attr_range, "display") == Some("block") {
            MathType::DisplayMath
        } else {
            MathType::InlineMath
        };
        Some(Inline::Math(kind, tex))
    }

    /// Keeps the text of unsupported MathML stacks and long division.
    fn long_division_fallback(&self, attr_range: AttrRange, end: usize) -> Option<Inline> {
        let tokens = self.tokens.tokens.get(self.pos + 1..end)?;
        if !tokens.iter().any(|token| {
            token.kind() == CompactKind::Open
                && matches!(
                    self.tokens.resolve(self.input, token.text),
                    "mlongdiv" | "mstack"
                )
        }) {
            return None;
        }
        let mut content = Inlines::new();
        for token in tokens {
            if token.kind() == CompactKind::Text {
                self.text(self.tokens.resolve(self.input, token.text), &mut content);
            }
        }
        let owned_attrs = self
            .raw_attrs_iter(attr_range)
            .map(|(k, v)| (text_from(k), text_from(v)))
            .collect();
        Some(Inline::span(
            Attr::new("", vec![Text::new("math")], owned_attrs),
            content.into_exact(),
        ))
    }

    /// The TeX of the first `annotation` with the encoding
    /// `application/x-tex` in the `math` element from the current token to
    /// `end`.
    fn tex_annotation(&self, end: usize) -> Option<Text> {
        let tokens = self.tokens.tokens.get(self.pos + 1..end)?;
        let start = tokens.iter().position(|token| {
            token.kind() == CompactKind::Open
                && self.tokens.resolve(self.input, token.text) == "annotation"
                && self.raw_attr(token.attr_range(), "encoding") == Some("application/x-tex")
        })?;
        let mut tex = Text::default();
        for token in tokens.get(start + 1..).unwrap_or_default() {
            match token.kind() {
                CompactKind::Close
                    if self.tokens.resolve(self.input, token.text) == "annotation" =>
                {
                    break;
                }
                CompactKind::Text => tex.push_str(self.tokens.resolve(self.input, token.text)),
                _ => {}
            }
        }
        Some(tex)
    }

    /// Reads the inline content of an element that Pandoc does not read a
    /// second way: when the content does not fit, the conversion stops.
    fn inlines_or_stop(&mut self, tag: &str) -> Parse<Inlines> {
        self.furthest_failure = self.pos;
        match self.inlines_in(tag) {
            Err(Stop::Fail) => Err(self.stop_at(self.furthest_failure)),
            result => result,
        }
    }

    /// Stops the conversion at a token. A paragraph, a heading or a term
    /// fails instead, and the reader reads its text again as plain inlines.
    fn stop_at(&self, index: usize) -> Stop {
        if self.in_plain {
            Stop::Fatal(index)
        } else {
            Stop::Fail
        }
    }

    fn wrapped(
        &mut self,
        tag: &str,
        out: &mut Inlines,
        wrap: impl FnOnce(Vec<Inline>) -> Inline,
    ) -> Parse<()> {
        if self.depth < self.max_depth
            && let Some(&t1) = self.tokens.tokens.get(self.pos + 1)
            && t1.kind() == CompactKind::Text
            && let Some(&t2) = self.tokens.tokens.get(self.pos + 2)
            && t2.kind() == CompactKind::Close
            && self.tokens.resolve(self.input, t2.text) == tag
        {
            self.step()?;
            self.furthest_failure = self.furthest_failure.max(self.pos + 1);
            self.ended_at_eof = false;
            self.pos += 3;
            let text = self.tokens.resolve(self.input, t1.text);
            if let Some((left, items, right)) =
                plain_words_trimmed_edges(text, self.mode, self.extensions)
            {
                if let Some(left) = left {
                    out.push(left);
                }
                out.push(wrap(items));
                if let Some(right) = right {
                    out.push(right);
                }
                return Ok(());
            }
            let mut content = self.take_inlines();
            self.text(text, &mut content);
            self.push_wrapped(content, out, wrap);
            return Ok(());
        }
        let content = self.inlines_in(tag)?;
        self.push_wrapped(content, out, wrap);
        Ok(())
    }

    fn quoted(&mut self, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        let kind = if self.quote_context == Some(QuoteType::DoubleQuote) {
            QuoteType::SingleQuote
        } else {
            QuoteType::DoubleQuote
        };
        let was = self.quote_context.replace(kind);
        let content = self.inlines_or_stop("q");
        self.quote_context = was;
        let content = content?;
        if self.ended_at_eof {
            self.recycle_inlines(content);
            return Err(self.stop_at(self.tokens.tokens.len()));
        }
        let clean = self.clean_attrs(attr_range);
        self.push_wrapped(content, out, |content| {
            let content = match attribute(&clean, "cite") {
                Some(_) => vec![Inline::span(to_attr(&clean), content)],
                None => content,
            };
            Inline::Quoted(kind, content)
        });
        Ok(())
    }

    fn url(&self, url: &str) -> Text {
        let resolved = self
            .base
            .as_ref()
            .and_then(|base| resolve_against(&base.parts(), url));
        escape_uri(resolved.as_deref().unwrap_or(url))
    }

    fn link(&mut self, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        let clean = self.clean_attrs(attr_range);
        let start = self.pos;
        let mut role = None;
        let mut epub_type = None;
        let mut type_attr = None;
        let mut href = None;
        let mut title = None;
        let mut name_attr = None;
        let mut has_other_attrs = false;
        for &(k, v) in clean.as_slice() {
            weavon_ast::match_name! { k,
                "role" => {
                    role = Some(v);
                    has_other_attrs = true;
                },
                "epub:type" => {
                    epub_type = Some(v);
                    has_other_attrs = true;
                },
                "type" => {
                    type_attr = Some(v);
                    has_other_attrs = true;
                },
                "href" => href = Some(v),
                "title" => title = Some(v),
                "name" => name_attr = Some(v),
                _ => has_other_attrs = true,
            }
        }
        let is_note_reference = role == Some("doc-noteref")
            || (self.has(Extension::EpubHtmlExts)
                && (epub_type == Some("noteref") || type_attr == Some("noteref")));
        let note_id = href.and_then(|h| h.strip_prefix('#'));
        if let (true, Some(id)) = (is_note_reference, note_id) {
            self.pos = self.element_end("a");
            use std::fmt::Write as _;
            let mut reference = Text::default();
            let _ = write!(reference, "{id}\u{0}{start}");
            self.note_refs += 1;
            if let Some(cnt) = self.note_ref_counts.get_mut(id) {
                *cnt = cnt.saturating_add(1);
            } else {
                self.note_ref_counts.insert(text_from(id), 1);
            }
            out.push(Inline::raw_inline(Format::new(NOTE_REF_FORMAT), reference));
            return Ok(());
        }
        if role == Some("doc-backlink") {
            self.pos = self.element_end("a");
            return Ok(());
        }
        let build_attr = || {
            let mut attr = if has_other_attrs {
                to_attr_excluding(&clean, &["name", "title", "href"])
            } else {
                Attr::default()
            };
            if attr.id.is_empty()
                && let Some(n) = name_attr
            {
                attr.id = text_from(n);
            }
            attr
        };
        if self.depth < self.max_depth
            && let Some(&t1) = self.tokens.tokens.get(self.pos + 1)
            && t1.kind() == CompactKind::Text
            && let Some(&t2) = self.tokens.tokens.get(self.pos + 2)
            && t2.kind() == CompactKind::Close
            && self.tokens.resolve(self.input, t2.text) == "a"
        {
            self.step()?;
            self.furthest_failure = self.furthest_failure.max(self.pos + 1);
            self.ended_at_eof = false;
            self.pos += 3;
            let text = self.tokens.resolve(self.input, t1.text);
            if let Some((left, items, right)) =
                plain_words_trimmed_edges(text, self.mode, self.extensions)
            {
                let attr = build_attr();
                if let Some(left) = left {
                    out.push(left);
                }
                if let Some(href) = href {
                    let target = Target::new(self.url(href), title.unwrap_or_default());
                    out.push(Inline::link(attr, items, target));
                } else {
                    out.push(Inline::span(attr, items));
                }
                if let Some(right) = right {
                    out.push(right);
                }
                return Ok(());
            }
            self.pos -= 3;
        }
        let content = self.inlines_in("a")?;
        if self.ended_at_eof {
            self.recycle_inlines(content);
            return Err(self.fail_at_end());
        }
        let attr = build_attr();
        let Some(href) = href else {
            self.push_wrapped(content, out, |content| Inline::span(attr, content));
            return Ok(());
        };
        let target = Target::new(self.url(href), title.unwrap_or_default());
        self.push_wrapped(content, out, |content| Inline::link(attr, content, target));
        Ok(())
    }

    fn image(&mut self, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        let clean = self.clean_attrs(attr_range);
        let Some(source) = attribute(&clean, "src") else {
            return Err(Stop::Fail);
        };
        self.pos += 1;
        self.skip_close("img");
        let mut alt = self.take_inlines();
        let alt_text = attribute(&clean, "alt").unwrap_or_default();
        text_inlines(alt_text, TextMode::Attribute, Extensions::empty(), &mut alt);
        let target = Target::new(
            self.url(source),
            attribute(&clean, "title").unwrap_or_default(),
        );
        let attr = to_attr_excluding(&clean, &["src", "alt", "title"]);
        let exact = self.finish_inlines(alt);
        out.push(Inline::image(attr, exact, target));
        Ok(())
    }

    fn code(&mut self, name: &str, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        if self.code_depth == 0
            && name == "code"
            && attr_range.is_empty()
            && self.depth < self.max_depth
            && let Some(&t1) = self.tokens.tokens.get(self.pos + 1)
            && t1.kind() == CompactKind::Text
            && let Some(&t2) = self.tokens.tokens.get(self.pos + 2)
            && t2.kind() == CompactKind::Close
            && self.tokens.resolve(self.input, t2.text) == "code"
        {
            let text = self.tokens.resolve(self.input, t1.text);
            if !text.is_empty()
                && !self.has(Extension::Smart)
                && !self.has(Extension::TexMathDollars)
                && !self.has(Extension::TexMathSingleBackslash)
                && !self.has(Extension::TexMathDoubleBackslash)
                && !self.has(Extension::RawTex)
                && self.mode != TextMode::Pre
                && text.bytes().all(|b| (b as i8) > 0x20)
            {
                self.step()?;
                self.furthest_failure = self.furthest_failure.max(self.pos + 1);
                self.ended_at_eof = false;
                self.pos += 3;
                #[cfg(test)]
                CODIFY_VISITS.with(|visits| visits.set(visits.get() + 1));
                out.push(Inline::code(Attr::default(), text_from(text)));
                return Ok(());
            }
        }
        let mut attr = to_attr(&self.clean_attrs(attr_range));
        match name {
            "samp" => attr.classes.insert(0, "sample".into()),
            "var" => attr.classes.insert(0, "variable".into()),
            _ => {}
        }
        self.code_depth += 1;
        let content = self.inlines_in(name);
        self.code_depth -= 1;
        let mut content = content?;
        if self.ended_at_eof {
            self.recycle_inlines(content);
            return Err(self.fail_at_end());
        }
        if content.is_empty() {
            self.recycle_inlines(content);
            return Ok(());
        }
        if self.code_depth > 0 {
            // The outermost code element converts this content in the same
            // walk as its own. A conversion here would make that walk visit
            // this content again, and nested code elements quadratic.
            let exact = self.finish_inlines(content);
            out.push(Inline::cite(Vec::new(), vec![Inline::span(attr, exact)]));
        } else if content.0.len() == 1 && matches!(content.0.first(), Some(Inline::Str(_))) {
            #[cfg(test)]
            CODIFY_VISITS.with(|visits| visits.set(visits.get() + 1));
            if let Some(Inline::Str(text)) = content.0.pop()
                && !text.is_empty()
            {
                out.push(Inline::code(attr, text));
            }
            self.recycle_inlines(content);
        } else {
            codify_into(&attr, content.0.drain(..), out);
            self.recycle_inlines(content);
        }
        Ok(())
    }

    fn span(&mut self, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        let clean = self.clean_attrs(attr_range);
        let attr = to_attr(&clean);
        let helper = MathHelper::of(&attr.classes);
        if helper.is_some() || !self.has(Extension::NativeSpans) {
            if helper.is_none() && self.has(Extension::RawHtml) {
                self.raw_inline(out);
                return Ok(());
            }
            let mut content = self.inlines_in("span")?;
            if helper != Some(MathHelper::Dropped) {
                out.append_from(&mut content);
            }
            self.recycle_inlines(content);
            return Ok(());
        }
        let small_caps = attr.classes.iter().any(|class| class == "smallcaps")
            || attribute(&clean, "style")
                .and_then(|style| style_property(style, "font-variant"))
                .is_some_and(|value| value.eq_ignore_ascii_case("small-caps"));
        if self.depth < self.max_depth
            && let Some(&t1) = self.tokens.tokens.get(self.pos + 1)
            && t1.kind() == CompactKind::Text
            && let Some(&t2) = self.tokens.tokens.get(self.pos + 2)
            && t2.kind() == CompactKind::Close
            && self.tokens.resolve(self.input, t2.text) == "span"
        {
            let text = self.tokens.resolve(self.input, t1.text);
            if let Some((left, mut items, right)) =
                plain_words_trimmed_edges(text, self.mode, self.extensions)
            {
                self.step()?;
                self.furthest_failure = self.furthest_failure.max(self.pos + 1);
                self.ended_at_eof = false;
                self.pos += 3;
                if let Some(l) = left {
                    if items.is_empty() {
                        items.push(l);
                    } else {
                        items.insert(0, l);
                        if let Some(r) = right {
                            items.push(r);
                        }
                    }
                } else if let Some(r) = right {
                    items.push(r);
                }
                out.push(if small_caps {
                    Inline::SmallCaps(items)
                } else {
                    Inline::span(attr, items)
                });
                return Ok(());
            }
        }
        let content = self.inlines_in("span")?;
        let exact = self.finish_inlines(content);
        out.push(if small_caps {
            Inline::SmallCaps(exact)
        } else {
            Inline::span(attr, exact)
        });
        Ok(())
    }

    /// An inline `svg` element is an image with the element as a data URI,
    /// rendered as `tagsoup` does. It uses a single tag for certain empty
    /// elements and escapes text outside `style` and `script`. The image
    /// has the identifier and the classes of the SVG element.
    fn svg(&mut self, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        let full = to_attr(&self.clean_attrs(attr_range));
        let fixed_width = full
            .classes
            .iter()
            .any(|class| weavon_ast::is_name!(class.as_str(), "fa-fw" | "fa-w-14" | "fa-w-16"));
        let width = if fixed_width {
            vec![(Text::new("width"), Text::new("1em"))]
        } else {
            Vec::new()
        };
        let attr = Attr::new(full.id, full.classes, width);
        let end = self.element_end("svg");
        let mut raw = String::new();
        let mut index = self.pos;
        while let Some(view) = self.view_at(index).filter(|_| index < end) {
            let next = if index + 1 < end {
                self.view_at(index + 1)
            } else {
                None
            };
            let previous = index.checked_sub(1).and_then(|at| self.view_at(at));
            match (view, next) {
                (CompactTokenView::Open(name, attrs), Some(CompactTokenView::Close(close)))
                    if close == name
                        && weavon_ast::is_name!(
                            name,
                            "br" | "col" | "hr" | "img" | "link" | "meta" | "path" | "rect" | "use"
                        ) =>
                {
                    render_open_compact(name, self.input, self.tokens, attrs, &mut raw);
                    raw.pop();
                    raw.push_str(" />");
                    index += 2;
                    continue;
                }
                (CompactTokenView::Text(text), _)
                    if !matches!(
                        previous,
                        Some(CompactTokenView::Open("style" | "script", _))
                    ) =>
                {
                    escape_into(text, &mut raw);
                }
                _ => self.render(index, &mut raw),
            }
            index += 1;
        }
        let closed = matches!(
            self.view_at(end.wrapping_sub(1)),
            Some(CompactTokenView::Close("svg"))
        );
        if !closed {
            raw.push_str("</svg>");
        }
        self.pos = end;
        let mut url = text_from("data:image/svg+xml;base64,");
        base64_into(raw.as_bytes(), &mut url);
        out.push(Inline::image(attr, Vec::new(), Target::new(url, "")));
        Ok(())
    }

    /// A `script` element with the type `math/tex` is TeX math.
    fn script_math(&mut self, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        if !self.is_math_script() {
            return Err(Stop::Fail);
        }
        let display = self
            .raw_attr(attr_range, "type")
            .is_some_and(|kind| kind.contains("mode=display"));
        let end = self.raw_element_end("script");
        let text = match self.view_at(self.pos + 1) {
            Some(CompactTokenView::Text(text)) if end > self.pos + 1 => text_from(text.trim()),
            _ => Text::default(),
        };
        self.pos = end;
        let kind = if display {
            MathType::DisplayMath
        } else {
            MathType::InlineMath
        };
        out.push(Inline::Math(kind, text));
        Ok(())
    }

    /// A check box inside a list item is a ballot box character and a space.
    fn checkbox(&mut self, attr_range: AttrRange, out: &mut Inlines) -> Parse<()> {
        if !self.in_list_item {
            return Err(Stop::Fail);
        }
        self.pos += 1;
        self.skip_close("input");
        let checked = self.raw_attr(attr_range, "checked").is_some();
        let mark = if checked { "\u{2612}" } else { "\u{2610}" };
        out.push(Inline::Str(weavon_ast::Text::new(mark)));
        out.push(Inline::Space);
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    /// The inlines that `codify` visited on this thread.
    pub(crate) static CODIFY_VISITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Makes the content of a `code` element code: each run of words and spaces
/// is one `Code`, and an element with formatting keeps its place around it.
/// A `Cite` without citations holds a nested code element (see `code`); the
/// reader makes no other `Cite`.
fn codify(attr: &Attr, inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out = Inlines::new();
    codify_into(attr, inlines.into_iter(), &mut out);
    out.into_exact()
}

fn codify_into(attr: &Attr, inlines: impl ExactSizeIterator<Item = Inline>, out: &mut Inlines) {
    #[cfg(test)]
    CODIFY_VISITS.with(|visits| visits.set(visits.get() + inlines.len() as u64));
    let mut run = Text::default();
    let flush = |run: &mut Text, out: &mut Inlines| {
        if !run.is_empty() {
            out.push(Inline::code(attr.clone(), std::mem::take(run)));
        }
    };
    for inline in inlines {
        let inner = match inline {
            Inline::Str(text) => {
                run.push_str(&text);
                continue;
            }
            Inline::Space | Inline::SoftBreak => {
                run.push(' ');
                continue;
            }
            Inline::Quoted(..) => {
                run.push_str(&stringify(std::slice::from_ref(&inline)));
                continue;
            }
            Inline::Emph(content) => Inline::Emph(codify(attr, content)),
            Inline::Strong(content) => Inline::Strong(codify(attr, content)),
            Inline::Underline(content) => Inline::Underline(codify(attr, content)),
            Inline::Strikeout(content) => Inline::Strikeout(codify(attr, content)),
            Inline::Superscript(content) => Inline::Superscript(codify(attr, content)),
            Inline::Subscript(content) => Inline::Subscript(codify(attr, content)),
            Inline::SmallCaps(content) => Inline::SmallCaps(codify(attr, content)),
            Inline::Span(b) => {
                let (span, content) = *b;
                Inline::span(span, codify(attr, content))
            }
            Inline::Link(b) => {
                let (link, content, target) = *b;
                Inline::link(link, codify(attr, content), target)
            }
            Inline::Cite(b) if b.0.is_empty() => {
                let (_citations, mut nested) = *b;
                if let Some(Inline::Span(b)) = nested.pop() {
                    let (inner, content) = *b;
                    flush(&mut run, out);
                    codify_into(&inner, content.into_iter(), out);
                }
                continue;
            }
            other => other,
        };
        flush(&mut run, out);
        out.push(inner);
    }
    flush(&mut run, out);
}

/// What Pandoc keeps of a `span` that KaTeX or MathJax writes next to the
/// math.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MathHelper {
    Dropped,
    Unwrapped,
}

impl MathHelper {
    fn of(classes: &[Text]) -> Option<Self> {
        let dropped = |class: &Text| {
            weavon_ast::is_name!(
                class.as_str(),
                "MathJax_Preview" | "MathJax_CHTML" | "mjx-chtml"
            )
        };
        if matches!(classes, [class] if class == "katex-html") || classes.iter().any(dropped) {
            Some(Self::Dropped)
        } else if classes.iter().any(|class| class == "MJX_Assistive_MathML") {
            Some(Self::Unwrapped)
        } else {
            None
        }
    }
}

/// Writes the standard base64 form of `bytes`.
fn base64_into(bytes: &[u8], out: &mut Text) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let symbol =
        |index: u32| char::from(ALPHABET.get(index as usize & 63).copied().unwrap_or(b'='));
    for chunk in bytes.chunks(3) {
        let byte = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let group = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        out.push(symbol(group >> 18));
        out.push(symbol(group >> 12));
        out.push(if chunk.len() > 1 {
            symbol(group >> 6)
        } else {
            '='
        });
        out.push(if chunk.len() > 2 { symbol(group) } else { '=' });
    }
}

#[test]
fn writes_base64() {
    let mut out = Text::default();
    base64_into(b"<svg></svg>", &mut out);
    assert_eq!(out, "PHN2Zz48L3N2Zz4=");
    out.clear();
    base64_into(b"ab", &mut out);
    assert_eq!(out, "YWI=");
}
