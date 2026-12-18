use super::*;

fn superscript_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '\u{2212}' => '⁻',
        '-' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        _ => return None,
    })
}

fn subscript_char(c: char) -> Option<char> {
    Some(match c {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' => '₋',
        '\u{2212}' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        _ => return None,
    })
}

impl W<'_> {
    pub(super) fn script(&mut self, content: &[Inline], superscript: bool) -> Result<Doc> {
        let extension = if superscript {
            Extension::Superscript
        } else {
            Extension::Subscript
        };
        if content.is_empty() {
            return Ok(empty());
        }
        let markua = self.variant == Variant::Markua;
        let native = self.has(extension) || self.has(Extension::RawHtml);
        let outer = self.in_script;
        self.in_script = self.variant == Variant::Markdown;
        let result = if markua {
            // Markua always has the delimiters, with the spacing of emphasis.
            let mark = if superscript { "^" } else { "~" };
            self.delimited(content, mark, mark)
        } else if native {
            if self.has(extension) {
                let mark = if superscript { "^" } else { "~" };
                self.delimited(content, mark, mark)
            } else {
                let tag = if superscript { "sup" } else { "sub" };
                self.inline_list(content, false).map(|inner| {
                    literal(weavon_ast::join_text!("<", tag, ">"))
                        + inner
                        + literal(weavon_ast::join_text!("</", tag, ">"))
                })
            }
        } else {
            self.unicode_script_doc(content, superscript)
        };
        self.in_script = outer;
        result
    }

    /// A superscript or subscript in Unicode characters, or in the form
    /// `^(text)` or `_(text)` when a character has no such form.
    fn unicode_script_doc(&mut self, content: &[Inline], superscript: bool) -> Result<Doc> {
        let map = if superscript {
            superscript_char
        } else {
            subscript_char
        };
        if !self.opts.prefer_ascii
            && let Some(converted) = self.unicode_script(content, map, self.depth)
        {
            return self.inline_list(&converted, false);
        }
        let text = self.inline_list(content, false)?.render(None);
        // Pandoc maps the text of other inlines with the superscript
        // characters, also in a subscript.
        let mapped = {
            let mut out = Text::default();
            let mut ok = true;
            for c in text.chars() {
                if is_haskell_space(c) {
                    out.push(c);
                } else if let Some(m) = superscript_char(c) {
                    out.push(m);
                } else {
                    ok = false;
                    break;
                }
            }
            ok.then_some(out)
        };
        let mark = if superscript { "^(" } else { "_(" };
        Ok(match mapped {
            Some(mapped) => lines(&mapped),
            None => lines(&weavon_ast::join_text!(mark, "", text, ")")),
        })
    }

    /// The inlines of a superscript or subscript with the Unicode form of
    /// each character, or `None` when an inline or a character has no such
    /// form. A span keeps its attributes.
    fn unicode_script(
        &self,
        content: &[Inline],
        map: fn(char) -> Option<char>,
        depth: usize,
    ) -> Option<Vec<Inline>> {
        if depth > self.max_depth {
            return None;
        }
        let mut out = Vec::with_capacity(content.len());
        for inline in content {
            match inline {
                Inline::Str(text) => {
                    let mut s = Text::default();
                    for c in text.chars() {
                        if is_haskell_space(c) {
                            s.push(c);
                        } else {
                            s.push(map(c)?);
                        }
                    }
                    out.push(Inline::Str(s));
                }
                Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(inline.clone()),
                Inline::Span(b) => {
                    let (attr, inner) = &**b;
                    out.push(Inline::span(
                        attr.clone(),
                        self.unicode_script(inner, map, depth + 1)?,
                    ));
                }
                _ => return None,
            }
        }
        Some(out)
    }
}
