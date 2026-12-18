use super::*;
use weavon_core::shared::text_from;

impl<'a, 'c> Parser<'a, 'c> {
    pub fn blocks(&mut self, end: End) -> R<Vec<Block>> {
        let mut blocks = if matches!(end, End::Input | End::Environment("document")) {
            Vec::with_capacity((self.input_tokens / 64).min(16_384))
        } else {
            Vec::new()
        };
        self.blocks_into(&mut blocks, end)?;
        Ok(blocks)
    }

    /// The blocks up to `end`. On an error, `blocks` holds the blocks before it.
    pub fn blocks_into(&mut self, blocks: &mut Vec<Block>, end: End) -> R<()> {
        let mut rounds = Rounds::default();
        let mut span_round = None;
        loop {
            self.mark_body_progress();
            if self.spans.is_none()
                && !self.finished
                && self.pending.is_empty()
                && self.skips.is_empty()
                && self.recorders.is_empty()
            {
                let mut pos = self.position;
                let input_bytes = self.input.as_bytes();
                while let Some(&tok) = self.tokens.get(pos) {
                    match tok.tag() {
                        KindTag::Space | KindTag::Newline | KindTag::Comment => pos += 1,
                        KindTag::Par
                            if tok.span.is_source()
                                && input_bytes.get(tok.span.byte_start()) != Some(&b'\\') =>
                        {
                            pos += 1;
                        }
                        _ => break,
                    }
                }
                if pos > self.position {
                    self.bumps += pos - self.position;
                    self.position = pos;
                    self.expansion_call = None;
                    // A space, a line end or a comment is a complete first
                    // element of an environment body.
                    self.mark_body_progress();
                }
            } else if self.spans.is_some() {
                self.finish_span_round(span_round.take(), blocks);
                span_round = self
                    .source_start()
                    .zip(self.spans.as_ref().map(weavon_core::SpanRecorder::mark))
                    .map(|(start, mark)| (start, blocks.len(), mark));
            }
            self.block_start = true;
            let peeked = self.peek_kind();
            self.block_start = false;
            let Some(kind) = peeked? else {
                break;
            };
            self.round(&mut rounds)?;
            if kind == Kind::Word {
                match self.block_word(blocks, end)? {
                    LoopStep::Break => break,
                    LoopStep::Continue | LoopStep::Fallback => continue,
                }
            }
            match kind {
                Kind::Par
                    if self
                        .peek_raw()
                        .is_some_and(|tok| self.tok_text(tok) == "\\par") =>
                {
                    self.bump();
                    self.star();
                    self.skip_options()?;
                }
                Kind::Par | Kind::Space | Kind::Newline | Kind::Comment => {
                    self.bump();
                }
                // Pandoc reads a group word such as `\bgroup` at the start of
                // a block as a command, and not as a group.
                Kind::Open | Kind::Close
                    if !self.native_features
                        && (kind == Kind::Open || end != End::Close)
                        && self.peek_raw().is_some_and(Tok::is_group_word) =>
                {
                    if !(self.cold.raw_block_command)(self, blocks)? {
                        self.paragraph(blocks)?;
                    }
                }
                Kind::Close => match end {
                    End::Close => break,
                    // LaTeX goes on after a `}` that closes no group.
                    _ if self.native_features => {
                        self.bump();
                    }
                    End::Environment(name) | End::Item(name) => {
                        let message = format!("unexpected }}\nexpecting \\end{{{name}}}");
                        return Err(self
                            .peek_raw()
                            .map_or(Stop::Unexpected(Text::default()), |tok| {
                                self.error_at(tok, &message)
                            }));
                    }
                    _ if self.depth == self.top_depth
                        && !self.peek_raw().is_some_and(Tok::is_group_word) =>
                    {
                        return Err(self.unexpected());
                    }
                    _ => {
                        self.bump();
                    }
                },
                Kind::Open if self.unclosed_group_word_ahead() => {
                    self.bump();
                }
                Kind::Open if (self.cold.group_holds_block)(self) => {
                    let control_group = self
                        .bump()
                        .is_some_and(|tok| self.tok_text(&tok).starts_with("\\begingroup"));
                    let inner = if control_group {
                        self.nested(|parser| parser.blocks(End::Close))?
                    } else {
                        self.group(|parser| parser.blocks(End::Close))?
                    };
                    self.close_group()?;
                    blocks.extend(inner);
                }
                _ => self.paragraph(blocks)?,
            }
        }
        self.finish_span_round(span_round, blocks);
        Ok(())
    }

    #[inline(always)]
    fn block_word(&mut self, blocks: &mut Vec<Block>, end: End) -> R<LoopStep> {
        let word = self
            .peek_raw()
            .and_then(|tok| self.tok_word_cow(tok))
            .unwrap_or_default();
        if self.fast_is_active_definition(&word) {
            self.commit_body();
        }
        self.check_argument(&word, 1)?;
        if word == "end" {
            let ahead = self.environment_name_ahead_cow();
            if matches!(end, End::Environment(n) | End::Item(n) if Some(n) == ahead.as_deref()) {
                return Ok(LoopStep::Break);
            }
            if self.native_features {
                // In native mode, `\end` closes each open group, and
                // `\end{document}` each open environment. Other `\end`
                // commands that close no environment are skipped.
                if end == End::Close || end != End::Input && ahead.as_deref() == Some("document") {
                    return Ok(LoopStep::Break);
                }
                self.bump();
                self.skip_argument_tokens();
                return Ok(LoopStep::Continue);
            }
            return Err(self.stray_end(end));
        }
        if word == "item" && matches!(end, End::Item(_)) {
            return Ok(LoopStep::Break);
        }
        if word == "begin" {
            let environment = self.environment_name_ahead_cow().unwrap_or_default();
            if environment == "document"
                && (matches!(end, End::Item(_))
                    || self.copies == self.cell_copies && self.copies > 0)
            {
                return Err(Stop::NestedDocument);
            }
            if !self.raw_tex()
                && matches!(&*environment, "enumerate" | "itemize")
                && !self.environments.contains_key(&environment)
                && !self.theorems.contains(&environment)
                && self.pending.is_empty()
                && self.recorders.is_empty()
                && self.skips.is_empty()
                && self.spans.is_none()
                && !self.finished
            {
                let saved_pos = self.position;
                let saved_bumps = self.bumps;
                let saved_quotes = self.quote_kinds.len();
                let saved_sections = self.sections;
                let prev_len = blocks.len();
                let res = self.group(|parser| match parser.fast_list(&environment, blocks) {
                    Ok(handled) => Ok(handled),
                    Err(Stop::Unexpected(_)) => {
                        blocks.truncate(prev_len);
                        parser.position = saved_pos;
                        parser.pending.clear();
                        parser.pending_origins.clear();
                        parser.last_origin = None;
                        parser.expansion_call = None;
                        parser.profile_valid = 0;
                        parser.quote_kinds.truncate(saved_quotes);
                        parser.sections = saved_sections;
                        parser.skip_raw_environment(&environment)?;
                        Ok(true)
                    }
                    Err(err) => Err(err),
                });
                match res {
                    Ok(true) => return Ok(LoopStep::Continue),
                    Ok(false) => {
                        blocks.truncate(prev_len);
                        self.position = saved_pos;
                        self.bumps = saved_bumps;
                        self.overlay_end = usize::MAX;
                        self.pending.clear();
                        self.pending_origins.clear();
                        self.last_origin = None;
                        self.expansion_call = None;
                        self.profile_valid = 0;
                        self.quote_kinds.truncate(saved_quotes);
                        self.sections = saved_sections;
                    }
                    Err(err) => {
                        blocks.truncate(prev_len);
                        return Err(err);
                    }
                }
            }
            if !self.raw_tex()
                && matches!(&*environment, "Shaded" | "Highlighting")
                && !self.environments.contains_key(&environment)
                && !self.theorems.contains(&environment)
                && self.pending.is_empty()
                && self.recorders.is_empty()
                && self.skips.is_empty()
                && self.spans.is_none()
                && !self.finished
            {
                let saved_pos = self.position;
                let saved_quotes = self.quote_kinds.len();
                let saved_sections = self.sections;
                let prev_len = blocks.len();
                let res = self.group(|parser| {
                    let body_res: R<()> = (|| {
                        parser.bump();
                        parser.skip_argument_tokens();
                        parser.skip_options()?;
                        let inner = parser.blocks(End::Environment(&environment))?;
                        blocks.push(Block::div(
                            Attr::new("", vec![text_from(&environment)], vec![]),
                            inner,
                        ));
                        if parser.peek_raw().is_none() {
                            parser.ends_inside(&format!(
                                "unexpected end of input\nexpecting \\end{{{environment}}}"
                            ))?;
                        }
                        parser.end_environment();
                        Ok(())
                    })();
                    match body_res {
                        Ok(()) => Ok(()),
                        Err(Stop::Unexpected(_)) => {
                            blocks.truncate(prev_len);
                            parser.position = saved_pos;
                            parser.pending.clear();
                            parser.pending_origins.clear();
                            parser.last_origin = None;
                            parser.expansion_call = None;
                            parser.profile_valid = 0;
                            parser.quote_kinds.truncate(saved_quotes);
                            parser.sections = saved_sections;
                            parser.skip_raw_environment(&environment)
                        }
                        Err(err) => Err(err),
                    }
                });
                if let Err(err) = res {
                    blocks.truncate(prev_len);
                    return Err(err);
                }
                return Ok(LoopStep::Continue);
            }
            let is_math = (self.cold.begin_environment)(
                self,
                &environment,
                blocks,
                matches!(end, End::Item(_)),
            )?;
            if is_math {
                self.paragraph(blocks)?;
            }
            return Ok(LoopStep::Continue);
        }
        if let Some(unit) = SectionUnit::from_name(&word) {
            self.bump();
            self.skip_overlay(true);
            self.skip_word_spaces();
            let star = self.star();
            self.skip_options()?;
            let title = self.argument_inlines_untrimmed()?;
            self.heading_fast(
                unit.header_level() + self.level_offset,
                Some(Sectioning { unit, star }),
                title,
                blocks,
            )?;
            return Ok(LoopStep::Continue);
        }
        if !weavon_ast::is_name!(
            &*word,
            "emph" | "textbf" | "textit" | "texttt" | "href" | "url" | "cite" | "footnote"
        ) && (self.cold.block_command)(self, &word, blocks)?
        {
            return Ok(LoopStep::Continue);
        }
        self.paragraph(blocks)?;
        Ok(LoopStep::Continue)
    }

    fn finish_span_round(
        &mut self,
        round: Option<(usize, usize, weavon_core::spans::RecorderMark)>,
        blocks: &[Block],
    ) {
        let Some((start, count, mark)) = round else {
            return;
        };
        match blocks.get(count..) {
            Some([block]) => self.record_span(weavon_core::NodeKind::of_block(block), start),
            Some([_, _, ..]) => {}
            _ => {
                if let Some(recorder) = self.spans.as_mut() {
                    recorder.truncate(mark);
                }
            }
        }
    }

    fn stray_end(&mut self, end: End) -> Stop {
        match end {
            End::Environment(name) | End::Item(name) => {
                self.bump();
                let expecting = format!("expecting \\end{{{name}}}");
                self.skip_spaces();
                match self.peek_raw() {
                    Some(tok) if tok.tag() != KindTag::Open => self.error_at(
                        tok,
                        &format!("unexpected {}\n{expecting}", self.tok_first_text(tok)),
                    ),
                    _ => {
                        self.argument_tokens();
                        let SourcePos { line, column, .. } = self.position_of_next();
                        self.error_at_position(line, column, &expecting)
                    }
                }
            }
            End::Input if self.copies == 0 => self.unexpected(),
            End::Input | End::Close => self.unexpected_word(),
        }
    }

    /// A paragraph. It consumes one token at least, so that each loop
    /// that calls it ends.
    pub fn paragraph(&mut self, blocks: &mut Vec<Block>) -> R<()> {
        let before = self.bumps;
        let mut inlines = self.take_inlines();
        let read = self.inlines_into_trimmed(&mut inlines, Until::Paragraph);
        let trimmed = self.finish_inlines_trimmed(inlines);
        if !trimmed.is_empty() {
            blocks.push(Block::Para(trimmed));
        }
        read?;
        if self.bumps == before {
            self.bump();
        }
        Ok(())
    }

    /// Skips a Beamer overlay specification such as `<2>` or `<+->` after a
    /// command name, as Pandoc does after each control sequence. The spaces
    /// after it stay.
    pub fn skip_overlay(&mut self, after_word: bool) -> bool {
        let Some(len) = self.overlay_len(0, after_word) else {
            return false;
        };
        self.overlay_spaces.clear();
        let mut before = after_word;
        for _ in 0..len {
            match self.bump() {
                Some(tok) if before && tok.tag() == KindTag::Space => {
                    let text = self.tok_text_cow(&tok);
                    self.overlay_spaces.push_str(&text);
                }
                _ => before = false,
            }
        }
        self.overlay_end = self.bumps;
        true
    }

    /// A control word may have spaces before the overlay. The overlay holds
    /// only letters, digits, spaces, tabs and the characters `, + - | @ :`,
    /// and is not empty. An overlay of only letters must be the name of one
    /// Beamer mode, such as `handout`.
    pub fn overlay_len(&self, skip: usize, after_word: bool) -> Option<usize> {
        const MODES: [&str; 6] = [
            "beamer",
            "second",
            "handout",
            "trans",
            "presentation",
            "article",
        ];
        let mut tokens = self.scan().skip(skip).peekable();
        let mut spaces = 0;
        if after_word {
            while tokens.next_if(|tok| tok.tag() == KindTag::Space).is_some() {
                spaces += 1;
            }
        }
        tokens.next_if(|tok| tok.kind() == Kind::Other('<'))?;
        let mut inside = 0;
        let mut only_letters = true;
        let mut mode = false;
        for tok in tokens {
            match tok.kind() {
                Kind::Other('>') if inside > 0 && (!only_letters || mode && inside == 1) => {
                    return Some(spaces + inside + 2);
                }
                Kind::Letters if tok.tag() == KindTag::TextRun => {
                    inside += tok.bump_count();
                    only_letters = false;
                }
                Kind::Letters => {
                    let text = self.tok_text(tok);
                    mode = inside == 0 && MODES.contains(&text);
                    inside += 1;
                    only_letters &= text.chars().all(char::is_alphabetic);
                }
                Kind::Space => {
                    inside += 1;
                    only_letters = false;
                }
                Kind::Other(c)
                    if c.is_alphanumeric() || matches!(c, ',' | '+' | '-' | '|' | '@' | ':') =>
                {
                    inside += 1;
                    only_letters &= c.is_alphabetic();
                }
                _ => return None,
            }
        }
        None
    }
}
