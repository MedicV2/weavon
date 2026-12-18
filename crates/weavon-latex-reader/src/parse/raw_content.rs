use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'c> Cold<'_, 'a, 'c> {
    pub(super) fn verbatim(&mut self, name: &str) -> Option<Block> {
        let body = match self.peek_raw().copied() {
            Some(tok) if tok.tag() == KindTag::Verbatim => {
                self.bump();
                self.tok_text_cow(&tok)
            }
            _ => std::borrow::Cow::Borrowed(""),
        };
        if name == "comment" {
            return None;
        }
        let (attr, body) = code_attributes(name, &body);
        let trimmed = body.trim_start_matches([' ', '\t']);
        let body = trimmed.strip_prefix('\n').unwrap_or(body);
        let end = body.trim_end_matches([' ', '\t']);
        let body = end.strip_suffix('\n').unwrap_or(body);
        Some(Block::code_block(attr, text_from(body)))
    }

    /// Consumes an unknown command after its name was peeked: the name, a
    /// star, and each option and argument group. Returns the source text.
    pub(super) fn unknown_command_raw(&mut self) -> R<Text> {
        self.start_record();
        self.unknown_command_tokens(&mut Vec::new());
        Ok(self.stop_record())
    }

    /// Consumes an unknown command and keeps its tokens in `consumed`. As in
    /// Pandoc, a star comes first. Then overlays such as `<2>` and options
    /// in brackets come in any order, then a dimension, then groups.
    pub(super) fn unknown_command_tokens(&mut self, consumed: &mut Vec<Tok>) {
        self.take_raw(consumed);
        let (space, holds_spaces) = consumed.last().map_or((false, false), |tok| {
            let text = self.tok_text_cow(tok);
            (
                self.space_after_expanded(&text),
                text.ends_with([' ', '\t']),
            )
        });
        if space {
            self.recorders.push_str(" ");
        }
        // A word such as `\bgroup ` that holds its spaces takes no more.
        if !holds_spaces {
            self.take_raw_while(consumed, |tok| tok.tag() == KindTag::Space);
        }
        if self
            .peek_raw()
            .is_some_and(|tok| tok.kind() == Kind::Other('*'))
        {
            self.take_raw_star(consumed);
        }
        loop {
            if let Some(len) = self.overlay_len(0, false) {
                for _ in 0..len {
                    self.take_raw(consumed);
                }
                continue;
            }
            let Some((gap, _)) = self.bracket_gap() else {
                break;
            };
            if self.option_end_ahead(gap).is_none() {
                break;
            }
            for _ in 0..gap {
                self.take_raw(consumed);
            }
            self.take_option(|tok| consumed.push(tok));
            self.take_raw_while(consumed, |tok| is_option_space(tok.tag()));
        }
        self.consume_raw_dimension(Some(consumed));
        while matches!(
            self.peek_raw().map(|tok| tok.literal_kind()),
            Some(Kind::Open)
        ) {
            let mut nesting = 0usize;
            while let Some(tok) = self.peek_raw() {
                let kind = tok.literal_kind();
                if let Some(tok) = self.bump() {
                    consumed.push(tok);
                }
                match kind {
                    Kind::Open => nesting += 1,
                    Kind::Close => nesting = nesting.saturating_sub(1),
                    _ => {}
                }
                if kind == Kind::Close && nesting == 0 {
                    break;
                }
            }
        }
    }

    pub(super) fn take_raw_flag(&mut self, consumed: &mut Vec<Tok>) -> Option<Text> {
        let (current, value) = self.flag_assignment(self.tok_word(self.peek_raw()?)?)?;
        self.take_raw(consumed);
        self.take_raw_while(consumed, |tok| tok.tag() == KindTag::Space);
        Some(weavon_core::shared::text_owned(format!(
            r"\def\if{current}{{\if{value}}}"
        )))
    }

    /// A macro definition as raw TeX, when `latex_macros` is off.
    pub(super) fn definition_raw(&mut self) -> Text {
        self.start_record();
        let is_def = self
            .peek_raw()
            .and_then(|tok| self.tok_word(tok))
            .is_some_and(is_def_word);
        if is_def {
            self.bump();
            while let Some(tok) = self.peek_raw() {
                if tok.literal_tag() == KindTag::Open {
                    break;
                }
                self.bump();
            }
            self.bump();
            self.tokens_until_close();
        } else {
            self.unknown_command_tokens(&mut Vec::new());
        }
        self.stop_record()
    }

    pub(super) fn expanded_verb(&mut self, out: &mut Inlines) -> R<bool> {
        if self.has_text_runs {
            self.materialize_all_text_runs();
        }
        let mut tokens = self.scan();
        let Some(Kind::Other(delimiter)) = tokens.next().map(|tok| tok.kind()) else {
            return Ok(false);
        };
        let mut body = Text::default();
        let mut closing = None;
        for (index, token) in tokens.enumerate() {
            let token_text = self.tok_text(token);
            if let Some((before, after)) = token_text.split_once(delimiter)
                && !before.contains('\n')
            {
                body.push_str(before);
                let (tok_line, tok_col) = self.tok_position(token);
                let column = tok_col
                    .saturating_add(u32::try_from(before.chars().count() + 1).unwrap_or(u32::MAX));
                closing = Some((index + 2, tok_line, column, after.to_owned()));
                break;
            }
            if token_text.contains('\n') {
                break;
            }
            body.push_str(token_text);
        }
        let Some((count, line, column, after)) = closing else {
            return Ok(false);
        };
        for _ in 0..count {
            self.bump();
        }
        let lhs = self.extensions.contains(Extension::LiterateHaskell);
        let rest = tokenize_into_arena(&after, &mut self.pool, lhs)?;
        if !rest.is_empty() {
            let pending_len = self.pending.len();
            self.pending_origins
                .push((pending_len, Origin::Pos(line, column)));
            self.unread(rest);
        }
        out.push(Inline::code(Attr::default(), body));
        Ok(true)
    }

    /// The arguments of an unknown command, as Pandoc reads them. Overlays
    /// such as `<2>` and options in brackets come in any order. Spaces, one
    /// line end and comments before and after an option belong to it.
    pub(super) fn raw_inline_suffix(&mut self) -> R<()> {
        let mut rounds = Rounds::default();
        let raw_tex = self.raw_tex();
        loop {
            self.round(&mut rounds)?;
            if self.skip_overlay(false) {
                continue;
            }
            let Some((gap, _)) = self.bracket_gap() else {
                break;
            };
            let closed = if raw_tex || gap > 0 {
                self.closed_raw_option(gap)
            } else {
                self.option_end_ahead(gap).is_some()
            };
            if !closed {
                break;
            }
            self.skip_bracket_tokens();
            self.skip_spaces();
        }
        self.consume_raw_dimension(None);
        let mut group_rounds = Rounds::default();
        loop {
            self.round(&mut group_rounds)?;
            if self
                .peek_raw()
                .is_some_and(|tok| tok.literal_tag() == KindTag::Open)
            {
                self.bump();
                if raw_tex {
                    let recorded = self.recorders.mark();
                    let (body, closed) = self.tokens_until_close_or_end();
                    if !closed {
                        self.ends_inside("unexpected end of input")?;
                    }
                    if body.iter().any(|tok| self.expands_raw_token(tok)) {
                        let body = self.expand_tokens(body)?;
                        let body = self.tokens_text(&body);
                        self.recorders.truncate(recorded);
                        self.recorders.push_str(&body);
                        if closed {
                            self.recorders.push_str("}");
                        }
                    }
                } else if !self.skip_until_close_or_end() {
                    self.ends_inside("unexpected end of input")?;
                }
            } else {
                break;
            }
        }
        Ok(())
    }

    /// Pandoc's attempt to read a command that it does not know as a raw
    /// block. The unknown commands and group words after it join the
    /// attempt. The attempt makes raw blocks when a line end or a block
    /// command follows, and else the commands go to a paragraph. Pandoc
    /// reports each skipped command, also in an attempt that fails.
    pub(super) fn unknown_block_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        let raw_tex = self.raw_tex();
        let report = !raw_tex && self.field.is_none() && self.context.records_info();
        let mut consumed = Vec::new();
        let mut raw_blocks = Vec::new();
        // A rewind keeps the tokens in the input, where the caches of the
        // scans ahead stay valid.
        let snapshot = self.snapshot();
        let origins = self.pending_origins.clone();
        let flags = self.flags.clone();
        let toggles = self.toggles.clone();
        loop {
            let first = consumed.len();
            if raw_tex || report {
                self.start_record();
            }
            self.unknown_command_tokens(&mut consumed);
            if raw_tex {
                let raw = self.stop_record();
                let command = consumed.at(first..);
                let raw = if command
                    .iter()
                    .skip(1)
                    .any(|tok| self.expands_raw_token(tok))
                {
                    let expanded = self.expand_tokens(command.to_vec())?;
                    self.tokens_text(&expanded)
                } else {
                    raw
                };
                raw_blocks.push(Block::raw_block(Format::new("latex"), raw));
            } else if report {
                let raw = self.stop_record();
                let pos = self.position_of_next();
                self.context.report(LogMessage::SkippedContent(raw, pos));
            }
            if !self.native_features && !self.flags.is_empty() {
                while let Some(raw) = self.take_raw_flag(&mut consumed) {
                    if raw_tex {
                        raw_blocks.push(Block::raw_block(Format::new("latex"), raw));
                    } else if report {
                        let pos = self.position_of_next();
                        self.context.report(LogMessage::SkippedContent(raw, pos));
                    }
                }
            }
            if !self.raw_block_command_ahead()? {
                break;
            }
        }
        // Pandoc reads a flag command here as raw text, and a rewind drops toggles.
        self.flags = flags;
        if self.raw_blocks_end_ahead() {
            blocks.append(&mut raw_blocks);
            return Ok(true);
        }
        self.toggles = toggles;
        if let Some(snapshot) = snapshot {
            self.restore(snapshot);
            return Ok(false);
        }
        self.unread(consumed);
        // The tokens that come back keep the position of their macro call,
        // when the attempt expanded no macro.
        if self.pending_origins.len() <= origins.len()
            && (self.pending_origins.iter().zip(&origins)).all(|(now, then)| now.0 == then.0)
        {
            self.pending_origins = origins;
        }
        Ok(false)
    }

    /// True when the next command joins Pandoc's attempt to read raw blocks.
    fn raw_block_command_ahead(&mut self) -> R<bool> {
        Ok(match self.peek_kind()? {
            Some(Kind::Word) => self
                .peek_raw()
                .and_then(|tok| self.tok_word(tok))
                .is_some_and(|name| {
                    (!self.native_features && name == "global")
                        || (is_latex_unknown_command(name, self.native_features)
                            && !self.is_active_definition(name)
                            && !name.starts_with("start"))
                }),
            Some(Kind::Open | Kind::Close) => {
                !self.native_features && self.peek_raw().is_some_and(Tok::is_group_word)
            }
            _ => false,
        })
    }

    /// True when Pandoc's attempt to read raw blocks succeeds: a line end
    /// follows after spaces, or a command such as `\startdata`, or a block
    /// command.
    fn raw_blocks_end_ahead(&self) -> bool {
        let mut ahead = self.scan().skip_while(|tok| tok.tag() == KindTag::Space);
        ahead.next().is_some_and(|tok| match tok.kind() {
            Kind::Par | Kind::Newline => true,
            Kind::Word => self.tok_word(tok).is_some_and(|name| {
                name.starts_with("start")
                    || (is_latex_block_only(name) && !matches!(name, "begin" | "end"))
            }),
            _ => false,
        })
    }
}

/// The options of `lstlisting` (`[language=X]`) and of `minted` (`{X}`) at
pub(super) fn listing_extension(path: &str) -> Option<&'static str> {
    weavon_ast::match_name! { std::path::Path::new(path).extension()?.to_str()?,
        "tex" | "ltx" => Some("latex"),
        "py" => Some("python"),
        "rs" => Some("rust"),
        "c" | "h" => Some("c"),
        "cpp" | "cc" | "hpp" => Some("cpp"),
        _ => None,
    }
}

/// the start of the verbatim body.
pub(super) fn code_attributes<'a>(name: &str, body: &'a str) -> (Attr, &'a str) {
    if name == "code" {
        return (
            Attr::new(
                "",
                vec!["haskell".into_text(), "literate".into_text()],
                vec![],
            ),
            body,
        );
    }
    let mut attr = Attr::default();
    if !weavon_ast::is_name!(name, "Verbatim" | "lstlisting" | "minted") {
        return (attr, body);
    }
    let mut body = body;
    let mut minted_number_lines = false;
    if let Some((options, rest)) = split_balanced_bracket(body) {
        body = rest;
        for (key, value) in key_value_options(options) {
            match (name, key, value) {
                ("lstlisting", "language", _) => attr.classes.push(listings_language(value)),
                ("Verbatim" | "lstlisting", "numbers", "left") => {
                    attr.classes.insert(0, "numberLines".into_text());
                }
                ("minted", "linenos", "true") => minted_number_lines = true,
                ("lstlisting", "label", _) => attr.id = text_from(value),
                _ => {}
            }
            let attr_key = if key == "firstnumber" {
                "startFrom"
            } else {
                key
            };
            attr.attributes
                .push((text_from(attr_key), text_from(value)));
        }
    }
    if name == "minted"
        && let Some((language, rest)) = body
            .trim_start_matches([' ', '\t'])
            .strip_prefix('{')
            .and_then(|rest| rest.split_once('}'))
    {
        body = rest;
        attr.classes.push(text_from(language.trim()));
    }
    if minted_number_lines {
        attr.classes.push("numberLines".into_text());
    }
    (attr, body)
}

fn split_balanced_bracket(text: &str) -> Option<(&str, &str)> {
    let inner = text.strip_prefix('[')?;
    let mut brace_depth = 0usize;
    let mut escaped = false;
    for (offset, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            ']' if brace_depth == 0 => return Some((inner.at(..offset), inner.at(offset + 1..))),
            _ => {}
        }
    }
    None
}
