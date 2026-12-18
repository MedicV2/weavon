use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

impl<'a, 'c> Parser<'a, 'c> {
    /// True when the group that the next token opens holds one group and
    /// spaces before it, nothing else. Pandoc reads the inner group as the
    /// argument: `\emph{{x}}` is `\emph{x}`, `\emph{{x} }` keeps a group.
    pub fn whole_group_ahead(&self) -> bool {
        self.whole_group_after(1)
    }

    /// `whole_group_ahead` for the group that opens `skip` tokens before the
    /// next token: 0 after its `{` was consumed.
    pub fn whole_group_after(&self, skip: usize) -> bool {
        if self.pending.is_empty() && self.skips.is_empty() && !plain_scans() {
            let base = self.raw_position();
            let mut at = base + skip;
            let Some(&first) = self.tokens.get(at) else {
                self.scanned.set(self.scanned.get() + skip);
                return false;
            };
            match first.tag() {
                KindTag::Open => {}
                KindTag::Space | KindTag::Newline => {
                    at += 1;
                    while self
                        .tokens
                        .get(at)
                        .is_some_and(|tok| matches!(tok.tag(), KindTag::Space | KindTag::Newline))
                    {
                        at += 1;
                    }
                    if !self
                        .tokens
                        .get(at)
                        .is_some_and(|tok| tok.tag() == KindTag::Open)
                    {
                        self.scanned.set(self.scanned.get() + at - base);
                        return false;
                    }
                }
                _ => {
                    self.scanned.set(self.scanned.get() + skip);
                    return false;
                }
            }
            self.scanned.set(self.scanned.get() + at - base);
            let ends = self.group_ends.get_or_init(|| match_groups(&self.tokens));
            let Some(&end) = ends.get(&at) else {
                return false;
            };
            return self
                .tokens
                .get(end + 1)
                .is_some_and(|tok| tok.tag() == KindTag::Close);
        }
        let mut tokens = self
            .scan()
            .skip(skip)
            .skip_while(|tok| matches!(tok.tag(), KindTag::Space | KindTag::Newline));
        if tokens.next().is_none_or(|tok| tok.tag() != KindTag::Open) {
            return false;
        }
        let mut nesting = 1usize;
        for tok in tokens.by_ref() {
            match tok.kind() {
                Kind::Open => nesting += 1,
                Kind::Close => {
                    nesting -= 1;
                    if nesting == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        nesting == 0 && tokens.next().is_some_and(|tok| tok.tag() == KindTag::Close)
    }

    /// True when the next token is a group word such as `\begingroup` and
    /// its group does not close. Pandoc ignores such a group word.
    pub fn unclosed_group_word_ahead(&self) -> bool {
        self.group_word_unclosed_in_input() && self.group_close_in_expansion().is_none()
    }

    /// True when the next token is a group word and no token of the input
    /// or of a pending expansion closes its group.
    pub fn group_word_unclosed_in_input(&self) -> bool {
        if !self.peek_raw().is_some_and(Tok::is_group_word) {
            return false;
        }
        if self.pending.is_empty() && self.skips.is_empty() && !plain_scans() {
            let ends = self.group_ends.get_or_init(|| match_groups(&self.tokens));
            return !ends.contains_key(&self.raw_position());
        }
        let indexed = !plain_scans();
        let scanned = if indexed {
            self.pending.len()
        } else {
            usize::MAX
        };
        let mut nesting = 0usize;
        for tok in self.scan().take(scanned) {
            match self.group_kind(tok) {
                Kind::Open => nesting += 1,
                Kind::Close if nesting == 1 => return false,
                Kind::Close => nesting = nesting.saturating_sub(1),
                _ => {}
            }
        }
        !indexed
            || !self
                .group_depths
                .get_or_init(|| GroupDepths::new(&self.tokens, |tok| self.group_kind(tok)))
                .closes(self.raw_position(), nesting)
    }

    #[inline]
    pub fn peek_kind(&mut self) -> R<Option<Kind>> {
        self.expand()?;
        Ok(self.peek_raw().map(|tok| tok.kind()))
    }

    #[inline]
    pub fn skip_spaces(&mut self) {
        while matches!(
            self.peek_raw().map(|tok| tok.kind()),
            Some(Kind::Space | Kind::Newline | Kind::Comment)
        ) {
            self.bump();
        }
    }

    #[inline]
    pub fn skip_blank(&mut self) {
        while matches!(
            self.peek_raw().map(|tok| tok.kind()),
            Some(Kind::Space | Kind::Newline | Kind::Comment | Kind::Par)
        ) {
            self.bump();
        }
    }

    /// Skips the spaces after a control word, as TeX does.
    #[inline]
    pub fn skip_word_spaces(&mut self) {
        if self.bumps == self.overlay_end {
            return;
        }
        while matches!(self.peek_raw().map(|tok| tok.kind()), Some(Kind::Space)) {
            self.bump();
        }
    }

    /// Pandoc keeps a starred `\label` as a label span in the text, also in
    /// a float.
    pub fn starred_label_at(&self, skip: usize) -> bool {
        self.scan()
            .skip(skip)
            .find(|tok| tok.tag() != KindTag::Space)
            .is_some_and(|tok| tok.kind() == Kind::Other('*'))
    }

    pub fn label_star(&mut self) {
        if self.starred_label_at(0) {
            while self
                .peek_raw()
                .is_some_and(|tok| tok.tag() == KindTag::Space)
            {
                self.bump();
            }
            self.bump();
        }
    }

    #[inline]
    pub fn star(&mut self) -> bool {
        if matches!(
            self.peek_raw().map(|tok| tok.kind()),
            Some(Kind::Other('*'))
        ) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// The tokens of a `{...}` group without its braces, or of one token.
    /// One letter of a run of letters is one token, as in TeX. Only a `{`
    /// and a `}` count as braces here. A group word such as `\begingroup`
    /// is one token.
    pub fn argument_tokens(&mut self) -> Option<Vec<Tok>> {
        self.skip_spaces();
        let next = *self.peek_raw()?;
        match next.literal_kind() {
            Kind::Open => {
                self.bump();
                Some(self.tokens_until_close())
            }
            Kind::Close | Kind::Par => None,
            Kind::Letters if self.tok_text(&next).chars().nth(1).is_some() => {
                let tok = self.bump()?;
                let text = self.tok_text(&tok);
                let mut letters: Vec<Tok> = text
                    .char_indices()
                    .map(|(offset, ch)| {
                        Tok::with_meta(
                            Kind::Letters,
                            tok.span.slice(offset, ch.len_utf8()),
                            tok.depth,
                            tok.frozen,
                        )
                    })
                    .collect();
                let first = letters.remove_at(0);
                self.pending.extend(letters.into_iter().rev());
                Some(vec![first])
            }
            _ => self.bump().map(|tok| vec![tok]),
        }
    }

    /// The tokens of an argument of a definition. Pandoc reads the argument
    /// after blank lines, and stops when the input ends before the argument
    /// or inside its braces.
    pub fn definition_argument(&mut self) -> R<Vec<Tok>> {
        self.require_text_argument()?;
        self.closed_argument()
    }

    /// The tokens of an argument, or none at the end of the input. Pandoc
    /// stops when the input ends inside the braces of the argument.
    pub fn closed_argument(&mut self) -> R<Vec<Tok>> {
        self.skip_spaces();
        if !self
            .peek_raw()
            .is_some_and(|tok| tok.literal_tag() == KindTag::Open)
        {
            return Ok(self.argument_tokens().unwrap_or_default());
        }
        self.bump();
        let (tokens, closed) = self.tokens_until_close_or_end();
        if !closed {
            self.ends_inside("unexpected end of input")?;
        }
        Ok(tokens)
    }

    /// The tokens up to the `}` that closes the current group, which it consumes.
    pub fn tokens_until_close(&mut self) -> Vec<Tok> {
        self.tokens_until_close_or_end().0
    }

    /// `tokens_until_close`, and false when the input ends before the `}`.
    pub fn tokens_until_close_or_end(&mut self) -> (Vec<Tok>, bool) {
        let mut nesting = 0usize;
        let mut out = Vec::new();
        while let Some(tok) = self.bump() {
            match tok.literal_kind() {
                Kind::Open => nesting += 1,
                Kind::Close if nesting == 0 => return (out, true),
                Kind::Close => nesting -= 1,
                _ => {}
            }
            out.push(tok);
        }
        (out, false)
    }

    /// Consumes tokens up to and including the matching `}`, without
    /// allocating a `Vec<Tok>`. Returns false if input ends before `}`.
    pub fn skip_until_close_or_end(&mut self) -> bool {
        let mut nesting = 0usize;
        while let Some(tok) = self.bump() {
            match tok.literal_kind() {
                Kind::Open => nesting += 1,
                Kind::Close if nesting == 0 => return true,
                Kind::Close => nesting -= 1,
                _ => {}
            }
        }
        false
    }

    /// The source text of a required argument, without macro expansion.
    pub fn argument_source_text(&mut self) -> Text {
        self.argument_tokens()
            .map(|tokens| self.tokens_text(&tokens))
            .unwrap_or_default()
    }

    /// Consumes a `{...}` group or single token like `argument_tokens`,
    /// without allocating a `Vec<Tok>`.
    pub fn skip_argument_tokens(&mut self) {
        if !self.finished
            && self.pending.is_empty()
            && self.skips.is_empty()
            && self.recorders.is_empty()
            && let Some([open, inner, close]) = self.tokens.get(self.position..self.position + 3)
            && open.literal_tag() == KindTag::Open
            && !matches!(inner.literal_tag(), KindTag::Open | KindTag::Close)
            && close.literal_tag() == KindTag::Close
        {
            let inner_bumps = inner.bump_count();
            self.position += 3;
            self.bumps += 2 + inner_bumps;
            self.expansion_call = None;
            return;
        }
        self.skip_spaces();
        let Some(&next) = self.peek_raw() else {
            return;
        };
        match next.literal_kind() {
            Kind::Open => {
                self.bump();
                self.skip_until_close_or_end();
            }
            Kind::Close | Kind::Par => {}
            Kind::Letters if self.tok_text(&next).chars().nth(1).is_some() => {
                let Some(tok) = self.bump() else { return };
                let text = self.tok_text(&tok);
                let mut chars = text.chars();
                if let Some(first_ch) = chars.next() {
                    let first_len = first_ch.len_utf8();
                    if text.len() > first_len {
                        let rest = Tok::with_meta(
                            Kind::Letters,
                            tok.span.slice(first_len, text.len() - first_len),
                            tok.depth,
                            tok.frozen,
                        );
                        self.pending.push(rest);
                    }
                }
            }
            _ => {
                self.bump();
            }
        }
    }

    /// The text of a required argument after macro expansion, as Pandoc
    /// reads keys, labels, paths and names.
    pub fn argument_text(&mut self) -> R<Text> {
        self.skip_spaces();
        if !self.finished
            && self.pending.is_empty()
            && self.skips.is_empty()
            && self.recorders.is_empty()
            && self
                .tokens
                .get(self.position)
                .is_some_and(|tok| tok.tag() == KindTag::Open && tok.span.is_source())
        {
            // Fast path: scan contiguous source tokens until matching `}` when
            // no macro-expandable token (`Word`, or `Symbol` with macros) appears.
            let check_symbols =
                !self.macros.is_empty() && self.extensions.contains(Extension::LatexMacros);
            let mut idx = self.position + 1;
            let mut nesting = 0usize;
            let start_byte = self.tokens[self.position].span.byte_start()
                + self.tokens[self.position].span.len();
            let mut expected_byte = start_byte;
            let mut fast_end = None;
            let mut extra_bumps = 0usize;
            while let Some(tok) = self.tokens.get(idx) {
                if !tok.span.is_source() || tok.span.byte_start() != expected_byte {
                    break;
                }
                match tok.tag() {
                    KindTag::Word => break,
                    _ if tok.is_group_word() => break,
                    KindTag::Symbol if check_symbols => break,
                    KindTag::Open => nesting += 1,
                    KindTag::Close if nesting == 0 => {
                        fast_end = Some((idx, expected_byte));
                        break;
                    }
                    KindTag::Close => nesting -= 1,
                    KindTag::TextRun => {
                        extra_bumps += tok.raw_payload() as usize * 2 - 2;
                    }
                    _ => {}
                }
                expected_byte += tok.span.len();
                idx += 1;
            }
            if let Some((close_idx, end_byte)) = fast_end {
                let consumed = close_idx + 1 - self.position + extra_bumps;
                self.position = close_idx + 1;
                self.bumps += consumed;
                self.expansion_call = None;
                return Ok(text_from(self.input.at(start_byte..end_byte)));
            }
        }
        self.argument_text_with(false, |_| true)
    }

    pub fn argument_text_with(
        &mut self,
        required_end: bool,
        mut keep: impl FnMut(&Tok) -> bool,
    ) -> R<Text> {
        self.skip_spaces();
        if !self
            .peek_raw()
            .is_some_and(|tok| tok.literal_tag() == KindTag::Open)
        {
            return Ok(self.argument_source_text());
        }
        self.bump();
        let mut nesting = 0usize;
        let mut text = Text::default();
        let mut rounds = Rounds::default();
        while let Some(kind) = self.peek_kind()? {
            self.round(&mut rounds)?;
            match self.peek_raw().map_or(kind, Tok::literal_kind) {
                Kind::Open => nesting += 1,
                Kind::Close if nesting == 0 => {
                    self.bump();
                    return Ok(text);
                }
                Kind::Close => nesting -= 1,
                _ => {}
            }
            if let Some(tok) = self.bump().filter(&mut keep) {
                text.push_str(self.tok_text(&tok));
            }
        }
        if required_end {
            self.ends_inside("unexpected ()")?;
        }
        Ok(text)
    }

    pub fn inlines_of(&mut self, tokens: Vec<Tok>) -> R<Vec<Inline>> {
        self.scope(|parser| parser.option_inlines_of(tokens))
    }

    /// The inlines of the tokens of an option. An option is not a group, so
    /// a definition in it stays after it.
    pub fn option_inlines_of(&mut self, tokens: Vec<Tok>) -> R<Vec<Inline>> {
        self.with_tokens(tokens, |parser| {
            let inlines = parser.inlines(Until::Close)?;
            Ok(parser.finish_inlines_trimmed(inlines))
        })
    }

    pub fn inlines_of_untrimmed(&mut self, tokens: Vec<Tok>) -> R<Vec<Inline>> {
        self.scope(|parser| {
            parser.with_tokens(tokens, |parser| {
                let inlines = parser.inlines(Until::Close)?;
                Ok(parser.finish_inlines(inlines))
            })
        })
    }

    /// The inlines of a required argument, without the spaces at the ends.
    pub fn argument_inlines(&mut self) -> R<Vec<Inline>> {
        let buf = self.argument_inlines_buf()?;
        Ok(self.finish_inlines_trimmed(buf))
    }

    /// The inlines of a required argument, returned in a pooled scratch buffer.
    pub fn argument_inlines_buf(&mut self) -> R<Inlines> {
        self.skip_spaces();
        self.expand()?;
        if self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Open)
        {
            self.bump();
            self.skip_stream_noops();
            let inlines = if self.whole_group_after(0) {
                self.group(Self::argument_inlines_buf)?
            } else {
                self.group(|parser| parser.inlines(Until::Argument))?
            };
            if let Err(err) = self.close_group() {
                self.recycle_inlines(inlines);
                return Err(err);
            }
            return Ok(inlines);
        }
        if self
            .peek_raw()
            .is_some_and(|tok| matches!(tok.kind(), Kind::Word | Kind::Symbol(_)))
        {
            let mut out = self.take_inlines();
            if let Err(err) = self.nested(|parser| parser.inline(&mut out, Until::Argument)) {
                self.recycle_inlines(out);
                return Err(err);
            }
            return Ok(out);
        }
        let tokens = self.argument_tokens().unwrap_or_default();
        if tokens.first().is_some_and(|tok| tok.tag() == KindTag::Word) {
            self.skip_word_spaces();
        }
        Ok(Inlines(self.inlines_of(tokens)?))
    }

    /// The inlines of a required argument. A group is read in place, so
    /// that nested arguments are not copied.
    pub fn argument_inlines_untrimmed(&mut self) -> R<Vec<Inline>> {
        let buf = self.argument_inlines_buf()?;
        Ok(self.finish_inlines(buf))
    }

    /// Skips `\expandafter`, `\xspace`, and other stream no-op commands.
    pub fn skip_stream_noops(&mut self) {
        while self
            .peek_raw()
            .and_then(|tok| self.tok_word(tok))
            .is_some_and(is_stream_noop)
        {
            self.bump();
            self.skip_word_spaces();
        }
    }

    /// Skips spaces and one `{...}` group after them, as Pandoc does after
    /// `\noindent` and `\maketitle`.
    pub fn skip_group(&mut self) {
        self.skip_spaces();
        if self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Open)
        {
            self.bump();
            self.skip_until_close_or_end();
        }
    }

    /// Consumes the `}` of a group. Pandoc stops when the input ends inside
    /// the group.
    pub fn close_group(&mut self) -> R<()> {
        match self.peek_raw() {
            Some(tok) if tok.tag() == KindTag::Close => {
                self.bump();
                Ok(())
            }
            None if self.finished => self.ends_inside("unexpected end of input"),
            None => self.ends_inside("unexpected ()"),
            Some(_) => Ok(()),
        }
    }

    /// The error of Pandoc for a construct that the input ends inside. In a
    /// package file, the error names the end of that file. Native mode
    /// closes the construct there, as LaTeX does.
    pub fn ends_inside(&self, message: &str) -> R<()> {
        if self.native_features {
            return Ok(());
        }
        if let Some(end) = &self.package_end {
            if self.copies > self.cell_copies {
                return Ok(());
            }
            return Err(Stop::Unexpected(
                format!(
                    "Error at \"{}\" (line {}, column {}):\n{message}",
                    end.source, end.line, end.column
                )
                .into(),
            ));
        }
        let lines = self.line_offsets().len() - usize::from(self.input.ends_with('\n'));
        let line = u32::try_from(lines + 1).unwrap_or(u32::MAX);
        self.stop_at(line, 2, message)
    }

    /// The parse error at a position of the input. A rule that reads a copy
    /// of tokens has no such error, as in [`Parser::ends_inside`].
    pub fn stop_at(&self, line: u32, column: u32, message: &str) -> R<()> {
        if self.copies > self.cell_copies {
            return Ok(());
        }
        Err(self.error_at_position(line, column, message))
    }

    /// Pandoc stops when the argument of a text style command is not
    /// there. Oracle matrices `errors/eofarg-*` and `errors/argap-*`: the
    /// command reads its argument after spaces, line ends and blank lines,
    /// and stops only at the end of the input.
    pub fn require_text_argument(&mut self) -> R<()> {
        self.skip_blank();
        if self.peek_raw().is_none() {
            self.ends_inside("unexpected end of input")?;
        }
        Ok(())
    }

    pub fn require_link_text(&mut self) -> R<()> {
        self.skip_spaces();
        let paragraph_gap = self.peek_raw().is_some_and(|tok| {
            tok.tag() == KindTag::Par
                && self.tok_text(tok).bytes().filter(|&b| b == b'\n').count() > 1
        });
        self.skip_blank();
        if self.peek_raw().is_none() {
            self.ends_inside(if paragraph_gap {
                "unexpected end of input"
            } else {
                "unexpected ()"
            })?;
        }
        Ok(())
    }

    pub fn end_environment(&mut self) {
        if self.peek_raw().is_some_and(|tok| self.is_word(tok, "end")) {
            self.bump();
            self.skip_argument_tokens();
        }
    }

    /// The parse error of Pandoc for the next token.
    pub fn unexpected(&self) -> Stop {
        if let Some((call, origin, with_note)) = self.expansion_call {
            return self.macro_not_found(&call, origin, false, with_note);
        }
        let Some(tok) = self.peek_raw() else {
            return Stop::Unexpected(Text::default());
        };
        let shown = if let Some(name) = self.tok_word(tok) {
            let spelling = self.diagnostic_spelling(tok, self.scan().nth(1));
            format!(
                "(CtrlSeq \"{name}\") {}",
                weavon_ast::json::show_string(&spelling)
            )
        } else if let Kind::Param(n @ 1..) = tok.kind() {
            weavon_ast::join_text!("(Arg ", n, ") \"#", n, "\"")
        } else {
            weavon_ast::join_text!("Symbol \"", self.tok_first_text(tok), "\"")
        };
        let SourcePos {
            source,
            line,
            column,
        } = self.tok_source_pos(tok);
        let source = if source.is_empty() {
            String::new()
        } else {
            weavon_ast::join_text!("\"", source, "\" ")
        };
        let message = format!(
            "unexpected Tok {source}(line {line}, column {column}) {shown}\nexpecting end of input"
        );
        // Pandoc names no file and shows no source line for an error at the
        // first token of the input.
        if (line, column) == (1, 1) && self.pending.is_empty() {
            return Stop::Unexpected(
                weavon_ast::join_text!("Error at \"source\" (line 1, column 1):\n", message).into(),
            );
        }
        self.error_at(tok, &message)
    }

    /// A parse error at `tok`, with the source line and a caret, as Pandoc
    /// prints it. An error in an included file has no source line.
    pub fn error_at(&self, tok: &Tok, message: &str) -> Stop {
        self.error_at_origin(self.tok_origin(tok), message)
    }

    /// `error_at` for the token of `origin`.
    pub fn error_at_origin(&self, origin: Origin, message: &str) -> Stop {
        let (line, column) = self.resolve_origin(origin);
        if let Origin::Token(included) = origin
            && let Some((name, ..)) = self.pool.included_position(included.span)
        {
            return Stop::Unexpected(
                format!("Error at \"{name}\" (line {line}, column {column}):\n{message}").into(),
            );
        }
        self.error_at_position(line, column, message)
    }

    pub fn error_at_position(&self, line: u32, column: u32, message: &str) -> Stop {
        let offsets = self.line_offsets();
        let index = usize::try_from(line).unwrap_or(1).saturating_sub(1);
        let source_line = offsets.get(index).map_or("", |&start| {
            let end = offsets.get(index + 1).copied().unwrap_or(self.input.len());
            self.input.at(start..end).trim_end_matches(['\r', '\n'])
        });
        let caret = " ".repeat(usize::try_from(column).unwrap_or(1).saturating_sub(1));
        let source = if self.source_name.is_empty() {
            String::new()
        } else {
            weavon_ast::join_text!("\"", self.source_name, "\" ")
        };
        Stop::Unexpected(
            format!(
                "Error at {source}(line {line}, column {column}):\n{message}\n{source_line}\n{caret}^"
            )
            .into(),
        )
    }

    pub fn macro_not_found(
        &self,
        call: &Tok,
        origin: Origin,
        paragraph: bool,
        with_note: bool,
    ) -> Stop {
        let call_text = self.tok_text(call);
        let name = self.tok_word(call).unwrap_or(call_text);
        let prefix = if paragraph { "() or " } else { "" };
        let (line, column) = self.resolve_origin(origin);
        let spelling = weavon_ast::json::show_string(call_text);
        let note = if with_note { "\nMacro not found" } else { "" };
        self.error_at_position(line, column, &format!(
            "unexpected {prefix}Tok (line {line}, column {column}) (CtrlSeq \"{name}\") {spelling}\nexpecting end of input{note}"
        ))
    }

    /// Pandoc stops with a parse error when a command that needs an
    /// argument group, or a definition that needs a name, has another
    /// token there. `skip` is 1 when the next token is the command itself.
    /// An argument that a macro or a conditional can give is not checked.
    /// The end of the input, or a paragraph break, is `unexpected ()`.
    pub fn check_argument(&self, name: &str, skip: usize) -> R<()> {
        let skip = skip + self.overlay_len(skip, true).unwrap_or(0);
        if weavon_ast::is_name!(
            name,
            "item"
                | "end"
                | "textbar"
                | "textless"
                | "textgreater"
                | "textbackslash"
                | "textasciitilde"
                | "textquotesingle"
                | "textasciigrave"
                | "tightlist"
                | "protect"
                | "phantomsection"
        ) || !known_words::is_maybe_known_word_for(name.as_bytes(), self.native_features)
        {
            return Ok(());
        }
        if !self.finished
            && self.pending.is_empty()
            && self.skips.is_empty()
            && !plain_scans()
            && let Some(&next) = self.tokens.get(self.position + skip)
        {
            match next.literal_tag() {
                KindTag::Open => {
                    let b0 = name.as_bytes().first().copied().unwrap_or(0);
                    if !matches!(
                        b0,
                        b'd' | b'g' | b'e' | b'x' | b'l' | b'n' | b'r' | b'p' | b'D' | b'i'
                    ) || !weavon_ast::is_name!(
                        name,
                        "includegraphics"
                            | "def"
                            | "gdef"
                            | "edef"
                            | "xdef"
                            | "let"
                            | "newcommand"
                            | "renewcommand"
                            | "providecommand"
                            | "DeclareMathOperator"
                    ) {
                        return Ok(());
                    }
                }
                KindTag::Word | KindTag::Symbol
                    if weavon_ast::is_name!(name, "def" | "gdef" | "edef" | "xdef" | "let") =>
                {
                    return Ok(());
                }
                _ => {}
            }
        }
        (self.cold.check_argument_slow)(self, name, skip)
    }
}

pub fn name_in_cow<'a, 't>(
    mut tokens: impl Iterator<Item = &'t Tok>,
    input: &'a str,
    pool: &TextPool,
) -> Option<std::borrow::Cow<'a, str>> {
    let mut first = tokens.next()?;
    while first.tag() == KindTag::Space {
        first = tokens.next()?;
    }
    if first.tag() != KindTag::Open {
        return None;
    }
    let second = tokens.next()?;
    if second.tag() == KindTag::Close {
        return Some(std::borrow::Cow::Borrowed(""));
    }
    let third = tokens.next()?;
    if third.tag() == KindTag::Close {
        if second.span.is_source() {
            let start = second.span.byte_start();
            return Some(std::borrow::Cow::Borrowed(
                input.at(start..start + second.span.len()),
            ));
        }
        return Some(std::borrow::Cow::Owned(second.text(input, pool).to_owned()));
    }
    let mut name = String::new();
    name.push_str(second.text(input, pool));
    name.push_str(third.text(input, pool));
    for tok in tokens {
        if tok.tag() == KindTag::Close {
            return Some(std::borrow::Cow::Owned(name));
        }
        name.push_str(tok.text(input, pool));
    }
    None
}

pub fn name_in<'a>(
    tokens: impl Iterator<Item = &'a Tok>,
    input: &str,
    pool: &TextPool,
) -> Option<Text> {
    name_in_cow(tokens, input, pool).map(|name| text_from(&name))
}

pub fn without_comments() -> impl FnMut(&Tok) -> bool {
    let mut comment = false;
    move |tok| {
        let keep = tok.tag() != KindTag::Comment && !(comment && tok.tag() == KindTag::Newline);
        comment = tok.tag() == KindTag::Comment;
        keep
    }
}

pub fn tokens_text_in(tokens: &[Tok], input: &str, pool: &TextPool) -> Text {
    let cap: usize = tokens.iter().map(|tok| tok.span.len()).sum();
    let mut out = Text::with_capacity(cap);
    for tok in tokens {
        out.push_str(tok.text(input, pool));
    }
    out
}

pub fn skip_option_gap<'t>(
    tokens: &mut std::iter::Peekable<impl Iterator<Item = &'t Tok>>,
    line_ends: usize,
) -> (usize, bool) {
    let mut seen = 0;
    let mut skip = 0;
    while let Some(tok) = tokens.next_if(|tok| match tok.kind() {
        Kind::Space | Kind::Comment => true,
        Kind::Newline => seen < line_ends,
        _ => false,
    }) {
        seen += usize::from(tok.tag() == KindTag::Newline);
        skip += 1;
    }
    (skip, seen > 0)
}

/// The number of `[n]`. A number too large for `usize` is `usize::MAX`:
/// no input has so many arguments.
pub fn parameter_count(text: &str) -> Option<usize> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(text.parse().unwrap_or(usize::MAX))
}
