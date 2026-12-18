use super::*;

/// Returns `Some(checked)` when the item starts with a task box: `☐` or `☒` and a space.
fn task_marker(item: &[Block]) -> Option<bool> {
    let (Block::Plain(inlines) | Block::Para(inlines)) = item.first()? else {
        return None;
    };
    match inlines.as_slice() {
        [Inline::Str(marker)] | [Inline::Str(marker), Inline::Space, ..] => match marker.as_str() {
            "\u{2610}" => Some(false),
            "\u{2612}" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

impl Html<'_> {
    #[inline(never)]
    pub(super) fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        depth: usize,
        extra: Attrs,
    ) -> Result<()> {
        let no_dl_class = !(self.incremental && !self.revealjs()) && extra.is_empty();
        let no_item_class = !(self.incremental && self.revealjs());
        if no_dl_class
            && no_item_class
            && self.slides.is_none()
            && !self.obfuscating
            && depth + 3 < self.max_depth
        {
            let wraps = self.wraps();
            let limit = if wraps {
                usize::try_from(self.options.columns).unwrap_or(72)
            } else {
                usize::MAX
            };
            let mut buf = std::mem::take(&mut self.math_buf);
            let handled = weavon_html_core::try_render_simple_deflist_fast(
                &mut self.out,
                &mut buf,
                items,
                wraps,
                limit,
            );
            self.math_buf = buf;
            if handled {
                return Ok(());
            }
        }
        if no_dl_class {
            self.out.text_sized("<dl>", 4);
        } else {
            let mut attrs = self.list_class();
            attrs.extend(extra);
            self.open("dl", &attrs);
        }
        self.out.newline();
        for (term, definitions) in items {
            self.out.cr();
            if no_item_class {
                self.out.text_sized("<dt>", 4);
                self.inlines(term, depth)?;
                self.out.text_sized("</dt>", 5);
            } else {
                let class = self.list_item_class();
                self.inline_element("dt", &class, |w| w.inlines(term, depth))?;
            }
            self.out.newline();
            for definition in definitions {
                self.out.cr();
                if no_item_class
                    && self.slides.is_none()
                    && let [Block::Plain(inlines)] = definition.as_slice()
                    && self.inlines_present(inlines)
                {
                    let def_depth = self.enter(depth)?;
                    self.out.text_sized("<dd>", 4);
                    self.out.newline();
                    self.lone_plain(inlines, def_depth)?;
                    self.out.newline();
                    self.out.text_sized("</dd>", 5);
                } else {
                    let class = self.list_item_class();
                    self.block_element("dd", &class, |w| w.blocks(definition, depth))?;
                }
            }
            self.out.newline();
        }
        self.out.cr();
        self.out.text_sized("</dl>", 5);
        Ok(())
    }

    fn list_items(&mut self, items: &[Vec<Block>], depth: usize) -> Result<()> {
        let no_li_class = !(self.incremental && self.revealjs());
        let start = if no_li_class
            && self.slides.is_none()
            && !self.obfuscating
            && depth + 3 < self.max_depth
        {
            let cfg = weavon_html_core::FastInlineConfig {
                wraps: self.wraps(),
                can_nest: depth + 3 < self.max_depth,
                html5: self.html5(),
                in_link: self.in_link,
                in_cite: self.in_cite,
                plain_fragment_ok: !self.revealjs() && self.options.identifier_prefix.is_empty(),
            };
            weavon_html_core::try_render_plain_list_items_fast(
                &mut self.out,
                items,
                cfg,
                !self.incremental && depth + 5 < self.max_depth,
            )
        } else {
            0
        };
        for item in items.at(start..) {
            self.out.cr();
            if no_li_class
                && self.slides.is_none()
                && let [Block::Plain(inlines)] = item.as_slice()
                && task_marker(item).is_none()
                && self.inlines_present(inlines)
            {
                let item_depth = self.enter(depth)?;
                self.out.text_sized("<li>", 4);
                self.lone_plain(inlines, item_depth)?;
                self.out.text_sized("</li>", 5);
            } else {
                let class = self.list_item_class();
                self.inline_element("li", &class, |w| w.task_item(item, depth))?;
            }
        }
        Ok(())
    }

    /// Returns the first attribute of a list: the class `incremental`, or none.
    fn list_class(&self) -> Attrs {
        if self.incremental && !self.revealjs() {
            vec![("class".to_owned(), "incremental".to_owned())]
        } else {
            Attrs::new()
        }
    }

    pub(in super::super) fn list(
        &mut self,
        name: &str,
        attrs: &[(String, String)],
        body: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        self.open(name, attrs);
        self.out.newline();
        body(self)?;
        self.out.cr();
        self.close(name);
        Ok(())
    }

    #[inline(never)]
    pub(super) fn bullet_list(
        &mut self,
        items: &[Vec<Block>],
        depth: usize,
        extra: Attrs,
    ) -> Result<()> {
        if extra.is_empty()
            && !self.incremental
            && self.slides.is_none()
            && !self.obfuscating
            && depth + 5 < self.max_depth
        {
            let wraps = self.wraps();
            let limit = if wraps {
                usize::try_from(self.options.columns).unwrap_or(72)
            } else {
                usize::MAX
            };
            let mut buf = std::mem::take(&mut self.math_buf);
            let handled = weavon_html_core::try_render_simple_list_fast(
                &mut self.out,
                &mut buf,
                "<ul>",
                "</ul>",
                items,
                wraps,
                limit,
                true,
            );
            self.math_buf = buf;
            if handled {
                return Ok(());
            }
        }
        let tasks = items.iter().all(|item| task_marker(item).is_some());
        let mut attrs = self.list_class();
        if tasks {
            attrs.push(("class".to_owned(), "task-list".to_owned()));
        }
        attrs.extend(extra);
        self.list("ul", &attrs, |w| w.list_items(items, depth))
    }

    fn task_item(&mut self, item: &[Block], depth: usize) -> Result<()> {
        let Some((first, rest)) = item.split_first() else {
            return self.blocks(item, depth);
        };
        let (Block::Plain(inlines) | Block::Para(inlines)) = first else {
            return self.blocks(item, depth);
        };
        let Some(checked) = task_marker(item) else {
            return self.blocks(item, depth);
        };
        let para = matches!(first, Block::Para(_));
        if para {
            self.out.text("<p>");
        }
        self.out.text("<label>");
        if checked {
            self.void(
                "input",
                &[
                    ("type".into(), "checkbox".into()),
                    ("checked".into(), String::new()),
                ],
            );
        } else {
            self.void("input", &[("type".into(), "checkbox".into())]);
        }
        self.inlines(inlines.get(2..).unwrap_or_default(), depth)?;
        self.out.text("</label>");
        if para {
            self.out.text("</p>");
        }
        if self.slides.is_some() {
            self.stream_then_lines(|w| w.blocks(rest, depth))?;
        } else {
            for block in rest {
                self.out.cr();
                self.block(block, depth)?;
            }
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn ordered_list(
        &mut self,
        list_attrs: &ListAttributes,
        items: &[Vec<Block>],
        depth: usize,
        extra: Attrs,
    ) -> Result<()> {
        if list_attrs.start == 1
            && list_attrs.style != ListNumberStyle::Example
            && !(self.incremental && !self.revealjs())
            && extra.is_empty()
        {
            let style = match list_attrs.style {
                ListNumberStyle::DefaultStyle => None,
                ListNumberStyle::Example | ListNumberStyle::Decimal => {
                    Some(("1", "list-style-type: decimal"))
                }
                ListNumberStyle::LowerRoman => Some(("i", "list-style-type: lower-roman")),
                ListNumberStyle::UpperRoman => Some(("I", "list-style-type: upper-roman")),
                ListNumberStyle::LowerAlpha => Some(("a", "list-style-type: lower-alpha")),
                ListNumberStyle::UpperAlpha => Some(("A", "list-style-type: upper-alpha")),
            };
            if !self.incremental
                && self.slides.is_none()
                && !self.obfuscating
                && depth + 5 < self.max_depth
            {
                let open_tag = match style {
                    None => Some("<ol>"),
                    Some(("1", _)) if self.html5() => Some("<ol type=\"1\">"),
                    Some(("a", _)) if self.html5() => Some("<ol type=\"a\">"),
                    Some(("A", _)) if self.html5() => Some("<ol type=\"A\">"),
                    Some(("i", _)) if self.html5() => Some("<ol type=\"i\">"),
                    Some(("I", _)) if self.html5() => Some("<ol type=\"I\">"),
                    _ => None,
                };
                if let Some(open_tag) = open_tag {
                    let wraps = self.wraps();
                    let limit = if wraps {
                        usize::try_from(self.options.columns).unwrap_or(72)
                    } else {
                        usize::MAX
                    };
                    let mut buf = std::mem::take(&mut self.math_buf);
                    let handled = weavon_html_core::try_render_simple_list_fast(
                        &mut self.out,
                        &mut buf,
                        open_tag,
                        "</ol>",
                        items,
                        wraps,
                        limit,
                        true,
                    );
                    self.math_buf = buf;
                    if handled {
                        return Ok(());
                    }
                }
            }
            match style {
                None => self.open_empty("ol"),
                Some((letter, _)) if self.html5() => self.open_str("ol", &[("type", letter)]),
                Some((_, css)) => self.open_str("ol", &[("style", css)]),
            }
            self.out.newline();
            self.list_items(items, depth)?;
            self.out.cr();
            self.close("ol");
            return Ok(());
        }
        let mut attrs = self.list_class();
        if list_attrs.start != 1 {
            attrs.push(("start".into(), list_attrs.start.to_string()));
        }
        if list_attrs.style == ListNumberStyle::Example {
            attrs.push(("class".into(), "example".into()));
        }
        let style = match list_attrs.style {
            ListNumberStyle::DefaultStyle => None,
            ListNumberStyle::Example | ListNumberStyle::Decimal => Some(("1", "decimal")),
            ListNumberStyle::LowerRoman => Some(("i", "lower-roman")),
            ListNumberStyle::UpperRoman => Some(("I", "upper-roman")),
            ListNumberStyle::LowerAlpha => Some(("a", "lower-alpha")),
            ListNumberStyle::UpperAlpha => Some(("A", "upper-alpha")),
        };
        if let Some((letter, css)) = style {
            if self.html5() {
                attrs.push(("type".into(), letter.into()));
            } else {
                attrs.push((
                    "style".into(),
                    weavon_ast::join_text!("list-style-type: ", css),
                ));
            }
        }
        attrs.extend(extra);
        self.list("ol", &attrs, |w| w.list_items(items, depth))
    }
}
