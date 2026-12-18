use super::*;
use weavon_core::shared::{IntoText, text_from};

/// The form in which two reference labels are equal: lower case, with each
/// run of white space as one space, as Pandoc compares them (oracle: `A B`,
/// `A  B`, `A\tB` and `a\u{a0}b` are one label; `Straße` and `STRASSE`
/// are two).
pub(crate) fn reference_key(label: &str) -> Text {
    label
        .split(is_haskell_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .into_text()
}

/// Returns `true` when a text can be the label of a reference: it is not
/// empty and has no brackets, or it is one pair of brackets around a text
/// without brackets, as `[@key]`.
fn valid_label(text: &str) -> bool {
    let inner = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .filter(|inner| !inner.is_empty())
        .unwrap_or(text);
    !text.trim_matches(is_haskell_space).is_empty() && !inner.contains(['[', ']'])
}

/// The link destination with the title.
pub(super) fn destination(target: &Target) -> Doc {
    let url = crate::url_text(&target.url);
    if target.title.is_empty() {
        literal(url)
    } else {
        literal(url) + literal(weavon_ast::join_text!(" \"", target.title, "\""))
    }
}

impl W<'_> {
    /// Writes a link. `collapsed` asks for the `[text][]` form of a
    /// reference whose label is its text.
    pub(super) fn link(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        target: &Target,
        collapsed: bool,
    ) -> Result<Doc> {
        if !self.plain()
            && (self.has(Extension::WikilinksTitleAfterPipe)
                || self.has(Extension::WikilinksTitleBeforePipe))
            && attr.classes.iter().any(|c| c == "wikilink")
        {
            return self.wikilink(attr, content, target);
        }
        if let Some(doc) = self.try_autolink(attr, content, target)? {
            return Ok(doc);
        }
        let images = self.images;
        let links = self.links;
        let outer_no_shortcut = self.no_shortcut;
        if collapsed {
            self.no_shortcut = true;
        }
        let inner = self.inline_list(content, false);
        self.no_shortcut = outer_no_shortcut;
        let inner = inner?;
        let has_nested = self.images != images || self.links != links;
        if !self.plain()
            && self.variant != Variant::Markua
            && !attr.is_empty()
            && !self.link_attributes()
            && self.has(Extension::RawHtml)
            && !self.opts.reference_links
        {
            return self.html_link(attr, content, target);
        }
        Ok(self.link_with_inner(attr, inner, has_nested, target, collapsed))
    }

    #[inline(never)]
    pub(super) fn wikilink(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        target: &Target,
    ) -> Result<Doc> {
        let after_pipe = self.has(Extension::WikilinksTitleAfterPipe);
        let text = if self.upper {
            Text::from(stringify(content).to_uppercase())
        } else {
            stringify(content)
        };
        let url = &target.url;
        if self.opts.reference_links {
            // The definition takes the Markdown form of the text.
            let label = self.inline_list(content, false)?.render(None);
            let ref_attr = if self.link_attributes() {
                self.prefixed(attr).into_owned()
            } else {
                Attr::default()
            };
            self.add_reference(&label, false, target, attr, ref_attr);
        }
        Ok(literal(if text == *url {
            weavon_ast::join_text!("[[", url, "]]")
        } else if after_pipe {
            weavon_ast::join_text!("[[", url, "|", text, "]]")
        } else {
            weavon_ast::join_text!("[[", text, "|", url, "]]")
        }))
    }

    #[inline(never)]
    fn try_autolink(
        &mut self,
        attr: &Attr,
        content: &[Inline],
        target: &Target,
    ) -> Result<Option<Doc>> {
        // MDX has no autolinks: `<` starts a component.
        if let [Inline::Str(text)] = content
            && !self.has(Extension::XMdxSafe)
            && let Some(label) = crate::uri::autolink_label(&target.url)
            && attr.id.is_empty()
            && attr.attributes.is_empty()
            && attr.classes.iter().all(|c| c == "uri" || c == "email")
        {
            // The text is compared after the case conversion of its position.
            let upper;
            let shown = if self.upper {
                upper = text.to_uppercase();
                &upper
            } else {
                text
            };
            if label == shown || label == crate::uri::escape_uri(shown) {
                return Ok(Some(match self.variant {
                    Variant::Plain => literal(label),
                    // Markua has no autolink form. The link has no reference.
                    Variant::Markua => {
                        let inner = self.inline_list(content, false)?;
                        self.markua_link(attr, inner, target)
                    }
                    Variant::Markdown | Variant::Commonmark => {
                        literal(weavon_ast::join_text!("<", label, ">"))
                    }
                }));
            }
        }
        Ok(None)
    }

    #[inline(never)]
    fn html_link(&mut self, attr: &Attr, content: &[Inline], target: &Target) -> Result<Doc> {
        let link = Inline::link(attr.clone(), content.to_vec(), target.clone());
        self.html_blocks(&[weavon_ast::Block::Plain(vec![link])])
    }

    pub(crate) fn markua_attrs(&self, attr: &Attr, alt: &str, title: &str) -> Option<Text> {
        let attr = self.prefixed(attr);
        let mut parts = Vec::new();
        if !attr.id.is_empty() {
            parts.push(weavon_ast::join_text!("id: ", attr.id));
        }
        for class in &attr.classes {
            parts.push(weavon_ast::join_text!("class: ", class));
        }
        if !alt.is_empty() {
            parts.push(weavon_ast::join_text!("alt: \"", alt, "\""));
        }
        if !title.is_empty() {
            parts.push(weavon_ast::join_text!("title: \"", title, "\""));
        }
        for (key, value) in &attr.attributes {
            if weavon_ast::is_name!(key.as_str(), "alt" | "title" | "caption") {
                parts.push(weavon_ast::join_text!(key, ": \"", value, "\""));
            } else {
                parts.push(weavon_ast::join_text!(key, ": ", value));
            }
        }
        (!parts.is_empty()).then(|| format!("{{{}}}", parts.join(", ")).into_text())
    }

    fn markua_link(&self, attr: &Attr, inner: Doc, target: &Target) -> Doc {
        let attrs = self
            .markua_attrs(attr, "", &target.title)
            .unwrap_or_default();
        literal("[") + inner + literal(format!("]({}){attrs}", target.url))
    }

    /// Writes a link with rendered content: in `plain` the content alone,
    /// else an HTML link, a reference or an inline link. `has_image` is
    /// `true` when the content holds an image, which gives a reference a
    /// numbered label.
    pub(crate) fn link_with_inner(
        &mut self,
        attr: &Attr,
        inner: Doc,
        has_image: bool,
        target: &Target,
        collapsed: bool,
    ) -> Doc {
        if self.plain() {
            if self.opts.reference_links {
                let ref_attr = if !attr.is_empty() && self.link_attributes() {
                    self.prefixed(attr).into_owned()
                } else {
                    Attr::default()
                };
                self.add_reference(&inner.render(None), has_image, target, attr, ref_attr);
            }
            return inner;
        }
        if self.variant == Variant::Markua {
            // Markua writes the inline form also with reference links, but
            // the references still list the link.
            if self.opts.reference_links {
                self.add_reference(
                    &inner.render(None),
                    has_image,
                    target,
                    attr,
                    Attr::default(),
                );
            }
            return self.markua_link(attr, inner, target);
        }
        let original = attr;
        let shown = self.prefixed(attr);
        let attr = &*shown;
        self.links += 1;
        let has_attrs = !attr.is_empty() && self.link_attributes();
        if self.opts.reference_links {
            let label_text = inner.render(None);
            let ref_attr = if has_attrs {
                attr.clone()
            } else {
                Attr::default()
            };
            let label = self.add_reference(&label_text, has_image, target, original, ref_attr);
            return if reference_key(&label) != reference_key(&label_text) {
                literal("[") + inner + literal(weavon_ast::join_text!("][", label, "]"))
            } else if collapsed {
                literal("[") + inner + literal("][]")
            } else {
                literal("[") + inner + literal("]")
            };
        }
        let attrs = if has_attrs {
            self.attr_doc(attr)
        } else {
            empty()
        };
        literal("[") + inner + literal("](") + destination(target) + literal(")") + attrs
    }

    /// Stores a link reference and returns its label. `attr` gives the
    /// attributes of the element, and `ref_attr` the prefixed attributes that
    /// the definition shows.
    pub(crate) fn add_reference(
        &mut self,
        text: &str,
        numbered: bool,
        target: &Target,
        attr: &Attr,
        ref_attr: Attr,
    ) -> Text {
        let attr_key = if attr.is_empty() {
            Text::default()
        } else {
            self.attr_text(attr)
        };
        let key = (target.url.clone(), target.title.clone(), attr_key);
        let key_hash = self.hash_value((key.0.as_str(), key.1.as_str(), key.2.as_str()));
        if let Some(idx) = self
            .pending_target_index
            .find(key_hash, |i| self.pending_targets[i].0 == key)
        {
            return self.pending_targets.at(idx).1.clone();
        }
        let normalized = reference_key(text);
        // A label with a bracket would not read back as a label.
        let text_label = !numbered && valid_label(text);
        let target_hash = self.hash_value((
            normalized.as_str(),
            key.0.as_str(),
            key.1.as_str(),
            key.2.as_str(),
        ));
        let find_target = |w: &Self| {
            w.ref_target_index
                .find(target_hash, |i| {
                    let (l, k, _) = w.ref_targets.at(i);
                    l == normalized && k == &key
                })
                .map(|i| w.ref_targets.at(i).2)
        };
        let (norm_hash, known) = if text_label {
            let norm_hash = self.hash_value(normalized.as_str());
            let known = self
                .ref_label_index
                .find(norm_hash, |i| self.ref_labels[i] == normalized)
                .map(|_| find_target(self));
            (norm_hash, known)
        } else {
            (0, find_target(self).map(Some))
        };
        let label: Text = match known {
            Some(Some(0)) => text_from(text),
            Some(Some(number)) => weavon_ast::join_text!(text, number).into_text(),
            Some(None) => {
                let number = self.next_free_number();
                self.ref_targets.push((normalized, key.clone(), number));
                self.ref_target_index.push(target_hash);
                number.to_string().into_text()
            }
            None if text_label => {
                self.ref_labels.push(normalized.clone());
                self.ref_label_index.push(norm_hash);
                if !text.starts_with('0')
                    && text.bytes().all(|b| b.is_ascii_digit())
                    && let Ok(num) = text.parse::<u64>()
                {
                    self.used_ref_numbers.insert(num);
                }
                self.ref_targets.push((normalized, key.clone(), 0));
                self.ref_target_index.push(target_hash);
                text_from(text)
            }
            // Numbered labels stay out of `ref_labels`, but `ref_targets`
            // remembers the assigned number so a later block reuses `textN`.
            None => {
                let number = self.next_free_number();
                self.ref_targets.push((normalized, key.clone(), number));
                self.ref_target_index.push(target_hash);
                number.to_string().into_text()
            }
        };
        self.refs.push(LinkRef {
            label: label.clone(),
            target: target.clone(),
            attr: ref_attr,
        });
        if let Some(idx) = self
            .pending_target_index
            .find(key_hash, |i| self.pending_targets[i].0 == key)
        {
            self.pending_targets[idx].1 = label.clone();
        } else {
            self.pending_targets.push((key, label.clone()));
            self.pending_target_index.push(key_hash);
        }
        label
    }

    /// The next number that no exact-integer text label has, for a numbered label.
    pub(super) fn next_free_number(&mut self) -> u64 {
        while self.used_ref_numbers.contains(&self.next_ref_number) {
            self.next_ref_number += 1;
        }
        let number = self.next_ref_number;
        self.next_ref_number += 1;
        number
    }
}
