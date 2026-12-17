use super::*;

impl<'a> Parser<'a> {
    /// A `div` with the class `line-block`: lines that `br` elements separate.
    pub(super) fn line_block(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let mut content = self.inlines_in("div")?;
        let mut lines: Vec<Vec<Inline>> = Vec::new();
        let mut line = self.take_inlines();
        for inline in content.0.drain(..) {
            if inline == Inline::LineBreak {
                let mut trimmed = line.drain_trimmed_exact();
                trimmed.retain(|inline| *inline != Inline::SoftBreak);
                lines.push(trimmed);
            } else {
                line.0.push(inline);
            }
        }
        self.recycle_inlines(content);
        let mut trimmed = self.finish_inlines_trimmed(line);
        trimmed.retain(|inline| *inline != Inline::SoftBreak);
        lines.push(trimmed);
        out.push(Block::LineBlock(lines));
        Ok(())
    }

    pub(super) fn figure(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(_, attr_range)) = self.peek() else {
            return Err(Stop::Fail);
        };
        let attr = to_attr(&self.clean_attrs(attr_range));
        let (content, caption) = self.nested(|parser| {
            parser.pos += 1;
            let mut content = Vec::new();
            let mut caption = Vec::new();
            while !parser.ends("figure") {
                if matches!(parser.peek(), Some(CompactTokenView::Open("figcaption", _))) {
                    caption.append(&mut parser.blocks_in("figcaption")?);
                } else {
                    parser.block(&mut content)?;
                }
            }
            Ok((content, caption))
        })?;
        let caption = Caption {
            short: None,
            long: caption,
        };
        out.push(Block::figure(attr, caption, content));
        Ok(())
    }

    pub(super) fn pre(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(_, pre_range)) = self.peek() else {
            return Err(Stop::Fail);
        };
        let code = match self.view_at(self.pos + 1) {
            Some(CompactTokenView::Open("code", code_range)) => Some(code_range),
            _ => None,
        };
        let Some(code_range) = code else {
            // Without a `code` element first, the content is read as blocks.
            // White space stays: see `TextMode::Pre`.
            let was = std::mem::replace(&mut self.mode, TextMode::Pre);
            let content = self.blocks_in("pre");
            self.mode = was;
            out.append(&mut content?);
            return Ok(());
        };
        let clean = clean_attributes_iter(
            self.raw_attrs_iter(pre_range)
                .chain(self.raw_attrs_iter(code_range)),
        );
        let mut attr = to_attr(&clean);
        for class in &mut attr.classes {
            if let Some(language) = class.strip_prefix("language-") {
                *class = weavon_ast::Text::new(language);
            }
        }
        let end = self.element_end("pre");
        let slice = self.tokens.tokens.get(self.pos..end).unwrap_or_default();
        let cap: usize = slice
            .iter()
            .filter(|tok| tok.kind() == CompactKind::Text)
            .map(|tok| self.tokens.resolve(self.input, tok.text).len())
            .sum();
        let mut text = Text::with_capacity(cap);
        for tok in slice {
            match tok.kind() {
                CompactKind::Text => text.push_str(self.tokens.resolve(self.input, tok.text)),
                CompactKind::Open if self.tokens.resolve(self.input, tok.text) == "br" => {
                    text.push('\n');
                }
                _ => {}
            }
        }
        if text.ends_with('\n') {
            text.pop();
        }
        self.pos = end;
        out.push(Block::code_block(attr, text));
        Ok(())
    }

    pub(super) fn list(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let Some(CompactTokenView::Open(name, attr_range)) = self.peek() else {
            return Err(Stop::Fail);
        };
        let ordered = name == "ol";
        let list_attr = if ordered {
            if attr_range.is_empty() {
                weavon_ast::ListAttributes::default()
            } else {
                list_attributes(&self.clean_attrs(attr_range))
            }
        } else {
            weavon_ast::ListAttributes::default()
        };
        let items = self.nested(|parser| {
            parser.pos += 1;
            let mut items: Vec<Vec<Block>> = Vec::new();
            while !parser.ends(name) {
                parser.step()?;
                match parser.peek() {
                    Some(CompactTokenView::Open("li", item_range)) => {
                        let start = parser.pos;
                        let item = parser.list_item(item_range)?;
                        parser.record_span(Some(weavon_core::NodeKind::Item), start);
                        items.push(item);
                    }
                    Some(CompactTokenView::Text(text)) if is_blank(text) => parser.pos += 1,
                    Some(CompactTokenView::Comment(_)) => parser.pos += 1,
                    Some(CompactTokenView::Close(_)) => return Err(Stop::Fail),
                    _ => {
                        let mut blocks = Vec::new();
                        parser.block(&mut blocks)?;
                        match items.last_mut() {
                            Some(last) => last.append(&mut blocks),
                            None if !blocks.is_empty() => items.push(blocks),
                            None => {}
                        }
                    }
                }
            }
            if parser.ended_at_eof {
                return Err(Stop::Fail);
            }
            Ok(items)
        })?;
        let items = items
            .into_iter()
            .map(|item| fix_plains(item, true))
            .collect();
        out.push(if ordered {
            Block::ordered_list(list_attr, items)
        } else {
            Block::BulletList(items)
        });
        Ok(())
    }

    fn list_item(&mut self, attr_range: AttrRange) -> Parse<Vec<Block>> {
        if attr_range.is_empty()
            && self.spans.is_none()
            && self.depth < self.max_depth
            && let Some(&t1) = self.tokens.tokens.get(self.pos + 1)
            && t1.kind() == CompactKind::Text
            && let Some(&t2) = self.tokens.tokens.get(self.pos + 2)
            && t2.kind() == CompactKind::Close
            && self.tokens.resolve(self.input, t2.text) == "li"
        {
            let text = self.tokens.resolve(self.input, t1.text);
            if let Some((_, items, _)) = plain_words_trimmed_edges(text, self.mode, self.extensions)
            {
                self.step()?;
                self.furthest_failure = self.furthest_failure.max(self.pos + 1);
                self.ended_at_eof = false;
                self.pos += 3;
                return Ok(if items.is_empty() {
                    Vec::new()
                } else {
                    vec![Block::Plain(items)]
                });
            }
        }
        let was = std::mem::replace(&mut self.in_list_item, true);
        let content = self.blocks_in("li");
        self.in_list_item = was;
        let mut content = content?;
        if attr_range.is_empty() {
            return Ok(content);
        }
        let id = Text::new(attribute(&self.clean_attrs(attr_range), "id").unwrap_or_default());
        if id.is_empty() {
            return Ok(content);
        }
        let attr = Attr::new(id, Vec::new(), Vec::new());
        match content.first_mut() {
            Some(Block::Plain(inlines)) => {
                let inner = std::mem::take(inlines);
                inlines.push(Inline::span(attr, inner));
                Ok(content)
            }
            _ => Ok(vec![Block::div(attr, content)]),
        }
    }

    pub(super) fn definition_list(&mut self, out: &mut Vec<Block>) -> Parse<()> {
        let mut visited: Vec<usize> = Vec::new();
        let items = self.nested(|parser| parser.definition_items(&mut visited));
        if items == Err(Stop::Fail) {
            // The rest of a definition list does not depend on its open tag.
            // A later list that reaches one of these parts fails in the same way.
            for index in visited {
                if let Some(flags) = self.failed.get_mut(index) {
                    *flags |= FAILED_DEFINITION_PART;
                }
            }
        }
        out.push(Block::DefinitionList(items?));
        Ok(())
    }

    /// Returns true when an earlier definition list failed after it read
    /// the `dt` or `dd` element at the current token.
    fn definition_part_failed(&mut self, visited: &mut Vec<usize>) -> bool {
        visited.push(self.pos);
        self.failed
            .get(self.pos)
            .is_some_and(|flags| flags & FAILED_DEFINITION_PART != 0)
    }

    fn definition_items(&mut self, visited: &mut Vec<usize>) -> Parse<Vec<DefinitionItem>> {
        self.pos += 1;
        let mut items: Vec<DefinitionItem> = Vec::new();
        loop {
            if self.ends_definition_list() {
                return Ok(items);
            }
            self.skip_to_definition_part();
            let mut term_exact: Option<Vec<Inline>> = None;
            let mut term: Option<Inlines> = None;
            let mut terms = 0usize;
            while self.at_open("dt") {
                if let Err(stop) = self.step() {
                    if let Some(t) = term {
                        self.recycle_inlines(t);
                    }
                    return Err(stop);
                }
                if self.definition_part_failed(visited) {
                    if let Some(t) = term {
                        self.recycle_inlines(t);
                    }
                    return Err(Stop::Fail);
                }
                if terms == 0 {
                    term_exact = Some(self.inlines_in_trimmed_exact("dt")?);
                } else {
                    let t =
                        term.get_or_insert_with(|| Inlines(term_exact.take().unwrap_or_default()));
                    let mut part = match self.inlines_in("dt") {
                        Ok(part) => part,
                        Err(stop) => {
                            if let Some(t) = term {
                                self.recycle_inlines(t);
                            }
                            return Err(stop);
                        }
                    };
                    while matches!(part.0.last(), Some(Inline::Space | Inline::SoftBreak)) {
                        part.0.pop();
                    }
                    let lead = part
                        .0
                        .iter()
                        .take_while(|inline| matches!(inline, Inline::Space | Inline::SoftBreak))
                        .count();
                    if lead > 0 {
                        part.0.drain(..lead);
                    }
                    t.0.push(Inline::LineBreak);
                    t.append_from(&mut part);
                    self.recycle_inlines(part);
                }
                terms += 1;
                self.skip_to_definition_part();
            }
            if terms == 0 {
                return Err(Stop::Fail);
            }
            let mut definitions = Vec::new();
            while self.at_open("dd") {
                if let Err(stop) = self.step() {
                    if let Some(t) = term {
                        self.recycle_inlines(t);
                    }
                    return Err(stop);
                }
                if self.definition_part_failed(visited) {
                    if let Some(t) = term {
                        self.recycle_inlines(t);
                    }
                    return Err(Stop::Fail);
                }
                let fast_dd = if self.spans.is_none()
                    && self.depth < self.max_depth
                    && let Some(&t1) = self.tokens.tokens.get(self.pos + 1)
                    && t1.kind() == CompactKind::Text
                    && let Some(&t2) = self.tokens.tokens.get(self.pos + 2)
                    && t2.kind() == CompactKind::Close
                    && self.tokens.resolve(self.input, t2.text) == "dd"
                {
                    let text = self.tokens.resolve(self.input, t1.text);
                    plain_words_trimmed_edges(text, self.mode, self.extensions)
                        .map(|(_, items, _)| items)
                } else {
                    None
                };
                if let Some(items) = fast_dd {
                    if let Err(stop) = self.step() {
                        if let Some(t) = term {
                            self.recycle_inlines(t);
                        }
                        return Err(stop);
                    }
                    self.furthest_failure = self.furthest_failure.max(self.pos + 1);
                    self.ended_at_eof = false;
                    self.pos += 3;
                    definitions.push(if items.is_empty() {
                        Vec::new()
                    } else {
                        vec![Block::Plain(items)]
                    });
                } else {
                    let content = match self.blocks_in("dd") {
                        Ok(content) => content,
                        Err(stop) => {
                            if let Some(t) = term {
                                self.recycle_inlines(t);
                            }
                            return Err(stop);
                        }
                    };
                    definitions.push(fix_plains(content, true));
                }
                self.skip_to_definition_part();
            }
            if definitions.is_empty() {
                if let Some(t) = term {
                    self.recycle_inlines(t);
                }
                return Err(Stop::Fail);
            }
            let exact_term = match term {
                Some(t) => self.finish_inlines(t),
                None => term_exact.unwrap_or_default(),
            };
            items.push((exact_term, definitions));
        }
    }

    /// Returns true at the end of the input or at the close tag of a
    /// definition list, which it consumes.
    fn ends_definition_list(&mut self) -> bool {
        match self.peek() {
            Some(CompactTokenView::Close("dl")) => {
                self.pos += 1;
                true
            }
            _ => false,
        }
    }

    fn at_open(&self, tag: &str) -> bool {
        matches!(self.peek(), Some(CompactTokenView::Open(name, _)) if name == tag)
    }

    /// Moves to the next `dt` or `dd` open tag or to the `dl` close tag.
    fn skip_to_definition_part(&mut self) {
        if self.next_definition_part.is_empty() {
            let tokens = &self.tokens.tokens;
            let scan_end = self.pos.saturating_add(16).min(tokens.len());
            for (offset, tok) in tokens[self.pos..scan_end].iter().enumerate() {
                let is_part = match tok.kind() {
                    CompactKind::Open => {
                        matches!(self.tokens.resolve(self.input, tok.text), "dt" | "dd")
                    }
                    CompactKind::Close => self.tokens.resolve(self.input, tok.text) == "dl",
                    _ => false,
                };
                if is_part {
                    self.pos += offset;
                    return;
                }
            }
            if scan_end == tokens.len() {
                self.pos = tokens.len();
                return;
            }
            self.next_definition_part = next_definition_parts(self.input, self.tokens);
        }
        if let Some(&next) = self.next_definition_part.get(self.pos) {
            self.pos = next;
        }
    }
}

/// Makes each `Plain` a `Para` when the list has a block that needs a
/// paragraph next to it, as Pandoc does for the document, a block quote, a
/// list item and a definition.
pub(crate) fn fix_plains(mut blocks: Vec<Block>, in_list: bool) -> Vec<Block> {
    let needs_paragraphs = blocks.iter().any(|block| match block {
        Block::Para(_) | Block::CodeBlock(..) | Block::Header(..) | Block::BlockQuote(_) => true,
        Block::BulletList(_) | Block::OrderedList(..) | Block::DefinitionList(_) => !in_list,
        _ => false,
    });
    if needs_paragraphs {
        for block in &mut blocks {
            if let Block::Plain(inlines) = block {
                *block = Block::Para(std::mem::take(inlines));
            }
        }
    }
    blocks
}

/// The attributes of an ordered list: the start number and the number style.
fn list_attributes(clean: &[(&str, &str)]) -> ListAttributes {
    let start = attribute(clean, "start")
        .and_then(read_integer)
        .unwrap_or(1);
    let from_type = attribute(clean, "type").and_then(|kind| match kind {
        "1" => Some(ListNumberStyle::Decimal),
        "a" => Some(ListNumberStyle::LowerAlpha),
        "A" => Some(ListNumberStyle::UpperAlpha),
        "i" => Some(ListNumberStyle::LowerRoman),
        "I" => Some(ListNumberStyle::UpperRoman),
        _ => None,
    });
    let from_class = || {
        attribute(clean, "class")
            .unwrap_or_default()
            .split_whitespace()
            .find_map(style_from_name)
    };
    let from_style = || {
        attribute(clean, "style")
            .and_then(|style| {
                style_property(style, "list-style-type")
                    .or_else(|| style_property(style, "list-style"))
            })
            .and_then(|name| style_from_name(&name))
    };
    ListAttributes {
        start,
        style: from_type
            .or_else(from_class)
            .or_else(from_style)
            .unwrap_or(ListNumberStyle::DefaultStyle),
        delim: ListNumberDelim::DefaultDelim,
    }
}

fn style_from_name(name: &str) -> Option<ListNumberStyle> {
    match name {
        "decimal" => Some(ListNumberStyle::Decimal),
        "lower-alpha" => Some(ListNumberStyle::LowerAlpha),
        "upper-alpha" => Some(ListNumberStyle::UpperAlpha),
        "lower-roman" => Some(ListNumberStyle::LowerRoman),
        "upper-roman" => Some(ListNumberStyle::UpperRoman),
        _ => None,
    }
}
