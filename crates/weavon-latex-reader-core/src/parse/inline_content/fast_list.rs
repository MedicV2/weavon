use super::*;
use weavon_core::shared::text_from;

impl<'a, 'c> Parser<'a, 'c> {
    pub(super) fn fast_list(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        self.skip_argument_tokens();
        let opened = self.bumps;
        self.skip_spaces();
        let first_non_blank = self.scan().find(|tok| {
            !matches!(
                tok.tag(),
                KindTag::Par | KindTag::Space | KindTag::Newline | KindTag::Comment
            )
        });
        if first_non_blank.is_some_and(|tok| match tok.kind() {
            Kind::Other('[') => true,
            Kind::Word => {
                !self.word_bytes_cannot_expand(self.tok_text(tok).as_bytes())
                    || matches!(self.tok_word(tok), Some("setcounter" | "addtocounter"))
            }
            Kind::Symbol(_) => !self.macros.is_empty(),
            _ => false,
        }) {
            return Ok(false);
        }
        match self.fast_list_body(name, opened) {
            Ok(block) => {
                if self.peek_raw().is_none() {
                    self.ends_inside(&format!(
                        "unexpected end of input\nexpecting \\end{{{name}}}"
                    ))?;
                }
                if self.environment_name_ahead_cow().as_deref() != Some(name) {
                    return Err(Stop::Unexpected(
                        format!("expecting \\end{{{name}}}").into(),
                    ));
                }
                blocks.push(block);
                self.end_environment();
                Ok(true)
            }
            Err(Stop::NestedDocument) => {
                if !self.skip_environment_body(name) {
                    self.ends_inside(&format!(
                        "unexpected end of input\nexpecting \\end{{{name}}}"
                    ))?;
                }
                Ok(true)
            }
            Err(err) => Err(err),
        }
    }

    fn fast_list_body(&mut self, name: &str, opened: usize) -> R<Block> {
        self.skip_blank();
        let bare = if name == "enumerate" {
            true
        } else {
            self.bumps == opened
        };
        let counted = self.bumps;
        let mut items = Vec::new();
        let mut lead = Vec::new();
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            self.skip_blank();
            match self.fast_list_step(name, &mut items)? {
                LoopStep::Continue => continue,
                LoopStep::Break => break,
                LoopStep::Fallback => {}
            }
            let Some(kind) = self.peek_kind()? else {
                break;
            };
            let next_word = if kind == Kind::Word {
                self.peek_raw().and_then(|tok| self.tok_word(tok))
            } else {
                None
            };
            if next_word != Some("item") {
                if next_word == Some("end") {
                    break;
                }
                let before = self.bumps;
                let part = self.blocks(End::Item(name))?;
                if items.is_empty() {
                    lead.extend(part);
                }
                if self.bumps == before {
                    self.bump();
                }
                continue;
            }
            self.bump();
            self.skip_word_spaces();
            self.skip_overlay(false);
            // Pandoc keeps no definition from the label of a list item.
            let _ = self.scope(|parser| parser.bracket_inlines())?;
            self.skip_options()?;
            let content = self.blocks(End::Item(name))?;
            items.push(content);
        }
        Ok(if items.is_empty() && bare && self.bumps == counted {
            if name == "itemize" {
                Block::BulletList(items)
            } else {
                Block::ordered_list(
                    weavon_ast::ListAttributes {
                        start: 1,
                        style: weavon_ast::ListNumberStyle::DefaultStyle,
                        delim: weavon_ast::ListNumberDelim::DefaultDelim,
                    },
                    items,
                )
            }
        } else if items.is_empty() {
            Block::div(Attr::new("", vec![text_from(name)], vec![]), lead)
        } else if name == "itemize" {
            Block::BulletList(items)
        } else {
            Block::ordered_list(
                weavon_ast::ListAttributes {
                    start: 1,
                    style: weavon_ast::ListNumberStyle::DefaultStyle,
                    delim: weavon_ast::ListNumberDelim::DefaultDelim,
                },
                items,
            )
        })
    }

    fn skip_environment_body(&mut self, name: &str) -> bool {
        let mut nesting = 0usize;
        while let Some(tok) = self.peek_raw() {
            let begins = self.is_word(tok, "begin");
            let ends = self.is_word(tok, "end");
            if begins || ends {
                let ahead = self.environment_name_ahead_cow();
                if ahead.as_deref() == Some(name) {
                    if ends && nesting == 0 {
                        self.bump();
                        self.skip_argument_tokens();
                        return true;
                    }
                    if begins {
                        nesting += 1;
                    } else {
                        nesting -= 1;
                    }
                }
            }
            self.bump();
        }
        false
    }

    pub(super) fn skip_raw_environment(&mut self, name: &str) -> R<()> {
        self.bump();
        self.skip_argument_tokens();
        let mut nesting = 0usize;
        let mut rounds = Rounds::default();
        while let Some(kind) = self.peek_kind()? {
            self.round(&mut rounds)?;
            if kind == Kind::Word
                && let Some(word) = self.peek_raw().and_then(|tok| self.tok_word(tok))
                && (word == "begin" || word == "end")
                && self.environment_name_ahead_cow().as_deref() == Some(name)
            {
                if word == "end" && nesting == 0 {
                    self.bump();
                    self.skip_argument_tokens();
                    return Ok(());
                }
                if word == "begin" {
                    nesting += 1;
                } else {
                    nesting -= 1;
                }
            }
            self.bump();
        }
        self.ends_inside(&format!(
            "unexpected end of input\nexpecting \\end{{{name}}}"
        ))
    }

    fn fast_list_step(&mut self, name: &str, items: &mut Vec<Vec<Block>>) -> R<LoopStep> {
        if self.finished
            || !self.pending.is_empty()
            || !self.skips.is_empty()
            || !self.recorders.is_empty()
        {
            return Ok(LoopStep::Fallback);
        }
        let Some(&tok) = self.tokens.get(self.position) else {
            return Ok(LoopStep::Fallback);
        };
        if tok.tag() != KindTag::Word || !tok.span.is_source() || tok.frozen {
            return Ok(LoopStep::Fallback);
        }
        let start = tok.span.byte_start();
        let src = self.input.at(start..start + tok.span.len());
        if !self.word_bytes_cannot_expand(src.as_bytes()) {
            return Ok(LoopStep::Fallback);
        }
        let w = src.strip_prefix('\\').unwrap_or(src);
        if w == "end" {
            return Ok(LoopStep::Break);
        }
        if w == "item" {
            return self.fast_item(name, items);
        }
        if w == "def" && self.extensions.contains(Extension::LatexMacros) && !self.global {
            return Ok(self.fast_def());
        }
        if self.flags.is_empty()
            && self.copies == 0
            && !known_words::is_maybe_known_word_for(w.as_bytes(), self.native_features)
        {
            return Ok(self.fast_list_word(tok, w));
        }
        Ok(LoopStep::Fallback)
    }

    #[inline(always)]
    fn fast_item(&mut self, name: &str, items: &mut Vec<Vec<Block>>) -> R<LoopStep> {
        let mut look = self.position + 1;
        while self
            .tokens
            .get(look)
            .is_some_and(|t| t.tag() == KindTag::Space)
        {
            look += 1;
        }
        if self
            .tokens
            .get(look)
            .is_some_and(|t| t.tag() == KindTag::Other && t.raw_payload() == u32::from(b'<'))
        {
            return Ok(LoopStep::Fallback);
        }
        while self.tokens.get(look).is_some_and(|t| {
            matches!(
                t.tag(),
                KindTag::Space | KindTag::Newline | KindTag::Comment
            )
        }) {
            look += 1;
        }
        let has_plain_body = self.tokens.get(look).is_some_and(|t| {
            matches!(
                t.tag(),
                KindTag::TextRun | KindTag::Letters | KindTag::Tilde
            ) || (t.tag() == KindTag::Other && t.raw_payload() != u32::from(b'['))
        });
        if !has_plain_body {
            return Ok(LoopStep::Fallback);
        }
        self.bumps += look - self.position;
        self.position = look;
        self.expansion_call = None;
        let mut inlines = self.take_inlines();
        let read = self.inlines_into_trimmed(&mut inlines, Until::Paragraph);
        let trimmed = self.finish_inlines_trimmed(inlines);
        read?;
        self.skip_blank();
        let single_para = !self.finished
            && self.pending.is_empty()
            && self.skips.is_empty()
            && self.recorders.is_empty()
            && self.tokens.get(self.position).is_some_and(|next_tok| {
                next_tok.tag() == KindTag::Word
                    && next_tok.span.is_source()
                    && !next_tok.frozen
                    && {
                        let s = next_tok.span.byte_start();
                        let nsrc = self.input.at(s..s + next_tok.span.len());
                        self.word_bytes_cannot_expand(nsrc.as_bytes())
                            && match nsrc.strip_prefix('\\') {
                                Some("item") => true,
                                Some("end") => {
                                    self.environment_name_ahead_cow().as_deref() == Some(name)
                                }
                                _ => false,
                            }
                    }
            });
        if single_para {
            let content = if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![Block::Para(trimmed)]
            };
            items.push(content);
            return Ok(LoopStep::Continue);
        }
        let mut content = Vec::with_capacity(2);
        if !trimmed.is_empty() {
            content.push(Block::Para(trimmed));
        }
        self.blocks_into(&mut content, End::Item(name))?;
        items.push(content);
        Ok(LoopStep::Continue)
    }

    #[inline(always)]
    fn fast_def(&mut self) -> LoopStep {
        let mut scan = self.position + 1;
        while self
            .tokens
            .get(scan)
            .is_some_and(|t| t.tag() == KindTag::Space)
        {
            scan += 1;
        }
        if let Some(&name_tok) = self.tokens.get(scan)
            && name_tok.tag() == KindTag::Word
            && let Some(def_name) = self.tok_word(&name_tok)
            && !weavon_ast::is_name!(
                def_name,
                "pandocbounded" | "pandocfootnotemark" | "pandocfootnotetext"
            )
            && self
                .tokens
                .get(scan + 1)
                .is_some_and(|t| t.tag() == KindTag::Open)
        {
            let def_name = text_from(def_name);
            let body_start = scan + 2;
            let mut idx = body_start;
            let mut nesting = 0usize;
            let mut close_pos = None;
            while let Some(&t) = self.tokens.get(idx) {
                match t.tag() {
                    KindTag::TextRun => break,
                    KindTag::Open => nesting += 1,
                    KindTag::Close if nesting == 0 => {
                        close_pos = Some(idx);
                        break;
                    }
                    KindTag::Close => nesting -= 1,
                    _ => {}
                }
                idx += 1;
            }
            if let Some(end_idx) = close_pos {
                self.macros.define(
                    def_name,
                    Macro {
                        parameters: 0,
                        default: None,
                        signature: None,
                        body: std::sync::Arc::from(self.tokens.at(body_start..end_idx)),
                        delimiters: None,
                        from_package: self.package_end.is_some(),
                    },
                    self.group_level,
                    false,
                );
                self.bumps += end_idx + 1 - self.position;
                self.position = end_idx + 1;
                self.expansion_call = None;
                return LoopStep::Continue;
            }
        }
        LoopStep::Fallback
    }

    #[inline(always)]
    fn fast_list_word(&mut self, tok: Tok, w: &str) -> LoopStep {
        let start = tok.span.byte_start();
        let mut scan = self.position + 1;
        if w.as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'@' || *b >= 0x80)
        {
            while self
                .tokens
                .get(scan)
                .is_some_and(|t| t.tag() == KindTag::Space)
            {
                scan += 1;
            }
        }
        if let Some(&next) = self.tokens.get(scan)
            && next.span.is_source()
            && next.tag() != KindTag::Open
            && raw_fast::raw_options_end(&self.tokens, scan, &mut 0) == Some(scan)
            && !raw_fast::may_start_raw_dimension(&self.tokens, scan, self.input, &self.pool)
        {
            let suffix_end = if scan == self.position + 1 {
                start + tok.span.len()
            } else {
                let first_suffix = self.tokens.copy_at(self.position + 1);
                let last_suffix = self.tokens.copy_at(scan - 1);
                if first_suffix.span.is_source()
                    && last_suffix.span.is_source()
                    && first_suffix.span.byte_start() == start + tok.span.len()
                {
                    last_suffix.span.byte_start() + last_suffix.span.len()
                } else {
                    return LoopStep::Fallback;
                }
            };
            if self.context.records_info() {
                let raw = text_from(self.input.at(start..suffix_end));
                let (line, column) = self.offset_line_column(next.span.byte_start());
                self.context.report(LogMessage::SkippedContent(
                    raw,
                    SourcePos::new(self.source_name.clone(), line, column),
                ));
            }
            self.bumps += scan - self.position;
            self.position = scan;
            self.expansion_call = None;
            return LoopStep::Continue;
        }
        LoopStep::Fallback
    }

    pub(super) fn heading_fast(
        &mut self,
        level: i64,
        section: Option<Sectioning>,
        title: Vec<Inline>,
        blocks: &mut Vec<Block>,
    ) -> R<()> {
        let mut attr = Attr::default();
        if section.is_none_or(|section| section.star) {
            attr.classes.push("unnumbered".into());
        }
        let number = section.and_then(|section| self.sections.count(section));
        self.skip_blank();
        if self
            .peek_raw()
            .is_some_and(|tok| self.is_word(tok, "label"))
        {
            self.bump();
            attr.id = self.argument_text()?;
            self.identifiers.register(&attr.id);
            if let Some(number) = number {
                self.section_numbers.push((attr.id.clone(), number));
            }
        }
        if attr.id.is_empty() && self.extensions.contains(Extension::AutoIdentifiers) {
            let exts = self.extensions;
            attr.id = self
                .identifiers
                .unique(&weavon_core::shared::auto_identifier(&title, exts));
        }
        blocks.push(Block::header(level, attr, title));
        Ok(())
    }

    pub(super) fn next_group_has_no_backslash(&self) -> bool {
        if !self.finished && self.pending.is_empty() && self.skips.is_empty() {
            let mut at = self.position + 1;
            let mut nesting = 1usize;
            while let Some(&tok) = self.tokens.get(at) {
                at += 1;
                match tok.literal_tag() {
                    KindTag::Open => nesting += 1,
                    KindTag::Close => {
                        nesting -= 1;
                        if nesting == 0 {
                            return true;
                        }
                    }
                    KindTag::Word | KindTag::Symbol => return false,
                    KindTag::Verbatim | KindTag::Verb | KindTag::InlineCode
                        if self.tok_text(&tok).as_bytes().contains(&b'\\') =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
        }
        false
    }
}
