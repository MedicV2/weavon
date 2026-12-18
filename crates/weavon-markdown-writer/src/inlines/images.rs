use super::*;

/// The alternative text of an image for the HTML writer: one `Str` with the
/// text of `content`, or nothing for empty content. The HTML writer uses only
/// the text, so the result is the same as for `content`.
pub(crate) fn alt_inlines(text: Text, content: &[Inline]) -> Vec<Inline> {
    if content.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Str(text)]
    }
}

impl W<'_> {
    /// Renders an image in Markdown syntax with rendered alternative text.
    pub(crate) fn image_doc(
        &mut self,
        attr: &Attr,
        inner: Doc,
        has_nested: bool,
        target: &Target,
    ) -> Doc {
        let original = attr;
        let shown = self.prefixed(attr);
        let attr = &*shown;
        let has_attrs = !attr.is_empty() && self.link_attributes();
        if self.plain() {
            if self.opts.reference_links {
                let ref_attr = if has_attrs {
                    attr.clone()
                } else {
                    Attr::default()
                };
                self.add_reference(&inner.render(None), has_nested, target, original, ref_attr);
            }
            return literal("[") + inner + literal("]");
        }
        if self.opts.reference_links {
            let label_text = inner.render(None);
            let ref_attr = if has_attrs {
                attr.clone()
            } else {
                Attr::default()
            };
            let label = self.add_reference(&label_text, has_nested, target, original, ref_attr);
            return if reference_key(&label) != reference_key(&label_text) {
                literal("![") + inner + literal(weavon_ast::join_text!("][", label, "]"))
            } else if self.shortcut_references() {
                literal("![") + inner + literal("]")
            } else {
                literal("![") + inner + literal("][]")
            };
        }
        let attrs = if has_attrs {
            self.attr_doc(attr)
        } else {
            empty()
        };
        literal("![") + inner + literal("](") + destination(target) + literal(")") + attrs
    }

    pub(super) fn image(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        target: &Target,
    ) -> Result<Doc> {
        let same_as_url = match content {
            [Inline::Str(text)] => {
                if self.upper {
                    text.to_uppercase() == target.url
                } else {
                    *text == target.url
                }
            }
            _ => false,
        };
        if self.variant == Variant::Markua {
            return self.markua_image(attr, content, target, same_as_url);
        }
        if !attr.is_empty() && !self.link_attributes() && self.has(Extension::RawHtml) {
            return self.html_image(attr, content, target);
        }
        self.images += 1;
        let images = self.images;
        let links = self.links;
        let inner = if same_as_url {
            empty()
        } else {
            self.image_label(|w| w.inline_list(content, false))?
        };
        let has_nested = self.images != images || self.links != links;
        if self.is_wikilink_image(attr) {
            return Ok(self.render_wikilink_image(attr, content, &inner, target, same_as_url));
        }
        Ok(self.image_doc(attr, inner, has_nested, target))
    }

    #[inline(never)]
    fn html_image(&mut self, attr: &Attr, content: &[Inline], target: &Target) -> Result<Doc> {
        // The HTML writer uses only the text of the description.
        let alt_text = if self.upper {
            Text::from(stringify(content).to_uppercase())
        } else {
            stringify(content)
        };
        let alt = alt_inlines(alt_text, content);
        let image = Inline::image(attr.clone(), alt, target.clone());
        self.html_blocks(&[weavon_ast::Block::Plain(vec![image])])
    }

    #[inline(never)]
    fn render_wikilink_image(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        inner: &Doc,
        target: &Target,
        same_as_url: bool,
    ) -> Doc {
        let text = if same_as_url {
            Text::default()
        } else if self.upper {
            Text::from(stringify(content).to_uppercase())
        } else {
            stringify(content)
        };
        self.wikilink_image(attr, inner, &text, target)
    }

    #[inline(never)]
    fn markua_image(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        target: &Target,
        same_as_url: bool,
    ) -> Result<Doc> {
        self.images += 1;
        let before = self.note_count;
        let before_messages = self.messages.len();
        self.image_label_depth += 1;
        let alt_doc = match self.inline_list(content, false) {
            Ok(first) => {
                if self.opts.reference_links {
                    let ref_label = if same_as_url {
                        String::new()
                    } else {
                        first.render(None)
                    };
                    self.add_reference(&ref_label, false, target, attr, Attr::default());
                }
                let added_math_warn = self.messages[before_messages..]
                    .iter()
                    .any(|m| matches!(m, LogMessage::CouldNotConvertTexMath(..)));
                if (self.note_count != before || added_math_warn)
                    && self.image_label_depth <= 3
                    && self.image_label_repeats < 64
                {
                    self.image_label_repeats += 1;
                    let messages = self.messages.len();
                    let repeated = self.inline_list(content, false);
                    let repeated_messages = self.messages.split_from(messages);
                    self.messages
                        .extend(repeated_messages.into_iter().filter(|message| {
                            !matches!(
                                message,
                                LogMessage::BlockNotRendered(_) | LogMessage::InlineNotRendered(_)
                            )
                        }));
                    repeated
                } else {
                    Ok(first)
                }
            }
            Err(error) => Err(error),
        };
        self.image_label_depth -= 1;
        let alt_doc = alt_doc?;
        let alt = alt_doc.render(Some(crate::run_length(self.opts.columns)));
        let attributes = self
            .markua_attrs(attr, &alt, &target.title)
            .map_or_else(empty, |attrs| literal(attrs) + cr());
        Ok(cr() + attributes + literal(weavon_ast::join_text!("![](", target.url, ")")) + cr())
    }

    pub(crate) fn is_wikilink_image(&self, attr: &Attr) -> bool {
        !self.plain()
            && (self.has(Extension::WikilinksTitleAfterPipe)
                || self.has(Extension::WikilinksTitleBeforePipe))
            && attr.classes.iter().any(|c| c == "wikilink")
    }

    /// Renders a wikilink image (`![[url|text]]` or `![[text|url]]`).
    pub(crate) fn wikilink_image(
        &mut self,
        attr: &Attr,
        inner: &Doc,
        text: &str,
        target: &Target,
    ) -> Doc {
        let after_pipe = self.has(Extension::WikilinksTitleAfterPipe);
        let url = &target.url;
        if self.opts.reference_links {
            let ref_attr = if self.link_attributes() {
                self.prefixed(attr).into_owned()
            } else {
                Attr::default()
            };
            self.add_reference(&inner.render(None), false, target, attr, ref_attr);
        }
        literal(if text == *url {
            weavon_ast::join_text!("![[", url, "]]")
        } else if after_pipe {
            weavon_ast::join_text!("![[", url, "|", text, "]]")
        } else {
            weavon_ast::join_text!("![[", text, "|", url, "]]")
        })
    }

    pub(crate) fn image_label(
        &mut self,
        mut render: impl FnMut(&mut Self) -> Result<Doc>,
    ) -> Result<Doc> {
        // Each repeat can double the number of notes in a nested image label.
        const MAX_REPEAT_DEPTH: usize = 3;
        const MAX_LABEL_REPEATS: usize = 64;
        let before = self.note_count;
        let before_messages = self.messages.len();
        self.image_label_depth += 1;
        let result = (|| {
            let label = render(self)?;
            let added_math_warn = self
                .messages
                .at(before_messages..)
                .iter()
                .any(|m| matches!(m, LogMessage::CouldNotConvertTexMath(..)));
            if (self.note_count != before || added_math_warn)
                && self.image_label_depth <= MAX_REPEAT_DEPTH
                && self.image_label_repeats < MAX_LABEL_REPEATS
            {
                self.image_label_repeats += 1;
                // Keep the markers from the first render (except Markua, which
                // uses the second render's markers). The second render reserves
                // note numbers for the repeated definitions and repeats math warnings.
                let messages = self.messages.len();
                let repeated = render(self);
                let repeated_messages = self.messages.split_from(messages);
                self.messages
                    .extend(repeated_messages.into_iter().filter(|message| {
                        !matches!(
                            message,
                            LogMessage::BlockNotRendered(_) | LogMessage::InlineNotRendered(_)
                        )
                    }));
                let second = repeated?;
                if self.variant == Variant::Markua {
                    return Ok(second);
                }
            }
            Ok(label)
        })();
        self.image_label_depth -= 1;
        result
    }
}
