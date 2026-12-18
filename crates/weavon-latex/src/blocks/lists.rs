use super::*;

fn is_tight(items: &[Vec<Block>], max_depth: usize) -> bool {
    let Some(depth) = max_depth.checked_sub(1) else {
        return false;
    };
    items.iter().all(|item| match item.as_slice() {
        [] | [Block::Plain(_), ..] => true,
        [Block::BulletList(inner)] => is_tight(inner, depth),
        [Block::OrderedList(b)] => is_tight(&b.1, depth),
        _ => false,
    })
}

fn task_marker(inlines: &[Inline]) -> Option<(&'static str, &[Inline])> {
    match inlines.split_first() {
        Some((Inline::Str(text), rest)) if text == "\u{2610}" => Some(("$\\square$", rest)),
        Some((Inline::Str(text), rest)) if text == "\u{2612}" => Some(("$\\boxtimes$", rest)),
        _ => None,
    }
}

/// Writes a number in lower-case Roman numerals, for LaTeX counter names.
fn roman(mut number: usize) -> String {
    const NUMERALS: [(usize, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (value, numeral) in NUMERALS {
        while number >= value {
            out.push_str(numeral);
            number -= value;
        }
    }
    out
}

impl LatexWriter<'_> {
    fn write_list_item(&mut self, blocks: &[Block], task_list: bool) -> Result<()> {
        let task = match blocks.split_first() {
            Some((Block::Plain(inlines) | Block::Para(inlines), tail)) if task_list => {
                task_marker(inlines).map(|(marker, remaining)| (marker, remaining, tail))
            }
            _ => None,
        };
        if let Some((marker, remaining, tail)) = task {
            let remaining = match remaining.split_first() {
                Some((Inline::Space, rest)) => rest,
                _ => remaining,
            };
            self.out.text_parts(&["\\item[", marker, "]"]);
            let deferred = self.out.defer_cr();
            self.out.open_nest(2);
            let mut wrote = false;
            let mark = self.out.mark();
            self.empty_line = true;
            let result = self
                .enter()
                .and_then(|()| {
                    let res = self.write_inlines(remaining);
                    self.leave();
                    res
                })
                .and_then(|()| {
                    if self.out.wrote_since(mark) {
                        wrote = true;
                    }
                    self.write_blocks_after(&mut wrote, tail)
                });
            self.out.close();
            self.out.end_deferred_cr(deferred);
            return result;
        }
        let label = if matches!(blocks.first(), Some(Block::Header(..))) {
            "\\item ~"
        } else {
            "\\item"
        };
        self.out.ascii(label);
        let guaranteed_non_empty = matches!(
            blocks.first(),
            Some(Block::Plain(inlines) | Block::Para(inlines))
                if matches!(inlines.first(), Some(Inline::Str(s)) if !s.is_empty())
        );
        if guaranteed_non_empty {
            self.out.cr();
            self.out.open_nest(2);
            let result = self.write_blocks(blocks);
            self.out.close();
            return result;
        }
        let deferred = self.out.defer_cr();
        self.out.open_nest(2);
        let result = self.write_blocks(blocks);
        self.out.close();
        self.out.end_deferred_cr(deferred);
        result
    }

    pub(super) fn write_bullet_list(&mut self, items: &[Vec<Block>]) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let begin = if self.beamer && self.incremental {
            "\\begin{itemize}[<+->]"
        } else {
            "\\begin{itemize}"
        };
        self.out.ascii(begin);
        if is_tight(items, self.max_depth) {
            self.out.cr();
            self.out.ascii("\\tightlist");
        }
        for item in items {
            self.out.cr();
            self.write_list_item(item, true)?;
        }
        self.out.cr();
        self.out.ascii("\\end{itemize}");
        Ok(())
    }

    pub(super) fn write_ordered_list(
        &mut self,
        attributes: &ListAttributes,
        items: &[Vec<Block>],
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        self.enum_level += 1;
        let level = self.enum_level;
        let counter: std::borrow::Cow<'static, str> = match level {
            1 => std::borrow::Cow::Borrowed("enumi"),
            2 => std::borrow::Cow::Borrowed("enumii"),
            3 => std::borrow::Cow::Borrowed("enumiii"),
            4 => std::borrow::Cow::Borrowed("enumiv"),
            _ => std::borrow::Cow::Owned(weavon_ast::join_text!("enum", roman(level))),
        };
        let style = attributes.style;
        let delim = attributes.delim;
        let begin = if self.beamer && self.incremental {
            "\\begin{enumerate}[<+->]"
        } else {
            "\\begin{enumerate}"
        };
        self.out.ascii(begin);
        if !((style == ListNumberStyle::DefaultStyle && delim == ListNumberDelim::DefaultDelim)
            || (self.beamer
                && style == ListNumberStyle::Decimal
                && delim == ListNumberDelim::Period))
        {
            self.out.cr();
            if self.beamer {
                let number = match style {
                    ListNumberStyle::LowerRoman => "i",
                    ListNumberStyle::UpperRoman => "I",
                    ListNumberStyle::LowerAlpha => "a",
                    ListNumberStyle::UpperAlpha => "A",
                    ListNumberStyle::DefaultStyle
                    | ListNumberStyle::Example
                    | ListNumberStyle::Decimal => "1",
                };
                match delim {
                    ListNumberDelim::OneParen => self.out.ascii_parts(&["[", number, ")]"]),
                    ListNumberDelim::TwoParens => self.out.ascii_parts(&["[(", number, ")]"]),
                    ListNumberDelim::Period | ListNumberDelim::DefaultDelim => {
                        self.out.ascii_parts(&["[", number, ".]"]);
                    }
                }
            } else {
                let number = match style {
                    ListNumberStyle::LowerRoman => "\\roman",
                    ListNumberStyle::UpperRoman => "\\Roman",
                    ListNumberStyle::LowerAlpha => "\\alph",
                    ListNumberStyle::UpperAlpha => "\\Alph",
                    ListNumberStyle::DefaultStyle
                    | ListNumberStyle::Example
                    | ListNumberStyle::Decimal => "\\arabic",
                };
                match delim {
                    ListNumberDelim::OneParen => {
                        self.out.ascii_parts(&[
                            "\\def\\label",
                            &counter,
                            "{",
                            number,
                            "{",
                            &counter,
                            "})}",
                        ]);
                    }
                    ListNumberDelim::TwoParens => {
                        self.out.ascii_parts(&[
                            "\\def\\label",
                            &counter,
                            "{(",
                            number,
                            "{",
                            &counter,
                            "})}",
                        ]);
                    }
                    ListNumberDelim::Period | ListNumberDelim::DefaultDelim => {
                        self.out.ascii_parts(&[
                            "\\def\\label",
                            &counter,
                            "{",
                            number,
                            "{",
                            &counter,
                            "}.}",
                        ]);
                    }
                }
            }
        }
        if attributes.start != 1 && level <= 4 {
            self.out.cr();
            self.out.text(&format!(
                "\\setcounter{{{counter}}}{{{}}}",
                attributes.start.wrapping_sub(1)
            ));
        }
        if is_tight(items, self.max_depth) {
            self.out.cr();
            self.out.ascii("\\tightlist");
        }
        let mut failure = None;
        for item in items {
            self.out.cr();
            if let Err(error) = self.write_list_item(item, false) {
                failure = Some(error);
                break;
            }
        }
        self.enum_level -= 1;
        if let Some(error) = failure {
            return Err(error);
        }
        self.out.cr();
        self.out.ascii("\\end{enumerate}");
        Ok(())
    }

    pub(super) fn write_definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let tight = items.iter().all(|(_, definitions)| {
            definitions
                .iter()
                .all(|definition| is_tight(std::slice::from_ref(definition), self.max_depth))
        });
        let begin = if self.beamer && self.incremental {
            "\\begin{description}[<+->]"
        } else {
            "\\begin{description}"
        };
        self.out.ascii(begin);
        if tight {
            self.out.cr();
            self.out.ascii("\\tightlist");
        }
        for (term, definitions) in items {
            let plain_term =
                !self.options.prefer_ascii && self.depth < self.max_depth && is_plain_term(term);
            self.out.cr();
            if plain_term {
                let was_in_term = std::mem::replace(&mut self.in_term, true);
                self.out.ascii("\\item[");
                let res = self.write_inlines(term);
                self.in_term = was_in_term;
                res?;
                self.out.ascii("]");
            } else {
                let braced = term.iter().any(|inline| match inline {
                    Inline::Str(text) => text.contains('='),
                    Inline::Link(link) => link.2.url.starts_with('#'),
                    _ => false,
                });
                let was_in_term = std::mem::replace(&mut self.in_term, true);
                let term = self.with_note_marks(|writer| writer.record(|w| w.write_inlines(term)));
                self.in_term = was_in_term;
                let term_tape = term?;
                if braced {
                    self.out.text("\\item[{");
                    self.emit(term_tape);
                    self.out.text("}]");
                } else {
                    self.out.text("\\item[");
                    self.emit(term_tape);
                    self.out.text("]");
                }
            }
            let first = definitions.first().and_then(|blocks| blocks.first());
            if matches!(first, Some(Block::Header(..) | Block::CodeBlock(..))) {
                self.out.text(" ~ ");
            }
            let deferred = self.out.defer_cr();
            let mut wrote = false;
            let was_in_definition = self.in_definition;
            for (index, definition) in definitions.iter().enumerate() {
                // Each list in the first block of the first definition follows `\\hfill`.
                let (first, rest) = definition.split_at(usize::from(!definition.is_empty()));
                self.in_definition = index == 0;
                let first_res = match first {
                    [block] if index == 0 => {
                        self.write_vsep_item(&mut wrote, |w| w.write_block_on_line(block))
                    }
                    _ => self.write_blocks_after(&mut wrote, first),
                };
                self.in_definition = false;
                let rest_res = first_res.and_then(|()| self.write_blocks_after(&mut wrote, rest));
                if let Err(err) = rest_res {
                    self.in_definition = was_in_definition;
                    self.out.end_deferred_cr(deferred);
                    return Err(err);
                }
            }
            self.in_definition = was_in_definition;
            self.out.end_deferred_cr(deferred);
        }
        self.out.cr();
        self.out.ascii("\\end{description}");
        Ok(())
    }
}
