use super::*;
use weavon_core::shared::IntoText as _;

impl<'a, 'c> Parser<'a, 'c> {
    pub fn inline(&mut self, out: &mut Inlines, until: Until) -> R<()> {
        let Some(start) = self.source_start() else {
            return self.inline_untracked(out, until);
        };
        let before = out.0.len();
        self.inline_untracked(out, until)?;
        if out.0.len() == before + 1
            && let Some(inline) = out.0.last()
            && !matches!(inline, Inline::Str(_) | Inline::Space | Inline::SoftBreak)
        {
            let kind = weavon_core::NodeKind::of_inline(inline);
            self.record_span(kind, start);
        }
        Ok(())
    }

    /// True when the `\begin` at the cursor starts an environment that an
    /// inline group cannot hold.
    fn block_environment_ahead(&self) -> bool {
        name_in_cow(self.ahead().skip(1).take(64), self.input, &self.pool)
            .is_none_or(|environment| !(self.cold.is_inline_environment)(&environment))
    }

    /// True when native mode ends a group or an argument before the word
    /// `name`, as LaTeX does. Pandoc stops with an error there.
    pub(super) fn native_group_ends_at(&self, name: &str, until: Until) -> bool {
        self.native_features
            && matches!(until, Until::Close | Until::Argument | Until::Bracket)
            && (name == "end"
                || name == "begin" && self.block_environment_ahead()
                || until != Until::Close && self.fast_is_latex_block_only(name))
    }

    #[inline]
    pub(super) fn inline_word(
        &mut self,
        tok: Tok,
        source: &str,
        name: &str,
        out: &mut Inlines,
        until: Until,
    ) -> R<()> {
        if matches!(until, Until::Argument | Until::Bracket) && self.fast_is_latex_block_only(name)
        {
            return Err(self.block_in_argument());
        }
        if self.fast_is_active_definition(name) {
            self.commit_body();
        }
        self.check_argument(name, 1)?;
        if name == "begin"
            && matches!(until, Until::Close | Until::Argument | Until::Bracket)
            && self.block_environment_ahead()
        {
            return Err(self.error_at(&tok, "unexpected \\begin"));
        }
        let depth = self.next_depth();
        if !self.finished
            && self.pending.is_empty()
            && self.skips.is_empty()
            && self.recorders.is_empty()
            && self.spans.is_none()
        {
            self.last_origin = None;
            self.last_depth = 0;
            self.position += 1;
            self.expansion_call = None;
            self.bumps += 1;
        } else {
            self.bump();
        }
        if name == "end" {
            return Err(self.error_at(&tok, "unexpected \\end"));
        }
        self.skip_overlay(true);
        if self.fast_is_active_definition(name) {
            let origin = self.tok_origin(&tok);
            (self.cold.definition)(self, name, origin)?;
        } else {
            self.nested(|parser| {
                if !known_words::is_maybe_known_word_for(name.as_bytes(), parser.native_features) {
                    return parser.unknown_inline(source, out);
                }
                match name {
                    "emph" | "textit" | "textsl" | "textbf" => {
                        if parser
                            .peek_raw()
                            .is_some_and(|t| t.kind() == Kind::Other('*'))
                        {
                            parser.bump();
                            parser.skip_word_spaces();
                        }
                        parser.require_text_argument()?;
                        let mut content = parser.argument_inlines_buf()?;
                        let wrap: fn(Vec<Inline>) -> Inline = if name == "textbf" {
                            Inline::Strong
                        } else {
                            Inline::Emph
                        };
                        push_extracting_spaces_from(out, &mut content, wrap);
                        parser.recycle_inlines(content);
                        Ok(())
                    }
                    "texttt" => {
                        if parser
                            .peek_raw()
                            .is_some_and(|t| t.kind() == Kind::Other('*'))
                        {
                            parser.bump();
                            parser.skip_word_spaces();
                        }
                        parser.require_text_argument()?;
                        parser.code_text += 1;
                        let content = parser.argument_inlines_buf();
                        parser.code_text -= 1;
                        let mut content = content?;
                        code_inlines_into(&mut content.0, out);
                        parser.recycle_inlines(content);
                        Ok(())
                    }
                    "url"
                        if parser
                            .peek_raw()
                            .is_some_and(|t| t.literal_tag() == KindTag::Open)
                            && parser.next_group_has_no_backslash() =>
                    {
                        let url = parser.argument_text()?;
                        let url = unescape(&url, URL_ESCAPES);
                        out.push(Inline::link(
                            Attr::new("", vec!["uri".into_text()], vec![]),
                            vec![Inline::Str(url.clone())],
                            weavon_ast::Target::new(url, ""),
                        ));
                        Ok(())
                    }
                    "href"
                        if parser
                            .peek_raw()
                            .is_some_and(|t| t.literal_tag() == KindTag::Open)
                            && parser.next_group_has_no_backslash() =>
                    {
                        let url = parser.argument_text()?;
                        let url = unescape(&url, URL_ESCAPES);
                        parser.require_link_text()?;
                        let text = parser.argument_inlines_untrimmed()?;
                        out.push(Inline::link(
                            Attr::default(),
                            text,
                            weavon_ast::Target::new(url, ""),
                        ));
                        Ok(())
                    }
                    "textless" | "textgreater" | "textbackslash" | "textasciitilde"
                    | "textquotesingle" | "textasciigrave" => {
                        if parser
                            .peek_raw()
                            .is_some_and(|t| t.kind() == Kind::Other('*'))
                        {
                            parser.bump();
                            parser.skip_word_spaces();
                        }
                        if let Some(text) = letter_symbol(name) {
                            parser.skip_word_spaces();
                            out.push_str(text);
                        }
                        Ok(())
                    }
                    _ => (parser.cold.command)(parser, name, source, depth, out, until),
                }
            })?;
        }
        Ok(())
    }

    fn inline_untracked(&mut self, out: &mut Inlines, until: Until) -> R<()> {
        if self.field.is_some()
            && let Some(name) = (self.cold.field_definition_name)(self)
        {
            self.start_record();
            let result = (self.cold.consume_field_definition)(self, &name);
            let raw = self.stop_record();
            result?;
            out.push(Inline::raw_inline(Format::new("latex"), raw));
            return Ok(());
        }
        if let Some(&tok) = self.peek_raw() {
            if tok.tag() == KindTag::Word {
                let source = self.tok_text_cow(&tok);
                let name = source.strip_prefix('\\').unwrap_or(&source);
                return self.inline_word(tok, &source, name, out, until);
            }
            if let Kind::Param(n @ 1..) = tok.kind() {
                if self.field.is_some() {
                    return Err(self.error_at(&tok, "unexpected macro parameter"));
                }
                if self.group_level > 0 {
                    return Err(self.error_at(&tok, &weavon_ast::join_text!("unexpected #", n)));
                }
                return Err(self.unexpected());
            }
        }
        let unclosed_group_word = self.unclosed_group_word_ahead();
        let Some(tok) = self.bump() else {
            return Ok(());
        };
        match tok.kind() {
            Kind::Open if unclosed_group_word => {}
            Kind::Letters => out.push_str(self.tok_text(&tok)),
            Kind::Space => out.push(Inline::Space),
            Kind::Newline | Kind::Par => out.push(Inline::SoftBreak),
            Kind::Comment | Kind::Close => {}
            Kind::Tilde => out.push_str(NBSP),
            Kind::Open => {
                let mut inner_buf = if self.whole_group_after(0) {
                    self.group(Self::argument_inlines_buf)?
                } else {
                    self.group(|parser| {
                        parser.inlines(if until == Until::Argument {
                            Until::Argument
                        } else {
                            Until::Close
                        })
                    })?
                };
                if let Err(err) = self.close_group() {
                    self.recycle_inlines(inner_buf);
                    return Err(err);
                }
                if !inner_buf.0.is_empty() {
                    match self.field {
                        Some(FieldOptions {
                            keep_brace_spans: false,
                        }) => {
                            out.append_from(&mut inner_buf);
                            self.recycle_inlines(inner_buf);
                        }
                        Some(FieldOptions {
                            keep_brace_spans: true,
                        }) => {
                            let mut attr = Attr::default();
                            if inner_buf.0.iter().any(|inline| matches!(inline, Inline::Str(text)
                                if text.split([' ', '-']).any(|word| word.starts_with(char::is_lowercase))))
                            {
                                attr.classes.push("nocase".into_text());
                            }
                            let inner = self.finish_inlines(inner_buf);
                            out.push(Inline::span(attr, inner));
                        }
                        None => {
                            let inner = self.finish_inlines(inner_buf);
                            out.push(Inline::span(Attr::default(), inner));
                        }
                    }
                } else {
                    self.recycle_inlines(inner_buf);
                    if self.tok_text(&tok).starts_with("\\begingroup") {
                        self.star();
                        (self.cold.raw_inline_suffix)(self)?;
                    }
                }
            }
            Kind::Dollar => self.dollar_math(out)?,
            Kind::Tab => {
                if self.field.is_none() {
                    let pos = self.tok_source_pos(&tok);
                    self.context
                        .report(LogMessage::ParsingUnescaped("&".into(), pos));
                }
                out.push_char('&');
            }
            Kind::Param(_) if self.field.is_some() && tok.span.len() > 1 => {
                return Err(self.error_at(&tok, "unexpected macro parameter"));
            }
            Kind::Param(_) => {
                if self.field.is_none() {
                    let (line, column) = self.tok_position(&tok);
                    self.context.report(LogMessage::ParsingUnescaped(
                        "#".into(),
                        SourcePos::new(self.source_name.as_str(), line, column),
                    ));
                }
                out.push_char('#');
            }
            Kind::Sup => out.push_char('^'),
            Kind::Sub => out.push_char('_'),
            Kind::Other(c) => self.punctuation(c, out, until)?,
            Kind::Symbol('!' | ':' | ';') => {
                let source = self.tok_text_cow(&tok);
                self.unknown_inline(&source, out)?;
            }
            Kind::Symbol(c) => self.symbol(c, out)?,
            Kind::Verb { .. } => {
                let body = weavon_core::shared::text_from(self.verb_body(&tok));
                out.push(Inline::code(Attr::default(), body));
            }
            Kind::InlineCode(idx) => {
                let (language, text) = self.pool.inline_code(self.input, idx);
                out.push(Inline::code(
                    Attr::new("", language.map(Text::new).into_iter().collect(), vec![]),
                    weavon_core::shared::text_from(text),
                ));
            }
            Kind::Verbatim => {
                let body = weavon_core::shared::text_from(self.tok_text(&tok));
                out.push(Inline::code(Attr::default(), body));
            }
            Kind::Word => {}
        }
        Ok(())
    }

    fn block_in_argument(&mut self) -> Stop {
        self.bump();
        self.skip_word_spaces();
        if self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Open)
        {
            let mut depth = self.depth;
            for tok in self.scan() {
                match tok.kind() {
                    Kind::Open => {
                        depth += 1;
                        if depth > self.max_depth {
                            return Stop::TooDeep;
                        }
                    }
                    Kind::Close => {
                        depth -= 1;
                        if depth == self.depth {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        self.unexpected_word()
    }
}

/// The characters that Pandoc reads without their `\` in a URL.
pub const URL_ESCAPES: &str = "#$%&\\^_~{}";

/// The text without the `\` before each character of `escaped`.
pub fn unescape(text: &str, escaped: &str) -> Text {
    let mut out = Text::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match chars.next_if(|next| c == '\\' && escaped.contains(*next)) {
            Some(next) => out.push(next),
            None => out.push(c),
        }
    }
    out
}
