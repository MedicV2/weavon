use super::*;
use weavon_ast::slicing::SliceExt as _;

impl<'a> Read<'a, '_> {
    pub(crate) fn inlines(&mut self, nodes: &'a [Node], depth: usize) -> Result<Vec<Inline>> {
        let mut result = self.inline_content(nodes, depth)?;
        trim(&mut result);
        Ok(result)
    }

    pub(super) fn inline_content(
        &mut self,
        nodes: &'a [Node],
        depth: usize,
    ) -> Result<Vec<Inline>> {
        struct Frame<'a> {
            nodes: std::slice::Iter<'a, Node>,
            wrap: Option<fn(Vec<Inline>) -> Inline>,
            out: Vec<Inline>,
            depth: usize,
        }
        let mut stack = vec![Frame {
            nodes: nodes.iter(),
            wrap: None,
            out: Vec::new(),
            depth,
        }];
        while let Some(frame) = stack.last_mut() {
            match frame.nodes.next() {
                Some(node) => {
                    self.check(frame.depth)?;
                    match node {
                        Node::Text(value) if self.literal_layout => {
                            docbook::layout_text(&mut frame.out, value);
                        }
                        Node::Text(value) => {
                            text(&mut frame.out, value, self.dialect != Dialect::Fb2)
                        }
                        Node::Element(el) => {
                            let depth = frame.depth + 1;
                            if let Some(wrap) = inline_wrapper(el) {
                                stack.push(Frame {
                                    nodes: el.children.iter(),
                                    wrap: Some(wrap),
                                    out: Vec::new(),
                                    depth,
                                });
                            } else {
                                self.inline(el, depth, &mut frame.out)?;
                            }
                        }
                    }
                }
                None => {
                    let Some(finished) = stack.pop() else {
                        break;
                    };
                    let Some(parent) = stack.last_mut() else {
                        return Ok(finished.out);
                    };
                    if let Some(wrap) = finished.wrap {
                        let mut content = finished.out;
                        if self.dialect == Dialect::Fb2 {
                            trim(&mut content);
                        }
                        append(&mut parent.out, [wrap(content)]);
                    }
                }
            }
        }
        Ok(Vec::new())
    }

    pub(super) fn inline(
        &mut self,
        el: &'a Element,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        self.enter()?;
        let result = self.convert_inline(el, depth, out);
        self.call_depth -= 1;
        result
    }

    fn convert_inline(
        &mut self,
        el: &'a Element,
        depth: usize,
        out: &mut Vec<Inline>,
    ) -> Result<()> {
        let tag = name(el);
        let docbook = self.dialect.docbook();
        let item = match tag {
            "indexterm" if docbook => {
                let mut fields = Vec::new();
                for child in el.elements() {
                    fields.push((
                        weavon_core::shared::text_from(name(child)),
                        child.all_text(),
                    ));
                }
                Inline::span(
                    Attr::new(
                        "",
                        vec![weavon_core::shared::text_from("indexterm")],
                        fields,
                    ),
                    Vec::new(),
                )
            }
            "anchor" if docbook => Inline::span(id(el), Vec::new()),
            "phrase" if docbook && el.attr_local("role").is_some() => {
                let role = attr(el, "role");
                Inline::span(
                    Attr::new(
                        attr(el, "id"),
                        vec![weavon_core::shared::text_from(role)],
                        vec![(
                            weavon_core::shared::text_from("role"),
                            weavon_core::shared::text_from(role),
                        )],
                    ),
                    self.inline_content(&el.children, depth)?,
                )
            }
            "email" => {
                let addr = el.all_text();
                Inline::link(
                    Attr::default(),
                    words(&addr),
                    Target::new(weavon_data::concat2("mailto:", &addr), ""),
                )
            }
            "equation" | "informalequation" if docbook => {
                let math = self.docbook_equation(el);
                if let Some(role) = el.attr_local("role") {
                    out.push(Inline::span(docbook::role_wrapper(role), math));
                } else {
                    out.extend(math);
                }
                return Ok(());
            }
            "inlineequation" | "informalequation" | "equation" | "inline-formula"
            | "disp-formula" | "math" | "alternatives" => {
                if let Some(math) = self.math(el) {
                    math
                } else if let Some(image) = self.inline_formula_image(el, depth)? {
                    image
                } else {
                    return Ok(());
                }
            }
            "imagedata" | "inlinemediaobject" | "mediaobject" | "graphic" | "inline-graphic"
            | "image" => {
                if self.dialect == Dialect::Fb2 {
                    out.push(fb2::image(el, false));
                    return Ok(());
                }
                if let Some(image) = self.image(el, depth)? {
                    image
                } else {
                    return Ok(());
                }
            }
            "footnote" | "fn" => Inline::Note(self.blocks(&el.children, 1, depth)?),
            "xref" => self.xref(el, depth)?,
            "link" | "ulink" | "ext-link" | "uri" | "a" => self.link(el, depth)?,
            "sbr" | "break" | "br" if self.literal_layout => return Ok(()),
            "sbr" | "break" | "br" => Inline::LineBreak,
            "quote" if docbook => {
                let kind = if self.quote_depth.is_multiple_of(2) {
                    QuoteType::DoubleQuote
                } else {
                    QuoteType::SingleQuote
                };
                self.quote_depth += 1;
                let inlines = self.inline_content(&el.children, depth);
                self.quote_depth -= 1;
                Inline::Quoted(kind, inlines?)
            }
            "replaceable" if docbook => {
                append(out, [Inline::Str(weavon_core::shared::text_from("<"))]);
                append(out, self.inlines(&el.children, depth)?);
                append(out, [Inline::Str(weavon_core::shared::text_from(">"))]);
                return Ok(());
            }
            "simplelist" if docbook && attr(el, "type") == "inline" => {
                let mut first = true;
                for member in el.children_local("member") {
                    if !first {
                        append(
                            out,
                            [
                                Inline::Str(weavon_core::shared::text_from(",")),
                                Inline::Space,
                            ],
                        );
                    }
                    first = false;
                    append(out, self.inlines(&member.children, depth)?);
                }
                return Ok(());
            }
            "optional" if docbook => {
                append(out, [Inline::Str(weavon_core::shared::text_from("["))]);
                append(out, self.inline_content(&el.children, depth)?);
                append(out, [Inline::Str(weavon_core::shared::text_from("]"))]);
                return Ok(());
            }
            "citerefentry" if docbook => {
                let title = el
                    .child_local("refentrytitle")
                    .map(Element::all_text)
                    .unwrap_or_default();
                let volume = el
                    .child_local("manvolnum")
                    .map(Element::all_text)
                    .unwrap_or_default();
                Inline::code(
                    class("citerefentry"),
                    weavon_core::shared::text_owned(weavon_data::concat4(
                        &title, "(", &volume, ")",
                    )),
                )
            }
            _ if docbook && docbook_code(tag) => Inline::code(
                Attr::default(),
                weavon_core::shared::text_owned(docbook_literal(el)),
            ),
            "monospace" | "code" | "literal" => Inline::code(Attr::default(), el.all_text()),
            _ => {
                if let Some(wrap) = inline_wrapper(el) {
                    wrap(self.inline_content(&el.children, depth)?)
                } else {
                    append(out, self.inline_content(&el.children, depth)?);
                    return Ok(());
                }
            }
        };
        append(out, [item]);
        Ok(())
    }

    fn inline_formula_image(&mut self, el: &'a Element, depth: usize) -> Result<Option<Inline>> {
        if !self.dialect.jats()
            || name(el) != "inline-formula"
            || !self.context.compat_mode().is_native()
        {
            return Ok(None);
        }
        let graphic = el
            .children_local("inline-graphic")
            .chain(el.child_local("alternatives").into_iter().flat_map(|alt| {
                alt.children_local("inline-graphic")
                    .chain(alt.children_local("graphic"))
            }))
            .find(|graphic| !attr(graphic, "href").is_empty());
        let Some(graphic) = graphic else {
            return Ok(None);
        };
        let mut image = self.image(graphic, depth)?;
        if let Some(Inline::Image(image)) = &mut image
            && image.1.is_empty()
            && let Some(alt) = el.child_local("alt-text")
        {
            image.1 = self.inlines(&alt.children, depth)?;
        }
        Ok(image)
    }

    pub(super) fn math(&self, el: &Element) -> Option<Inline> {
        let formula = el.child_local("alternatives").unwrap_or(el);
        let math = if name(formula) == "math" {
            Some(formula)
        } else {
            formula.child_local("math")
        };
        let kind =
            if weavon_ast::is_name!(name(el), "disp-formula" | "informalequation" | "equation")
                || math.is_some_and(|math| attr(math, "display") == "block")
            {
                MathType::DisplayMath
            } else {
                MathType::InlineMath
            };
        let value = if let Some(tex) = formula
            .child_local("tex-math")
            .or_else(|| formula.child_local("mathphrase"))
        {
            let tex = tex.all_text();
            let tex = tex.trim();
            [("$$", "$$"), ("$", "$"), ("\\(", "\\)"), ("\\[", "\\]")]
                .iter()
                .find_map(|(left, right)| tex.strip_prefix(left)?.strip_suffix(right))
                .unwrap_or(tex)
                .trim()
                .into()
        } else {
            mathml_to_tex(math?, self.depth)?
        };
        Some(Inline::Math(kind, value.into()))
    }

    fn link(&mut self, el: &'a Element, depth: usize) -> Result<Inline> {
        let tag = name(el);
        let docbook = self.dialect.docbook();
        let mut label = if docbook || self.dialect.jats() {
            self.inline_content(&el.children, depth)?
        } else {
            self.inlines(&el.children, depth)?
        };
        const XLINK: &str = "http://www.w3.org/1999/xlink";
        let destination = match tag {
            "link" if docbook => Some((el.attr_local("href"), attr(el, "linkend"), "")),
            "ext-link" if self.dialect.jats() => Some((
                el.attr(XLINK, "href"),
                attr(el, "rid"),
                el.attr(XLINK, "title").unwrap_or_default(),
            )),
            _ => None,
        };
        if let Some((href, fragment, title)) = destination {
            let target = href.map_or_else(|| weavon_data::concat2("#", &*fragment), str::to_owned);
            if label.is_empty() {
                label.push(Inline::Str(target.clone().into()));
            }
            return Ok(Inline::link(id(el), label, Target::new(target, title)));
        }

        let href = el
            .attr_local("href")
            .or_else(|| el.attr_local("url"))
            .unwrap_or_default();
        let target = if let Some(linkend) = el.attr_local("linkend") {
            if label.is_empty() {
                label = self.docbook_label(el, linkend)?;
            }
            weavon_data::concat2("#", linkend)
        } else {
            if self.dialect == Dialect::Fb2
                && attr(el, "type") == "note"
                && let Some(key) = href.strip_prefix('#')
                && let Some(note) = self.note(key, depth)?
            {
                return Ok(note);
            }
            if href.is_empty() && tag == "uri" {
                el.all_text().into_string()
            } else {
                href.into()
            }
        };
        Ok(Inline::link(
            id(el),
            label,
            Target::new(target, attr(el, "title")),
        ))
    }

    fn xref(&mut self, el: &'a Element, depth: usize) -> Result<Inline> {
        let key = el
            .attr_local("linkend")
            .or_else(|| el.attr_local("rid"))
            .unwrap_or_default();
        if self.dialect.docbook() {
            return Ok(Inline::link(
                Attr::default(),
                self.docbook_label(el, key)?,
                Target::new(weavon_data::concat2("#", key), ""),
            ));
        }
        let typ = attr(el, "ref-type");
        let mut label = self.inlines(&el.children, depth)?;
        if typ == "bibr" {
            let citations = key
                .split_whitespace()
                .map(|id| Citation {
                    id: weavon_core::shared::text_from(id.strip_prefix("ref-").unwrap_or(id)),
                    prefix: Vec::new(),
                    suffix: Vec::new(),
                    mode: CitationMode::NormalCitation,
                    note_num: 0,
                    hash: 0,
                })
                .collect();
            return Ok(Inline::cite(citations, label));
        }
        if typ == "fn"
            && let Some(note) = self.note(key, depth)?
        {
            return Ok(note);
        }
        if label.is_empty() && self.id_element(key).is_none() {
            label.push(Inline::Str(weavon_core::shared::text_from("???")));
        }
        let mut attributes = id(el);
        if !typ.is_empty() {
            attributes.attributes.push((
                weavon_core::shared::text_from("ref-type"),
                weavon_core::shared::text_from(typ),
            ));
        }
        Ok(Inline::link(
            attributes,
            label,
            Target::new(weavon_data::concat2("#", key), ""),
        ))
    }

    fn docbook_label(&mut self, el: &'a Element, key: &'a str) -> Result<Vec<Inline>> {
        let label_key = el.attr_local("endterm").unwrap_or(key);
        let explicit = el.attr_local("endterm").is_some();
        let idx = if let Some(idx) = self
            .reference_labels
            .iter()
            .position(|&(k, _)| k == (label_key, explicit))
        {
            idx
        } else {
            let computed = if let Some(target) = self.id_element(label_key) {
                if explicit {
                    target.all_text().into_string()
                } else if let Some(label) = target.attr_local("xreflabel") {
                    label.into()
                } else {
                    let tag = name(target);
                    weavon_ast::match_name! { tag,
                        "book" | "chapter" | "part" | "figure" | "table" | "section" | "sect1"
                        | "sect2" | "sect3" | "sect4" | "sect5" => target
                            .child_local("title")
                            .or_else(|| target.child_local("info")?.child_local("title"))
                            .map_or_else(
                                || weavon_core::shared::text_from("???"),
                                Element::all_text,
                            )
                            .into_string(),
                        "cmdsynopsis" => target
                            .child_local("command")
                            .map_or_else(
                                || weavon_core::shared::text_from("???"),
                                Element::all_text,
                            )
                            .into_string(),
                        "funcsynopsis" => descendant(target, "function")
                            .map_or_else(
                                || weavon_core::shared::text_from("???"),
                                Element::all_text,
                            )
                            .into_string(),
                        _ => weavon_data::concat2(tag, "_title"),
                    }
                }
            } else {
                "???".into()
            };
            self.reference_labels
                .push(((label_key, explicit), computed));
            self.reference_labels.len() - 1
        };
        let label = self.reference_labels.at(idx).1.as_str();
        consume_expansion(&mut self.expansions_left, label.len())?;
        Ok(words(label))
    }

    fn note(&mut self, key: &'a str, depth: usize) -> Result<Option<Inline>> {
        let Some(el) = self
            .id_element(key)
            .filter(|el| matches!(name(el), "fn" | "section"))
        else {
            return Ok(None);
        };
        if self.active.contains(&key) {
            return Ok(None);
        }
        self.active.push(key);
        let cost = if let Some(&(_, cost)) = self.note_costs.iter().find(|&&(k, _)| k == key) {
            cost
        } else {
            let cost = subtree_cost(&el.children);
            self.note_costs.push((key, cost));
            cost
        };
        consume_expansion(&mut self.expansions_left, cost)?;
        let result = self.blocks_skipping(&el.children, 1, depth, &["label", "title"]);
        self.active.pop();
        Ok(Some(Inline::Note(result?)))
    }

    pub(super) fn image(&mut self, el: &'a Element, depth: usize) -> Result<Option<Inline>> {
        let docbook = self.dialect.docbook();
        let graphic = if docbook && name(el) != "imagedata" {
            descendant(el, "imagedata").unwrap_or(el)
        } else {
            el
        };
        let url = if docbook {
            attr(graphic, "fileref")
        } else {
            attr(graphic, "href")
        };
        let url = if self.dialect == Dialect::Fb2 {
            url.strip_prefix('#').unwrap_or(url)
        } else {
            url
        };
        let alt = if docbook {
            descendant(el, "phrase").or_else(|| el.child_local("alt"))
        } else {
            el.child_local("alt-text")
        };
        let alt = if let Some(alt) = alt {
            self.inlines(&alt.children, depth)?
        } else {
            words(attr(el, "alt"))
        };
        let mut attributes = id(graphic);
        if self.dialect.jats() {
            attributes.classes.extend(
                attr(graphic, "role")
                    .split_whitespace()
                    .map(weavon_ast::Text::new),
            );
        }
        for (field, key) in [
            ("width", "width"),
            (if docbook { "depth" } else { "height" }, "height"),
        ] {
            if let Some(value) = graphic.attr_local(field) {
                attributes.attributes.push((
                    weavon_core::shared::text_from(key),
                    weavon_core::shared::text_from(value),
                ));
            }
        }
        let title = if docbook {
            el.child_local("imageobject")
                .and_then(|image| image.child_local("objectinfo"))
                .and_then(|info| info.child_local("title"))
                .map_or_else(
                    || weavon_core::shared::text_from(attr(graphic, "title")),
                    Element::all_text,
                )
        } else {
            weavon_core::shared::text_from(attr(graphic, "title"))
        };
        Ok(Some(Inline::image(
            attributes,
            alt,
            Target::new(url, title),
        )))
    }
}

fn inline_wrapper(el: &Element) -> Option<fn(Vec<Inline>) -> Inline> {
    match name(el) {
        "emphasis" if matches!(attr(el, "role"), "strong" | "bold") => Some(Inline::Strong),
        "emphasis" if attr(el, "role") == "underline" => Some(Inline::Underline),
        "emphasis" if attr(el, "role") == "strikethrough" => Some(Inline::Strikeout),
        "emphasis" | "italic" | "firstterm" => Some(Inline::Emph),
        "bold" | "strong" => Some(Inline::Strong),
        "underline" => Some(Inline::Underline),
        "strike" | "strikethrough" => Some(Inline::Strikeout),
        "sup" | "superscript" => Some(Inline::Superscript),
        "sub" | "subscript" => Some(Inline::Subscript),
        "sc" | "smallcaps" => Some(Inline::SmallCaps),
        _ => None,
    }
}

fn docbook_literal(el: &Element) -> String {
    let text = el.all_text();
    if !text.contains(['\r', '\n']) {
        return text.into_string();
    }
    text.lines().map(str::trim).collect::<Vec<_>>().join(" ")
}

pub(super) fn jats_nested_block(el: &Element) -> bool {
    (name(el) == "disp-formula"
        && el
            .elements()
            .any(|child| matches!(name(child), "abstract" | "graphic")))
        || weavon_ast::is_name!(
            name(el),
            "p" | "disp-quote" | "list" | "def-list" | "table-wrap" | "fig" | "preformat" | "code"
        )
}

pub(super) fn is_inline_element(tag: &str, docbook: bool) -> bool {
    weavon_data::cold::contains_line(weavon_data::cold::XMLF_INLINES, tag)
        || docbook && tag == "citerefentry"
}
