use super::*;

impl<'a> Evaluator<'a, '_> {
    pub(super) fn text_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let weight = setting(element, defaults, "weight")
            .map(|v| self.text(&v, pos))
            .transpose()?;
        let style_value = setting(element, defaults, "style")
            .map(|v| self.text(&v, pos))
            .transpose()?;
        let mut body = self.content(body(element), depth, pos)?;
        if weight.as_deref() == Some("bold") {
            body = wrap(body, Inline::Strong);
        }
        if style_value.as_deref() == Some("italic") {
            body = wrap(body, Inline::Emph);
        }
        Ok(body)
    }

    pub(super) fn link_element(
        &mut self,
        element: &Element<'a>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let dest = first(element);
        let mut url = self.text(&dest, pos)?;
        if matches!(dest, Value::Label(_)) {
            url.insert(0, '#');
        }
        let target = Target::new(url.clone(), "");
        Ok(if element.pos.len() <= 1 {
            inline(Inline::link(
                Attr::default(),
                vec![Inline::Str(weavon_core::shared::text_owned(url))],
                target,
            ))
        } else {
            let mut body = self.content(body(element), depth, pos)?;
            let trailing = if matches!(body.last(), Some(Item::Inline(Inline::SoftBreak))) {
                body.pop()
            } else {
                None
            };
            let mut result = wrap(body, |xs| Inline::link(Attr::default(), xs, target.clone()));
            if let Some(trailing) = trailing {
                result.push(trailing);
            }
            result
        })
    }

    pub(super) fn cite_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        pos: usize,
    ) -> Result<Flow> {
        let mode = match setting(element, defaults, "form")
            .map(|v| self.text(&v, pos))
            .transpose()?
            .as_deref()
        {
            Some("prose") => CitationMode::AuthorInText,
            Some("year") => CitationMode::SuppressAuthor,
            _ => CitationMode::NormalCitation,
        };
        Ok(inline(citation(
            &self.text(&first(element), pos)?,
            mode,
            vec![],
        )))
    }

    pub(super) fn bibliography_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let path = first(element);
        let value = match path {
            Value::Array(paths) => {
                let mut out = Vec::with_capacity(paths.len());
                for path in paths.iter() {
                    out.push(MetaValue::MetaString(weavon_core::shared::text_owned(
                        self.text(path, pos)?,
                    )));
                }
                MetaValue::MetaList(out)
            }
            path => MetaValue::MetaString(weavon_core::shared::text_owned(self.text(&path, pos)?)),
        };
        self.meta
            .0
            .insert(weavon_core::shared::text_from("bibliography"), value);
        let title = setting(element, defaults, "title");
        let title =
            title.unwrap_or_else(|| Value::Text(self.context.term(Term::References).into()));
        Ok(Flow::from([
            Item::Block(Block::header(
                1,
                Attr::default(),
                inlines(self.content(title, depth, pos)?, true),
            )),
            Item::Block(Block::div(Attr::new("refs", vec![], vec![]), vec![])),
        ]))
    }

    pub(super) fn quote_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let block_quote = matches!(setting(element, defaults, "block"), Some(Value::Bool(true)));
        let author = setting(element, defaults, "attribution");
        let text = self.content(body(element), depth, pos)?;
        Ok(if block_quote {
            let mut blocks = finish(text);
            if let Some(author) = author {
                let mut text = vec![Inline::Str(weavon_core::shared::text_from("—\u{a0}"))];
                text.extend(inlines(self.content(author, depth, pos)?, true));
                blocks.push(Block::Para(normalize(text, true)));
            }
            block(Block::BlockQuote(blocks))
        } else {
            wrap(text, |xs| {
                Inline::Quoted(QuoteType::DoubleQuote, normalize(xs, true))
            })
        })
    }

    pub(super) fn image_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let mut attrs = Vec::new();
        let alt = setting(element, defaults, "alt").unwrap_or(Value::None);
        for key in ["width", "height"] {
            if let Some(Value::Number(size, unit)) = setting(element, defaults, key) {
                let value = if unit == "%" {
                    weavon_ast::join_text!(size, "%")
                } else {
                    format!("{size:?}{unit}")
                };
                attrs.push((
                    weavon_core::shared::text_from(key),
                    weavon_core::shared::text_owned(value),
                ));
            }
        }
        let mut path = self.text(&first(element), pos)?;
        if !path.starts_with('/')
            && let Some((directory, _)) = self.path.rsplit_once('/')
        {
            path = weavon_data::concat3(directory, "/", &path);
        }
        Ok(inline(Inline::image(
            Attr::new("", vec![], attrs),
            inlines(self.content(alt, depth, pos)?, true),
            Target::new(path, ""),
        )))
    }

    pub(super) fn figure_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let caption = setting(element, defaults, "caption").unwrap_or(Value::None);
        let content = finish(self.content(first(element), depth, pos)?);
        let caption = Caption {
            short: None,
            long: finish(self.content(caption, depth, pos)?),
        };
        Ok(if let [Block::Table(_)] = content.as_slice() {
            let mut content = content;
            if let Some(Block::Table(mut table)) = content.pop() {
                table.caption = caption;
                block(Block::Table(table))
            } else {
                Flow::new()
            }
        } else {
            block(Block::figure(Attr::default(), caption, content))
        })
    }

    pub(super) fn box_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let name = element.name.as_str();
        let attr = match name {
            "box" => Attr::new("", vec![weavon_core::shared::text_from("box")], vec![]),
            "align" => Attr::new(
                "",
                vec![],
                vec![(
                    weavon_core::shared::text_from("align"),
                    weavon_ast::Text::from(self.text(&first(element), pos)?),
                )],
            ),
            _ => {
                let angle =
                    match setting(element, defaults, "angle").unwrap_or_else(|| first(element)) {
                        Value::Number(angle, "deg") => Some(angle),
                        Value::Number(angle, "rad") => Some(angle.to_degrees()),
                        _ => None,
                    };
                let attrs = angle
                    .map(|angle| {
                        (
                            weavon_core::shared::text_from("angle"),
                            weavon_core::shared::text_owned(weavon_ast::json::show_double(angle)),
                        )
                    })
                    .into_iter()
                    .collect();
                Attr::new("", vec![weavon_core::shared::text_from("rotate")], attrs)
            }
        };
        let value = if name == "rotate" {
            match setting(element, defaults, "body").unwrap_or_else(|| body(element)) {
                value @ (Value::Content(_)
                | Value::Element(_)
                | Value::Text(_)
                | Value::Builtin(_)) => value,
                _ => Value::None,
            }
        } else {
            body(element)
        };
        let body = self.content(value, depth, pos)?;
        Ok(
            if body.as_slice().iter().any(|i| matches!(i, Item::Block(_))) {
                block(Block::div(attr, finish(body)))
            } else if name == "rotate" && body.as_slice().is_empty() {
                inline(Inline::span(attr, vec![]))
            } else {
                wrap(body, |xs| Inline::span(attr.clone(), xs))
            },
        )
    }

    pub(super) fn columns_element(
        &mut self,
        element: &Element<'a>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let name = element.name.as_str();
        let attr = if name == "columns" {
            Attr::new(
                "",
                vec![weavon_core::shared::text_from("columns-flow")],
                vec![(
                    weavon_core::shared::text_from("count"),
                    weavon_ast::Text::from(self.text(&first(element), pos)?),
                )],
            )
        } else {
            Attr::new("", vec![weavon_core::shared::text_from(name)], vec![])
        };
        Ok(block(Block::div(
            attr,
            finish(self.content(body(element), depth, pos)?),
        )))
    }

    pub(super) fn case_element(
        &mut self,
        element: &Element<'a>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let name = element.name.as_str();
        let mut text = self.content(body(element), depth, pos)?;
        for item in &mut text.items {
            if let Item::Inline(Inline::Str(s)) = item {
                let previous = s.len();
                *s = if name == "lower" {
                    s.to_lowercase()
                } else {
                    s.to_uppercase()
                };
                text.shape.weight = text
                    .shape
                    .weight
                    .saturating_add(s.len().saturating_sub(previous));
            }
        }
        Ok(text)
    }

    pub(super) fn list_element(
        &mut self,
        element: &Element<'a>,
        defaults: Option<&Scope<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let name = element.name.as_str();
        let mut items = Vec::new();
        for value in &element.pos {
            items.push(finish(self.content(value.clone(), depth, pos)?));
        }
        Ok(if name == "list" {
            block(Block::BulletList(items))
        } else {
            let attr = self.list_attr(Some(&element.named), defaults, pos)?;
            block(Block::ordered_list(attr, items))
        })
    }

    pub(super) fn terms_element(
        &mut self,
        element: &Element<'a>,
        depth: usize,
        pos: usize,
    ) -> Result<Flow> {
        let mut entries = Vec::new();
        for value in &element.pos {
            if let Value::Array(pair) = value
                && let [term, body] = pair.as_slice()
            {
                let term = inlines(self.content(term.clone(), depth, pos)?, true);
                let body = finish(self.content(body.clone(), depth, pos)?);
                entries.push((term, vec![body]));
            }
        }
        Ok(block(Block::DefinitionList(entries)))
    }
}
