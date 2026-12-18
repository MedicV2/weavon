use super::*;
use weavon_html_core::{FastInlineConfig, fast_plain_inlines_loop};

impl Html<'_> {
    fn fast_plain_inlines(&mut self, inlines: &[Inline], i: &mut usize, wraps: bool, depth: usize) {
        let cfg = FastInlineConfig {
            wraps,
            can_nest: depth + 2 < self.max_depth,
            html5: self.html5(),
            in_link: self.in_link,
            in_cite: self.in_cite,
            plain_fragment_ok: !self.revealjs() && self.options.identifier_prefix.is_empty(),
        };
        while let Some(text) = fast_plain_inlines_loop(&mut self.out, inlines, i, cfg) {
            self.text(text);
            *i += 1;
        }
    }

    pub(crate) fn inlines(&mut self, inlines: &[Inline], depth: usize) -> Result<()> {
        if inlines.is_empty() {
            return Ok(());
        }
        self.enter(depth)?;
        if !self.obfuscating {
            return self.inlines_from(inlines, 0, depth);
        }
        for inline in inlines {
            self.inline(inline, depth)?;
        }
        Ok(())
    }

    pub(crate) fn inlines_from(
        &mut self,
        inlines: &[Inline],
        mut i: usize,
        depth: usize,
    ) -> Result<()> {
        let wraps = self.wraps();
        while i < inlines.len() {
            let start = i;
            let end = if self.cancel.is_some() || self.deadline.is_some() {
                self.check_deadline()?;
                inlines.len().min(i + 256)
            } else {
                inlines.len()
            };
            self.fast_plain_inlines(&inlines[..end], &mut i, wraps, depth);
            if i == start && i < inlines.len() {
                self.inline(&inlines[i], depth)?;
                i += 1;
            }
        }
        Ok(())
    }

    fn wrapped(&mut self, name: &str, inlines: &[Inline], depth: usize) -> Result<()> {
        self.inline_element(name, &[], |w| w.inlines(inlines, depth))
    }

    pub(super) fn inline(&mut self, inline: &Inline, depth: usize) -> Result<()> {
        let depth = self.enter(depth)?;
        match inline {
            Inline::Str(text) => self.text(text),
            Inline::Emph(content) => self.wrapped("em", content, depth)?,
            Inline::Underline(content) => self.wrapped("u", content, depth)?,
            Inline::Strong(content) => self.wrapped("strong", content, depth)?,
            Inline::Strikeout(content) => self.wrapped("del", content, depth)?,
            Inline::Superscript(content) => self.wrapped("sup", content, depth)?,
            Inline::Subscript(content) => self.wrapped("sub", content, depth)?,
            Inline::SmallCaps(content) => {
                self.open_str("span", &[("class", "smallcaps")]);
                self.inlines(content, depth)?;
                self.close("span");
            }
            Inline::Quoted(quote, content) => {
                if self.options.html_q_tags {
                    self.wrote_q_tags = true;
                    self.wrapped("q", content, depth)?;
                } else {
                    let (open, close) = match quote {
                        QuoteType::SingleQuote => ("\u{2018}", "\u{2019}"),
                        QuoteType::DoubleQuote => ("\u{201C}", "\u{201D}"),
                    };
                    let trailing = std::mem::take(&mut self.trailing);
                    self.text(open);
                    self.inlines_with(content, depth, &trailing)?;
                    self.text(close);
                }
            }
            Inline::Cite(b) => {
                let (citations, content) = &**b;
                let outer = std::mem::replace(&mut self.in_cite, true);
                let result = if !self.html5() {
                    self.open_str("span", &[("class", "citation")]);
                    let res = self.inlines(content, depth);
                    self.close("span");
                    res
                } else if let [single] = citations.as_slice() {
                    self.open_str(
                        "span",
                        &[("class", "citation"), ("data-cites", single.id.as_str())],
                    );
                    let res = self.inlines(content, depth);
                    self.close("span");
                    res
                } else {
                    let ids: Vec<&str> = citations.iter().map(|c| c.id.as_str()).collect();
                    let joined = ids.join(" ");
                    self.open_str(
                        "span",
                        &[("class", "citation"), ("data-cites", joined.as_str())],
                    );
                    let res = self.inlines(content, depth);
                    self.close("span");
                    res
                };
                self.in_cite = outer;
                result?;
            }
            Inline::Code(b) => {
                let (attr, code) = &**b;
                let variable = attr.classes.iter().position(|class| class == "variable");
                if !self.obfuscating && self.highlighted_code(attr, code, variable.is_some())? {
                    return Ok(());
                }
                if let Some(index) = variable {
                    let mut attr = attr.clone();
                    attr.classes.remove_at(index);
                    let attrs = self.attrs(&attr);
                    self.inline_element("var", &attrs, |w| {
                        w.text(code);
                        Ok(())
                    })?;
                } else {
                    let body = if self.obfuscating {
                        Cow::Owned(obfuscate(code))
                    } else {
                        self.escape_borrowed(code)
                    };
                    if attr.is_empty() {
                        self.open_empty("code");
                        self.out.text(&body);
                        self.close("code");
                    } else {
                        let attrs = self.attrs(attr);
                        self.text_element("code", &attrs, &body);
                    }
                }
            }
            Inline::Space if self.obfuscating => self.out.text("&#32;"),
            Inline::SoftBreak if self.obfuscating => match self.options.wrap_text {
                WrapOption::WrapPreserve => self.out.text("&#10;"),
                WrapOption::WrapAuto | WrapOption::WrapNone => self.out.text("&#32;"),
            },
            // Only `--wrap=auto` makes spaces breakable; the other modes keep each space.
            Inline::Space if self.wraps() => self.out.space(),
            Inline::Space => self.out.text_sized(" ", 1),
            Inline::SoftBreak => match self.options.wrap_text {
                WrapOption::WrapAuto => self.out.space(),
                WrapOption::WrapNone => self.out.text_sized(" ", 1),
                WrapOption::WrapPreserve => self.out.newline(),
            },
            Inline::LineBreak => {
                if self.trailing.is_empty() {
                    self.out.text_sized("<br />", 6);
                } else {
                    self.void("br", &[]);
                }
                self.out.cr();
            }
            Inline::Math(kind, tex) => self.math(*kind, tex, depth)?,
            Inline::RawInline(b) => {
                let (format, text) = &**b;
                if !self.raw(format, text, depth)? {
                    self.report_skipped_inline(inline);
                }
            }
            Inline::Link(b) => {
                let (attr, content, target) = &**b;
                self.link(attr, content, target, depth)?
            }
            Inline::Image(b) => {
                let (attr, content, target) = &**b;
                self.image(attr, content, target)
            }
            Inline::Note(blocks) => self.note(blocks, depth)?,
            Inline::Span(b) => {
                let (attr, content) = &**b;
                self.span(attr, content, depth)?
            }
        }
        Ok(())
    }

    /// Writes a span. As in Pandoc, the first of the classes `smallcaps`,
    /// `underline`, `mark`, `kbd` and `abbr` gives the element and keeps
    /// the attributes. Each later special class gives an element inside it.
    fn span(&mut self, attr: &Attr, content: &[Inline], depth: usize) -> Result<()> {
        // Pandoc applies each special class, also a repeated one, before it
        // removes repeated names from the class list.
        let classes: Vec<Text> = attr
            .classes
            .iter()
            .filter(|c| !c.is_empty())
            .cloned()
            .collect();
        let styles = csl_styles(&classes);
        if self.native
            && let Some(name) = tracked_change_element(attr)
        {
            return self.tracked_change(name, attr, content, depth);
        }
        // Pandoc computes the attributes after the content, so the warnings
        // of the attributes come after those of the content.
        if let Some(first) = classes
            .iter()
            .position(|c| special_span_element(c).is_some())
        {
            let after = classes.get(first + 1..).unwrap_or_default();
            let inner: Vec<&str> = after
                .iter()
                .map(weavon_ast::Text::as_str)
                .filter(|c| special_span_element(c).is_some())
                .collect();
            let rest: Vec<Text> = after
                .iter()
                .rev()
                .filter(|c| special_span_element(c).is_none())
                .cloned()
                .collect();
            let outer = classes.get(first).map_or("", weavon_ast::Text::as_str);
            // The `csl-no-*` classes stay and add their styles before the pairs.
            let mut pairs = Vec::new();
            if !styles.is_empty() {
                pairs.push((weavon_core::shared::text_from("style"), Text::from(styles)));
            }
            pairs.extend(attr.attributes.iter().cloned());
            let (attrs, later) =
                self.warn_later(|w| w.attrs(&Attr::new(attr.id.clone(), rest, pairs)));
            let mut names = Vec::with_capacity(inner.len() + 1);
            names.push(self.special_span_open(outer, attrs));
            for class in &inner {
                names.push(self.special_span_open(class, Attrs::new()));
            }
            self.inlines(content, depth)?;
            for name in names.iter().rev().flatten() {
                self.close(name);
            }
            self.report_later(later);
            return Ok(());
        }
        // A span whose only attribute is one CSL block class is a `div`, as in Pandoc.
        let element = if let ([class], true, true) = (
            attr.classes.as_slice(),
            attr.id.is_empty(),
            attr.attributes.is_empty(),
        ) && is_csl_block_class(class)
        {
            "div"
        } else {
            "span"
        };
        let (attrs, later) = if styles.is_empty() {
            self.warn_later(|w| w.attrs(attr))
        } else {
            let rest: Vec<Text> = classes
                .iter()
                .filter(|c| !is_csl_style_class(c))
                .cloned()
                .collect();
            let mut pairs = vec![(weavon_core::shared::text_from("style"), Text::from(styles))];
            pairs.extend(attr.attributes.iter().cloned());
            self.warn_later(|w| w.attrs(&Attr::new(attr.id.clone(), rest, pairs)))
        };
        self.inline_element(element, &attrs, |w| w.inlines(content, depth))?;
        self.report_later(later);
        Ok(())
    }

    /// Writes a tracked change in native mode: an `ins` or `del` element.
    /// The `author` and `date` pairs become `data-author` and `data-date`.
    #[inline(never)]
    fn tracked_change(
        &mut self,
        name: &str,
        attr: &Attr,
        content: &[Inline],
        depth: usize,
    ) -> Result<()> {
        let pairs = attr
            .attributes
            .iter()
            .map(|(key, value)| {
                let key = match key.as_str() {
                    "author" | "date" => weavon_ast::join_text!("data-", key).into(),
                    _ => key.clone(),
                };
                (key, value.clone())
            })
            .collect();
        let (attrs, later) =
            self.warn_later(|w| w.attrs(&Attr::new(attr.id.clone(), attr.classes.clone(), pairs)));
        self.inline_element(name, &attrs, |w| w.inlines(content, depth))?;
        self.report_later(later);
        Ok(())
    }

    /// Writes the start tag of the element of a special span class and
    /// returns the element, or `None` for a class without an element.
    fn special_span_open(&mut self, class: &str, attrs: Attrs) -> Option<&'static str> {
        match special_span_element(class) {
            Some("span") => {
                let mut all = vec![("class".to_owned(), "smallcaps".to_owned())];
                all.extend(attrs);
                self.open("span", &all);
                Some("span")
            }
            Some(element) => {
                self.open(element, &attrs);
                Some(element)
            }
            None => None,
        }
    }

    pub(super) fn url(&self, url: &str) -> String {
        if self.html5() {
            return url.to_owned();
        }
        let mut out = String::with_capacity(url.len());
        for c in url.chars() {
            if c.is_whitespace() || !c.is_ascii() || "<>|\"{}[]^`".contains(c) {
                let mut buffer = [0u8; 4];
                for byte in c.encode_utf8(&mut buffer).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    fn link(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        target: &Target,
        depth: usize,
    ) -> Result<()> {
        if self.in_link {
            // HTML does not permit a link inside a link: Pandoc writes it as a span.
            return self.span(attr, content, depth);
        }
        self.in_link = true;
        let result = if self.in_cite && self.html5() && target.url.starts_with("#ref-") {
            let mut attr = attr.clone();
            attr.attributes
                .insert_at(0, ("role".into(), "doc-biblioref".into()));
            self.link_body(&attr, content, target, depth)
        } else {
            self.link_body(attr, content, target, depth)
        };
        self.in_link = false;
        result
    }

    fn link_body(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        target: &Target,
        depth: usize,
    ) -> Result<()> {
        let mailto = target.url.starts_with("mailto:");
        if let Some(address) = target.url.strip_prefix("mailto:")
            && self.options.email_obfuscation == ObfuscationMethod::JavascriptObfuscation
        {
            return self.javascript_email(attr, content, address, depth);
        }
        if mailto && self.options.email_obfuscation == ObfuscationMethod::ReferenceObfuscation {
            let saved = std::mem::replace(&mut self.obfuscating, true);
            let body = self.record(|w| w.inlines(content, depth));
            self.obfuscating = saved;
            let body = body?;
            // Pandoc encodes the link body as one text: its line ends are character references.
            let text = body.render(None).replace('\n', "&#10;");
            self.out.recycle(body);
            let mut classes = vec![weavon_core::shared::text_from("email")];
            classes.extend(attr.classes.iter().cloned());
            let attrs = self.attrs(&Attr::new(
                attr.id.clone(),
                classes,
                attr.attributes.clone(),
            ));
            let mut escaped = vec![("href".to_owned(), obfuscate(&target.url))];
            escaped.extend(
                attrs
                    .into_iter()
                    .chain(std::mem::take(&mut self.trailing))
                    .map(|(key, value)| (key, escape_attribute(&value, false))),
            );
            tag_start_escaped(&mut self.out, "a", &escaped);
            self.out.text(">");
            self.out.text(&text);
            self.out.text("</a>");
            return Ok(());
        }
        // Zero-allocation fast path for plain HTML5 links (empty or single-class `Attr`).
        if self.html5()
            && attr.id.is_empty()
            && attr.attributes.is_empty()
            && attr.classes.len() <= 1
            && (!target.url.starts_with('#')
                || (!self.revealjs() && self.options.identifier_prefix.is_empty()))
        {
            let class = attr
                .classes
                .first()
                .map(weavon_ast::Text::as_str)
                .filter(|c| !c.is_empty());
            let title = (!target.title.is_empty() && !mailto).then_some(target.title.as_str());
            match (class, title) {
                (None, None) => self.open_str("a", &[("href", target.url.as_str())]),
                (None, Some(title)) => {
                    self.open_str("a", &[("href", target.url.as_str()), ("title", title)])
                }
                (Some(class), None) => {
                    self.open_str("a", &[("href", target.url.as_str()), ("class", class)])
                }
                (Some(class), Some(title)) => self.open_str(
                    "a",
                    &[
                        ("href", target.url.as_str()),
                        ("class", class),
                        ("title", title),
                    ],
                ),
            }
            self.inlines(content, depth)?;
            self.close("a");
            return Ok(());
        }
        let href = match target.url.strip_prefix('#') {
            Some(fragment) => self.fragment_href(fragment),
            _ => self.url(&target.url),
        };
        let mut attrs = vec![("href".to_owned(), href)];
        let (mut own, later) = self.warn_later(|w| w.attrs(attr));
        if self.revealjs()
            && self.writing_toc
            && let Some((_, id)) = own.iter_mut().find(|(key, _)| key == "id")
        {
            id.insert(0, '/');
        }
        attrs.extend(own);
        if !target.title.is_empty() && !mailto {
            attrs.push(("title".to_owned(), target.title.to_string()));
        }
        self.inline_element("a", &attrs, |w| w.inlines(content, depth))?;
        self.report_later(later);
        Ok(())
    }

    #[inline(never)]
    fn javascript_email(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        address: &str,
        depth: usize,
    ) -> Result<()> {
        let (local, domain) = address.split_once('@').unwrap_or((address, ""));
        let address_text = format!("{local} at {}", domain.replace('.', " dot "));
        // Pandoc writes the attributes in the script as they are. A name gets
        // no `data-` prefix, a duplicate key stays, and a class gets no escape.
        let class_suffix: String = attr
            .classes
            .iter()
            .map(|class| weavon_ast::join_text!(" ", class))
            .collect();
        let id = (!attr.id.is_empty()).then(|| self.prefixed(&attr.id));
        let pairs = attr
            .attributes
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()));
        let attributes: String = id
            .iter()
            .map(|id| ("id", id.as_str()))
            .chain(pairs)
            .map(|(key, value)| {
                let value = escape_attribute(value, false)
                    .replace('\\', "&#92;")
                    .replace('\n', "&#10;")
                    .replace('\r', "&#13;");
                weavon_ast::join_text!(" ", key, "=\"", value, "\"")
            })
            .collect();
        let js_escape = |text: &str| {
            text.replace('\\', "\\\\")
                .replace('\'', "\\'")
                .replace("</", "<\\/")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        };
        let (body, fallback) = if matches!(content, [Inline::Str(text)] if text == address) {
            ("'+e+'".to_owned(), obfuscate(&address_text))
        } else {
            let saved = std::mem::replace(&mut self.obfuscating, true);
            let label = self.record(|w| w.inlines(content, depth));
            self.obfuscating = saved;
            let label = label?;
            let text = label.render(None);
            self.out.recycle(label);
            (
                weavon_ast::join_text!("'+'", js_escape(&text), "'+'"),
                format!("{text}{}", obfuscate(&format!(" ({address_text})"))),
            )
        };
        let definitions = [("h", domain), ("a", "@"), ("n", local)]
            .map(|(name, part)| format!("{name}='{}';", obfuscate(part)))
            .concat();
        let javascript_object = "document";
        let javascript_method = "write";
        let script = format!(
            "\n<!--\n{definitions}e=n+a+h;\n\
             {javascript_object}.{javascript_method}('<a h'+'ref'+'=\"ma'+'ilto'+':'+e+'\" clas'+'s=\"em' + 'ail{class_suffix}\"{attributes}>{body}<\\/'+'a'+'>');\n\
             // -->\n</script>",
        );
        let trailing = std::mem::take(&mut self.trailing);
        if !trailing.is_empty() {
            let mut attrs = vec![("type".to_owned(), "text/javascript".to_owned())];
            attrs.extend(trailing.iter().cloned());
            self.open("script", &attrs);
            // Pandoc gives the script text the width of its last line,
            // `</script>`, and the `noscript` start tag follows with no space.
            self.out.text_sized("", "</script><noscript".len());
            self.out.text(&script);
            self.open("noscript", &trailing);
            self.out.text(&fallback);
            self.close("noscript");
            return Ok(());
        }
        let script = format!("{script}<noscript>{fallback}</noscript>");
        let attribute = "type=\"text/javascript\">";
        let continuation = script.lines().next_back().map_or(0, str::len);
        let wrap = self.options.wrap_text == WrapOption::WrapAuto
            && self.options.columns < ("<script ".len() + attribute.len() + continuation) as i64;
        self.out.text("<script");
        if wrap {
            self.out.cr();
        } else {
            self.out.space();
        }
        self.out.text(attribute);
        self.out.text(&script);
        Ok(())
    }

    #[inline(never)]
    fn image(&mut self, attr: &Attr, content: &[Inline], target: &Target) {
        let src = if self.revealjs() { "data-src" } else { "src" };
        let url = self.url(&target.url);
        let mut attrs = vec![(src.to_owned(), url.clone())];
        if !target.title.is_empty() {
            attrs.push(("title".to_owned(), target.title.to_string()));
        }
        // Pandoc joins each `style` pair and the size styles with semicolons.
        let mut styles: Vec<String> = attr
            .attributes
            .iter()
            .filter(|(key, _)| key == "style")
            .map(|(_, value)| value.to_string())
            .collect();
        let mut sizes = Attrs::new();
        for key in ["width", "height"] {
            let Some(value) = attr.get(key) else { continue };
            match Dimension::parse(value) {
                Some(Dimension::Pixel(digits)) => sizes.push((key.to_owned(), digits)),
                Some(length) => styles.push(format!("{key}:{}", length.css())),
                None => {}
            }
        }
        let mut pairs: Vec<(Text, Text)> = Vec::new();
        if !styles.is_empty() {
            pairs.push((
                weavon_core::shared::text_from("style"),
                styles.join(";").into(),
            ));
        }
        pairs.extend(
            attr.attributes
                .iter()
                .filter(|(key, _)| key != "width" && key != "height" && key != "style")
                .cloned(),
        );
        attrs.extend(self.attrs(&Attr::new(attr.id.clone(), attr.classes.clone(), pairs)));
        attrs.extend(sizes);
        match image_element(&target.url) {
            "img" => {
                // An `alt` pair takes the place of the description.
                let epub = matches!(self.version, Version::Epub2 | Version::Epub3);
                if (epub || !content.is_empty()) && attr.get("alt").is_none() {
                    attrs.push(("alt".to_owned(), (stringify(content)).into_string()));
                }
                self.void("img", &attrs);
            }
            "embed" => self.void("embed", &attrs),
            element => {
                attrs.push(("controls".to_owned(), String::new()));
                let label = if content.is_empty() {
                    if element == "audio" { "Audio" } else { "Video" }.to_owned()
                } else {
                    (stringify(content)).into_string()
                };
                self.open(element, &attrs);
                self.open("a", &[("href".to_owned(), url)]);
                self.text(&label);
                self.close("a");
                self.close(element);
            }
        }
    }

    #[inline(never)]
    pub(super) fn math(&mut self, kind: MathType, tex: &str, depth: usize) -> Result<()> {
        self.wrote_math = true;
        let class = match kind {
            MathType::InlineMath => "math inline",
            MathType::DisplayMath => "math display",
        };
        let options = self.options;
        match &options.html_math_method {
            HtmlMathMethod::KaTex(_) => {
                self.open_str("span", &[("class", class)]);
                self.quoted_text(tex);
                self.close("span");
            }
            HtmlMathMethod::MathJax(_) => {
                let text = match kind {
                    MathType::InlineMath => weavon_ast::join_text!("\\(", tex, "\\)"),
                    MathType::DisplayMath => weavon_ast::join_text!("\\[", tex, "\\]"),
                };
                self.open_str("span", &[("class", class)]);
                self.quoted_text(&text);
                self.close("span");
            }
            HtmlMathMethod::GladTex => {
                let env = match kind {
                    MathType::InlineMath => "math",
                    MathType::DisplayMath => "displaymath",
                };
                self.open_str("eq", &[("env", env)]);
                self.text(tex);
                self.close("eq");
            }
            HtmlMathMethod::WebTex(url) => {
                let style = match kind {
                    MathType::InlineMath => "\\textstyle",
                    MathType::DisplayMath => "\\displaystyle",
                };
                let attrs = vec![
                    ("style".to_owned(), "vertical-align:middle".to_owned()),
                    (
                        "src".to_owned(),
                        format!(
                            "{url}{}",
                            crate::shared::url_encode(&format!("{style} {tex}"))
                        ),
                    ),
                    ("alt".to_owned(), tex.to_owned()),
                    ("title".to_owned(), tex.to_owned()),
                    ("class".to_owned(), class.to_owned()),
                ];
                self.void("img", &attrs);
            }
            HtmlMathMethod::PlainMath => match weavon_math::to_inlines(kind, tex, self.max_depth) {
                Ok(inlines) => {
                    self.open_str("span", &[("class", class)]);
                    self.inlines(&inlines, depth)?;
                    self.close("span");
                }
                Err(error) => self.math_as_tex(kind, tex, class, &error),
            },
            HtmlMathMethod::MathMl => {
                self.math_buf.clear();
                match weavon_math::to_mathml_into(kind, tex, self.max_depth, &mut self.math_buf) {
                    Ok(()) if self.obfuscating => {
                        let text = obfuscate_markup(&self.math_buf);
                        self.out.text(&text);
                    }
                    Ok(()) => self.out.text(&self.math_buf),
                    Err(error) => self.math_as_tex(kind, tex, class, &error),
                }
            }
            // The `<svg>` element carries the `math inline` or `math display`
            // class itself, as the `<math>` element of MathML needs no span.
            HtmlMathMethod::MathSvg => match weavon_math::to_svg(kind, tex, self.max_depth) {
                Ok(svg) if self.obfuscating => self.out.text(&obfuscate_markup(&svg)),
                Ok(svg) => self.out.text(&svg),
                Err(error) => self.math_as_tex(kind, tex, class, &error),
            },
        }
        Ok(())
    }

    /// Writes a formula that `weavon-math` cannot convert: the TeX source
    /// with its delimiters, and the warning of Pandoc.
    #[inline(never)]
    fn math_as_tex(
        &mut self,
        kind: MathType,
        tex: &str,
        class: &str,
        error: &weavon_math::MathError,
    ) {
        self.warnings
            .write_ref()
            .push(LogMessage::CouldNotConvertTexMath(
                tex.into_text(),
                error.detail(tex).into(),
            ));
        let delimiter = match kind {
            MathType::InlineMath => "$",
            MathType::DisplayMath => "$$",
        };
        self.open_str("span", &[("class", class)]);
        self.text(&format!("{delimiter}{tex}{delimiter}"));
        self.close("span");
    }
}

/// Returns the native-mode tracked-change element of a span (`ins` or `del`).
fn tracked_change_element(attr: &Attr) -> Option<&'static str> {
    match (attr.has_class("insertion"), attr.has_class("deletion")) {
        (true, false) => Some("ins"),
        (false, true) => Some("del"),
        _ => None,
    }
}

/// Returns the element of a span class that Pandoc writes as its own element.
fn special_span_element(class: &str) -> Option<&'static str> {
    weavon_ast::match_name! { class,
        "smallcaps" => Some("span"),
        "underline" => Some("u"),
        "mark" => Some("mark"),
        "kbd" => Some("kbd"),
        "abbr" => Some("abbr"),
        "dfn" => Some("dfn"),
        _ => None,
    }
}

/// The TeX environments that the writer shows as display math when a raw
/// TeX element starts with one, as Pandoc does.
pub(crate) const MATH_ENVIRONMENTS: &[&str] = &[
    "Bmatrix",
    "CD",
    "Vmatrix",
    "align",
    "align*",
    "alignat",
    "alignat*",
    "aligned",
    "alignedat",
    "array",
    "bmatrix",
    "cases",
    "eqnarray",
    "eqnarray*",
    "equation",
    "equation*",
    "gather",
    "gather*",
    "gathered",
    "matrix",
    "multline",
    "multline*",
    "pmatrix",
    "smallmatrix",
    "split",
    "subarray",
    "vmatrix",
];

/// Returns `true` when TeX text starts with a math environment.
pub(super) fn starts_math_environment(text: &str) -> bool {
    text.strip_prefix("\\begin{")
        .and_then(|rest| rest.split_once('}'))
        .is_some_and(|(name, _)| weavon_ast::is_name!(name, in MATH_ENVIRONMENTS))
}

/// Selects an HTML element for the type of media in an image target.
fn image_element(url: &str) -> &'static str {
    if let Some(data) = url.strip_prefix("data:") {
        return match data.split([';', ',']).next().unwrap_or_default() {
            mime if mime.starts_with("image/") => "img",
            mime if mime.starts_with("video/") => "video",
            mime if mime.starts_with("audio/") => "audio",
            _ => "embed",
        };
    }
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let path = match path
        .strip_prefix("//")
        .or_else(|| path.split_once("://").map(|(_, rest)| rest))
    {
        Some(authority) => authority.split_once('/').map_or("", |(_, path)| path),
        None => path,
    };
    let kind = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .and_then(|(_, ext)| weavon_archive::mime::by_extension(ext));
    match kind {
        Some(mime) if mime.starts_with("image/") => "img",
        Some(mime) if mime.starts_with("video/") => "video",
        Some(mime) if mime.starts_with("audio/") => "audio",
        Some(_) => "embed",
        None => "img",
    }
}

/// Writes each character as a character reference: odd code points in
/// hexadecimal, even code points in decimal, as Pandoc does.
/// Obfuscates each text node of a MathML or SVG string, as Pandoc does in an
/// e-mail link: the markup stays, and the text gets one character reference
/// for each character of its decoded form.
fn obfuscate_markup(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len() * 4);
    let mut rest = xml;
    while !rest.is_empty() {
        let (part, after) = if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |i| i + 1);
            let (tag, after) = rest.split_at(end);
            out.push_str(tag);
            (None, after)
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let (text, after) = rest.split_at(end);
            (Some(text), after)
        };
        if let Some(text) = part {
            out.push_str(&obfuscate(&decode_references(text)));
        }
        rest = after;
    }
    out
}

/// Decodes the character references of XML text: the five named ones and
/// the numeric ones. Other text stays.
fn decode_references(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        let (before, reference) = rest.split_at(start);
        out.push_str(before);
        let decoded = reference.find(';').and_then(|end| {
            let name = reference.get(1..end)?;
            let c = weavon_ast::match_name! { name,
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let code = match name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => name.strip_prefix('#')?.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end + 1))
        });
        match decoded {
            Some((c, length)) => {
                out.push(c);
                rest = reference.get(length..).unwrap_or_default();
            }
            None => {
                out.push('&');
                rest = reference.get(1..).unwrap_or_default();
            }
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn obfuscate(text: &str) -> String {
    text.chars()
        .map(|c| {
            let code = u32::from(c);
            if code % 2 == 1 {
                format!("&#x{code:x};")
            } else {
                weavon_ast::join_text!("&#", code, ";")
            }
        })
        .collect()
}
