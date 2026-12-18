use super::*;

const XLINK: &str = "http://www.w3.org/1999/xlink";

impl<'a> Read<'a, '_> {
    pub(crate) fn blocks(
        &mut self,
        nodes: &'a [Node],
        level: i64,
        depth: usize,
    ) -> Result<Vec<Block>> {
        self.blocks_skipping(nodes, level, depth, &[])
    }

    pub(super) fn blocks_skipping(
        &mut self,
        nodes: &'a [Node],
        level: i64,
        depth: usize,
        skip: &[&str],
    ) -> Result<Vec<Block>> {
        struct Frame<'a, 's> {
            nodes: std::slice::Iter<'a, Node>,
            level: i64,
            depth: usize,
            skip: &'s [&'s str],
            previous_base: i64,
            section: Option<Attr>,
            plain: Vec<Inline>,
            out: Vec<Block>,
        }
        let mut stack = vec![Frame {
            nodes: nodes.iter(),
            level,
            depth,
            skip,
            previous_base: self.section_base,
            section: None,
            plain: Vec::new(),
            out: Vec::new(),
        }];
        while let Some(frame) = stack.last_mut() {
            let Some(node) = frame.nodes.next() else {
                let Some(mut finished) = stack.pop() else {
                    break;
                };
                flush_plain(&mut finished.plain, &mut finished.out);
                self.section_base = finished.previous_base;
                if let Some(parent) = stack.last_mut() {
                    if let Some(section) = finished.section {
                        parent.out.push(Block::div(section, finished.out));
                    } else {
                        parent.out.extend(finished.out);
                    }
                } else {
                    return Ok(finished.out);
                }
                continue;
            };
            self.check(frame.depth)?;
            let Node::Element(el) = node else {
                if let Node::Text(value) = node {
                    text(&mut frame.plain, value, self.dialect != Dialect::Fb2);
                }
                continue;
            };
            let tag = name(el);
            if frame.skip.contains(&tag) {
                continue;
            }
            flush_plain(&mut frame.plain, &mut frame.out);
            let depth = frame.depth + 1;
            let level = frame.level;
            let previous_base = self.section_base;
            let (section, inner_level, skip) = if self.dialect == Dialect::Fb2 && tag == "section" {
                let mut a = id(el);
                a.classes.push(weavon_core::shared::text_from("section"));
                (Some(a), level + 1, &[][..])
            } else if self.dialect != Dialect::Fb2 && self.is_section(tag) {
                let (_, level) = self.section_start(el, level, depth, &mut frame.out)?;
                (None, level, SECTION_SKIP)
            } else {
                self.block(el, level, depth, &mut frame.out)?;
                continue;
            };
            stack.push(Frame {
                nodes: el.children.iter(),
                level: inner_level,
                depth,
                skip,
                previous_base,
                section,
                plain: Vec::new(),
                out: Vec::new(),
            });
        }
        Ok(Vec::new())
    }

    pub(super) fn enter(&mut self) -> Result<()> {
        if self.call_depth == self.depth {
            return Err(crate::BoxError::from(limit_error(
                "XML conversion call depth",
                self.depth,
            )));
        }
        self.call_depth += 1;
        Ok(())
    }

    fn block(
        &mut self,
        el: &'a Element,
        level: i64,
        depth: usize,
        out: &mut Vec<Block>,
    ) -> Result<()> {
        self.enter()?;
        let result = self.convert_block(el, level, depth, out);
        self.call_depth -= 1;
        result
    }

    fn convert_block(
        &mut self,
        el: &'a Element,
        level: i64,
        depth: usize,
        out: &mut Vec<Block>,
    ) -> Result<()> {
        if self.dialect == Dialect::Fb2 {
            return self.fb2_block(el, level, depth, out);
        }
        let docbook = self.dialect.docbook();
        let tag = name(el);
        if tag == "p" && attr(el, "specific-use") == "wrapper" {
            return self.container_children(el, level, depth, out);
        }
        let paragraph = match (tag, docbook) {
            ("p", false) => Some(InlineContainer::JatsParagraph),
            ("para", true) => Some(InlineContainer::DocBookParagraph),
            _ => None,
        };
        if let Some(container) = paragraph
            && el
                .elements()
                .any(|child| container.is_block(child) || self.supplement_href(child).is_some())
        {
            return self.split_children(el, level, depth, out, container);
        }
        // Keep the conversion frame small for elements that contain child blocks.
        let convert: fn(&mut Self, &'a Element, i64, usize) -> Result<Block> = match tag {
            "para" | "simpara" | "p" | "bibliomisc" => {
                |state, el, _, depth| Ok(Block::Para(state.inlines(&el.children, depth)?))
            }
            "blockquote" | "disp-quote" | "epigraph" => Self::quote,
            "itemizedlist" | "orderedlist" | "list" | "simplelist" | "calloutlist"
            | "procedure" | "substeps" => Self::list,
            "abstract" if docbook => |state, el, level, depth| {
                Ok(Block::BlockQuote(state.blocks(
                    &el.children,
                    level,
                    depth,
                )?))
            },
            "disp-formula" if !docbook => Self::display_formula,
            "equation" | "informalequation" if docbook => |state, el, _, _| {
                let equation = Block::Para(state.docbook_equation(el));
                Ok(if name(el) == "informalequation" {
                    Block::div(docbook::element_attr(el), vec![equation])
                } else {
                    equation
                })
            },
            "variablelist" | "def-list" | "glosslist" => Self::definitions,
            "table" | "informaltable" => {
                |state, el, level, depth| crate::table::read(state, el, level, depth)
            }
            "figure" | "informalfigure" | "fig" => Self::figure,
            "table-wrap" | "caption" | "note" | "tip" | "caution" | "warning" | "important" => {
                Self::captioned_div
            }
            "example" | "informalexample" | "formalpara" | "sidebar" if docbook => Self::titled_div,
            "question" | "answer" if docbook => return self.question_answer(el, level, depth, out),
            _ => {
                if self.other_block(el, level, depth, out)? {
                    return Ok(());
                }
                return self.container_children(el, level, depth, out);
            }
        };
        let block = convert(self, el, level, depth)?;
        let block = if docbook
            && let Some(role) = el.attr_local("role")
            && (weavon_ast::is_name!(
                tag,
                "para" | "simpara" | "blockquote" | "abstract" | "equation"
            ) || matches!(tag, "orderedlist" | "itemizedlist")
                && el.child_local("title").is_none())
        {
            Block::div(docbook::role_wrapper(role), vec![block])
        } else {
            block
        };
        out.push(block);
        Ok(())
    }

    fn display_formula(&mut self, el: &'a Element, level: i64, depth: usize) -> Result<Block> {
        let mut content = self.blocks_skipping(
            &el.children,
            level,
            depth,
            &["label", "alternatives", "tex-math", "math"],
        )?;
        if let Some(math) = self.math(el) {
            content.push(Block::Para(vec![math]));
        }
        Ok(Block::div(class("disp-formula"), content))
    }

    fn captioned_div(&mut self, el: &'a Element, level: i64, depth: usize) -> Result<Block> {
        let tag = name(el);
        let docbook = self.dialect.docbook();
        let mut attributes = id(el);
        attributes.classes.push(weavon_core::shared::text_from(tag));
        let mut children = Vec::new();
        if docbook {
            let title = if let Some(title) = el.child_local("title") {
                self.inlines(&title.children, depth)?
            } else {
                Vec::new()
            };
            children.push(docbook::title_div(title));
        }
        children.extend(self.blocks_skipping(
            &el.children,
            if tag == "caption" { 6 } else { level },
            depth,
            if tag == "caption" && !docbook {
                &["label"]
            } else {
                &["label", "title"]
            },
        )?);
        Ok(Block::div(attributes, children))
    }

    #[inline(never)]
    fn other_block(
        &mut self,
        el: &'a Element,
        level: i64,
        depth: usize,
        out: &mut Vec<Block>,
    ) -> Result<bool> {
        let docbook = self.dialect.docbook();
        let tag = name(el);
        if let Some(href) = self.supplement_href(el) {
            let mut label = match el.child_local("label") {
                Some(label) => self.inlines(&label.children, depth)?,
                None => Vec::new(),
            };
            if label.is_empty() {
                label.push(Inline::Str(href.into()));
            }
            let title = el.attr(XLINK, "title").unwrap_or_default();
            let link = Inline::link(Attr::default(), label, Target::new(href, title));
            let mut children = vec![Block::Para(vec![link])];
            children.extend(self.blocks_skipping(
                &el.children,
                level,
                depth,
                &["label", "title"],
            )?);
            out.push(Block::div(id(el), children));
            return Ok(true);
        }
        let block = match tag {
            "info" | "articleinfo" | "bookinfo" if docbook => {
                self.docbook_meta(el, depth)?;
                return Ok(true);
            }
            "article-meta" | "book-meta" | "book-part-meta" if !docbook => {
                self.jats_meta(el, depth)?;
                return Ok(true);
            }
            "title" if !docbook => {
                if attr(el, "suppress") == "yes" {
                    return Ok(true);
                }
                Block::header(
                    weavon_data::parse_i64(attr(el, "display-as")).unwrap_or(level),
                    id(el),
                    self.inlines(&el.children, depth)?,
                )
            }
            "programlisting" | "screen" | "synopsis" | "preformat" | "code" => code_block(el),
            "mediaobject" if docbook => {
                let Some(image) = self.image(el, depth)? else {
                    return Ok(true);
                };
                Block::Para(vec![image])
            }
            "graphic" if !docbook => {
                if let Some(image) = self.image(el, depth)? {
                    Block::Para(vec![image])
                } else {
                    return Ok(true);
                }
            }
            "alternatives" if !docbook => {
                if el
                    .elements()
                    .any(|child| matches!(name(child), "graphic" | "table"))
                {
                    return Ok(false);
                }
                if let Some(math) = self.math(el) {
                    Block::Para(vec![math])
                } else {
                    self.inline_block(el, depth, out)?;
                    return Ok(true);
                }
            }
            "bridgehead" if docbook => {
                Block::Para(vec![Inline::Strong(self.inlines(&el.children, depth)?)])
            }
            "literallayout" if docbook => self.literal_layout(el, depth)?,
            "ref-list" if !docbook => {
                self.references(el, depth, out)?;
                return Ok(true);
            }
            "label" | "fn-group" | "titleabbrev" | "indexterm" | "processing-meta" | "title"
            | "include" => return Ok(true),
            _ if is_inline_element(tag, docbook) => {
                self.inline_block(el, depth, out)?;
                return Ok(true);
            }
            _ => return Ok(false),
        };
        out.push(block);
        Ok(true)
    }

    fn supplement_href(&self, el: &'a Element) -> Option<&'a str> {
        (name(el) == "supplementary-material"
            && self.dialect.jats()
            && self.context.compat_mode().is_native())
        .then(|| el.attr(XLINK, "href"))
        .flatten()
        .filter(|href| !href.trim().is_empty())
    }

    fn inline_block(&mut self, el: &'a Element, depth: usize, out: &mut Vec<Block>) -> Result<()> {
        let mut lines = Vec::new();
        self.inline(el, depth, &mut lines)?;
        flush_plain(&mut lines, out);
        Ok(())
    }

    fn container_children(
        &mut self,
        el: &'a Element,
        level: i64,
        depth: usize,
        out: &mut Vec<Block>,
    ) -> Result<()> {
        let previous = self.section_base;
        let (level, skip) = match name(el) {
            tag if self.is_section(tag) => {
                let (_, inner_level) = self.section_start(el, level, depth, out)?;
                (inner_level, SECTION_SKIP)
            }
            tag @ ("article" | "book") if self.dialect.docbook() => {
                self.docbook_meta(el, depth)?;
                let level = if tag == "book" && el.child_local("part").is_some() {
                    level + 1
                } else {
                    level
                };
                (
                    level,
                    &["title", "subtitle", "info", "articleinfo", "bookinfo"][..],
                )
            }
            "front" => {
                if let Some(meta) = el.child_local("article-meta") {
                    self.jats_meta(meta, depth)?;
                }
                (level, &["article-meta", "journal-meta"][..])
            }
            "book-part" | "front-matter-part" => (level + 1, &[][..]),
            "book-back" if self.dialect.jats() => (
                level + i64::from(el.child_local("title").is_none()),
                &["title"][..],
            ),
            "supplementary-material" | "boxed-text" | "sec-meta" if self.dialect.jats() => {
                (level, &["label", "title"][..])
            }
            "collection-meta" => (level, &["title-group"][..]),
            _ => (level, &[][..]),
        };
        let children = self.blocks_skipping(&el.children, level, depth, skip);
        self.section_base = previous;
        out.extend(children?);
        Ok(())
    }

    pub(crate) fn cell_blocks(
        &mut self,
        el: &'a Element,
        level: i64,
        depth: usize,
    ) -> Result<Vec<Block>> {
        let mut out = Vec::new();
        self.split_children(el, level, depth, &mut out, InlineContainer::TableCell)?;
        Ok(out)
    }

    fn split_children(
        &mut self,
        el: &'a Element,
        level: i64,
        depth: usize,
        out: &mut Vec<Block>,
        container: InlineContainer,
    ) -> Result<()> {
        let inline_block = match container {
            InlineContainer::TableCell => Block::Plain,
            InlineContainer::DocBookParagraph | InlineContainer::JatsParagraph => Block::Para,
        };
        let mut start = 0;
        for (index, node) in el.children.iter().enumerate() {
            if let Node::Element(child) = node
                && (container.is_block(child) || self.supplement_href(child).is_some())
            {
                let inlines =
                    self.inlines(el.children.get(start..index).unwrap_or_default(), depth)?;
                if !inlines.is_empty() {
                    out.push(inline_block(inlines));
                }
                self.check(depth)?;
                self.block(child, level, depth + 1, out)?;
                start = index + 1;
            }
        }
        let inlines = self.inlines(el.children.get(start..).unwrap_or_default(), depth)?;
        if !inlines.is_empty() {
            out.push(inline_block(inlines));
        }
        Ok(())
    }

    fn is_section(&self, name: &str) -> bool {
        weavon_data::cold::contains_line(weavon_data::cold::XMLF_SECTIONS, name)
            || self.dialect.jats()
                && weavon_ast::is_name!(name, "back" | "ack" | "app" | "app-group")
            || self.dialect.docbook() && name == "qandadiv"
    }

    fn section_start(
        &mut self,
        el: &'a Element,
        level: i64,
        depth: usize,
        out: &mut Vec<Block>,
    ) -> Result<(i64, i64)> {
        let tag = name(el);
        let docbook = self.dialect.docbook();
        let level = if docbook && tag == "part" {
            1
        } else if docbook
            && let Some(number) = tag
                .strip_prefix("sect")
                .or_else(|| tag.strip_prefix("refsect"))
            && let Some(number) = weavon_data::parse_i64(number)
        {
            self.section_base.saturating_add(number)
        } else {
            level
        };
        let title = el
            .child_local("title")
            .or_else(|| el.child_local("info")?.child_local("title"))
            .or_else(|| el.child_local("index-title-group")?.child_local("title"))
            .or_else(|| el.child_local("toc-title-group")?.child_local("title"));
        if let Some(title) = title {
            if attr(title, "suppress") != "yes" {
                out.push(Block::header(
                    weavon_data::parse_i64(attr(title, "display-as")).unwrap_or(level),
                    heading_attr(el, docbook),
                    self.inlines(&title.children, depth)?,
                ));
            }
        } else if docbook {
            out.push(Block::header(level, heading_attr(el, docbook), Vec::new()));
        } else if weavon_ast::is_name!(tag, "dedication" | "foreword" | "preface") {
            let mut title = tag.to_owned();
            if let Some(first) = title.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            out.push(Block::header(level, id(el), words(&title)));
        }
        let previous = self.section_base;
        if docbook && matches!(tag, "chapter" | "appendix") {
            self.section_base = level;
        }
        Ok((previous, level.saturating_add(1)))
    }

    fn quote(&mut self, el: &'a Element, level: i64, depth: usize) -> Result<Block> {
        let docbook = self.dialect.docbook();
        let key = if docbook { "attribution" } else { "attrib" };
        let skip = [key, "title"];
        let mut blocks = self.blocks_skipping(
            &el.children,
            level,
            depth,
            if docbook { &skip } else { &skip[1..] },
        )?;
        if let Some(attribution) = el.child_local(key) {
            let mut label = vec![Inline::Str(weavon_core::shared::text_from("— "))];
            append(&mut label, self.inlines(&attribution.children, depth)?);
            blocks.push(Block::Para(label));
        }
        Ok(Block::BlockQuote(blocks))
    }

    fn list(&mut self, el: &'a Element, level: i64, depth: usize) -> Result<Block> {
        let tag = name(el);
        let typ = attr(el, "list-type");
        let mut items = Vec::new();
        for child in el.elements().filter(|child| {
            weavon_ast::is_name!(
                name(child),
                "listitem" | "list-item" | "member" | "callout" | "step"
            )
        }) {
            self.check(depth)?;
            let mut item = self.blocks_skipping(&child.children, level, depth + 1, &["label"])?;
            if attr(el, "spacing") == "compact" {
                for block in &mut item {
                    if let Block::Para(lines) = block {
                        *block = Block::Plain(std::mem::take(lines));
                    }
                }
            }
            items.push(item);
        }
        let jats_style = style(typ);
        let list = if weavon_ast::is_name!(tag, "orderedlist" | "procedure" | "substeps")
            || jats_style != ListNumberStyle::DefaultStyle
        {
            Block::ordered_list(
                ListAttributes {
                    start: weavon_data::parse_i64(attr(el, "startingnumber")).unwrap_or(1),
                    style: if typ == "order" {
                        ListNumberStyle::DefaultStyle
                    } else if self.dialect.jats() {
                        jats_style
                    } else {
                        match style(attr(el, "numeration")) {
                            ListNumberStyle::DefaultStyle if tag == "orderedlist" => {
                                ListNumberStyle::Decimal
                            }
                            other => other,
                        }
                    },
                    delim: ListNumberDelim::DefaultDelim,
                },
                items,
            )
        } else {
            Block::BulletList(items)
        };
        if self.dialect.docbook()
            && !matches!(tag, "procedure" | "substeps")
            && let Some(title) = el.child_local("title")
        {
            let mut attributes = docbook::element_attr(el);
            attributes.classes.clear();
            let title = docbook::title_div(self.inlines(&title.children, depth)?);
            Ok(Block::div(attributes, vec![title, list]))
        } else {
            Ok(list)
        }
    }

    fn definitions(&mut self, el: &'a Element, level: i64, depth: usize) -> Result<Block> {
        let mut items = Vec::new();
        let term_tag = if name(el) == "glosslist" {
            "glossterm"
        } else {
            "term"
        };
        for entry in el
            .elements()
            .filter(|el| weavon_ast::is_name!(name(el), "varlistentry" | "def-item" | "glossentry"))
        {
            let mut terms = Vec::new();
            for term in entry.children_local(term_tag) {
                let term = self.inlines(&term.children, depth)?;
                if self.dialect.docbook() {
                    if !terms.is_empty() {
                        append(
                            &mut terms,
                            [Inline::Str(weavon_core::shared::text_from("; "))],
                        );
                    }
                    append(&mut terms, term);
                } else {
                    if !terms.is_empty() {
                        terms.extend([
                            Inline::Str(weavon_core::shared::text_from(",")),
                            Inline::Space,
                        ]);
                    }
                    terms.extend(term);
                }
            }
            let mut definitions = Vec::new();
            for def in entry
                .elements()
                .filter(|el| weavon_ast::is_name!(name(el), "def" | "listitem" | "glossdef"))
            {
                definitions.push(self.blocks(&def.children, level, depth)?);
            }
            items.push((terms, definitions));
        }
        Ok(Block::DefinitionList(items))
    }

    fn figure(&mut self, el: &'a Element, level: i64, depth: usize) -> Result<Block> {
        let docbook = self.dialect.docbook();
        let mut caption = Caption::default();
        if let Some(title) = el.child_local(if docbook { "title" } else { "caption" }) {
            let contents = if docbook {
                self.inlines(&title.children, depth)?
            } else {
                self.join_inlines(title.elements(), depth)?
            };
            caption.long.push(Block::Plain(contents));
        }
        let mut body = Vec::new();
        for child in el.elements() {
            match name(child) {
                "title" | "caption" | "label" => {}
                "mediaobject" if docbook => {
                    if let Some(image) = self.image(child, depth)? {
                        body.push(Block::Plain(vec![image]));
                    }
                }
                "graphic" | "alternatives" if !docbook => {
                    for graphic in (name(child) == "graphic")
                        .then_some(child)
                        .into_iter()
                        .chain(child.children_local("graphic"))
                    {
                        if let Some(image) = self.image(graphic, depth)? {
                            body.push(Block::Para(vec![image]));
                        }
                    }
                }
                "legend" => body.extend(self.blocks(&child.children, level, depth)?),
                _ => {
                    self.check(depth)?;
                    self.block(child, level, depth + 1, &mut body)?;
                }
            }
        }
        Ok(Block::figure(id(el), caption, body))
    }

    pub(super) fn join_inlines(
        &mut self,
        mut elements: impl Iterator<Item = &'a Element>,
        depth: usize,
    ) -> Result<Vec<Inline>> {
        self.join_inlines_dyn(&mut elements, depth)
    }

    #[inline(never)]
    fn join_inlines_dyn(
        &mut self,
        elements: &mut dyn Iterator<Item = &'a Element>,
        depth: usize,
    ) -> Result<Vec<Inline>> {
        let mut lines = Vec::new();
        for child in elements {
            let line = self.inlines(&child.children, depth)?;
            if !lines.is_empty() {
                lines.push(Inline::LineBreak);
            }
            lines.extend(line);
        }
        Ok(lines)
    }
}

const SECTION_SKIP: &[&str] = &[
    "title",
    "titleabbrev",
    "info",
    "label",
    "index-title-group",
    "toc-title-group",
];

pub(super) fn code_block(el: &Element) -> Block {
    let mut attributes = id(el);
    if let Some(language) = el.attr_local("language") {
        attributes
            .classes
            .push(weavon_core::shared::text_from(language));
    }
    if attr(el, "linenumbering") == "numbered" {
        attributes
            .classes
            .push(weavon_core::shared::text_from("numberLines"));
    }
    let code = el.all_text();
    Block::code_block(
        attributes,
        weavon_core::shared::text_from(code.trim_matches('\n')),
    )
}

#[derive(Clone, Copy)]
enum InlineContainer {
    DocBookParagraph,
    JatsParagraph,
    TableCell,
}

impl InlineContainer {
    fn is_block(self, child: &Element) -> bool {
        match self {
            Self::DocBookParagraph => docbook_nested_block(child),
            Self::JatsParagraph => jats_nested_block(child),
            Self::TableCell => {
                jats_nested_block(child)
                    || weavon_ast::is_name!(
                        name(child),
                        "para"
                            | "simpara"
                            | "itemizedlist"
                            | "orderedlist"
                            | "blockquote"
                            | "informaltable"
                            | "table"
                    )
            }
        }
    }
}

fn docbook_nested_block(el: &Element) -> bool {
    weavon_data::cold::contains_line(weavon_data::cold::XMLF_DOCBOOK_NESTED, name(el))
}
