use super::*;
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::{IntoText, text_from};

fn intern_slice(tokens: &mut [Tok], input: &str, pool: &mut TextPool) -> Result<(), SpanLimit> {
    for tok in tokens {
        pool.intern_tok(input, tok)?;
    }
    Ok(())
}

fn intern_arc_slice(
    tokens: &mut Arc<[Tok]>,
    input: &str,
    pool: &mut TextPool,
) -> Result<(), SpanLimit> {
    if tokens
        .iter()
        .any(|tok| tok.span.is_source() || matches!(tok.kind(), Kind::InlineCode(_)))
    {
        let mut owned = tokens.to_vec();
        intern_slice(&mut owned, input, pool)?;
        *tokens = owned.into();
    }
    Ok(())
}

fn remap_slice(tokens: &mut [Tok], arena_delta: u32, code_delta: u32) -> Result<(), SpanLimit> {
    for tok in tokens {
        TextPool::remap_tok(tok, arena_delta, code_delta)?;
    }
    Ok(())
}

fn remap_arc_slice(
    tokens: &mut Arc<[Tok]>,
    arena_delta: u32,
    code_delta: u32,
) -> Result<(), SpanLimit> {
    let mut owned = tokens.to_vec();
    remap_slice(&mut owned, arena_delta, code_delta)?;
    *tokens = owned.into();
    Ok(())
}

use super::xparse::SignatureExt;

mod delimited;

use delimited::DelimitedMatch;

trait MacroExt {
    fn intern(&mut self, input: &str, pool: &mut TextPool) -> Result<(), SpanLimit>;
    fn remap(&mut self, arena_delta: u32, code_delta: u32) -> Result<(), SpanLimit>;
}

impl MacroExt for Macro {
    fn intern(&mut self, input: &str, pool: &mut TextPool) -> Result<(), SpanLimit> {
        if let Some(default) = &mut self.default {
            intern_slice(default, input, pool)?;
        }
        if let Some(signature) = &mut self.signature {
            Arc::make_mut(signature).intern_tokens(input, pool)?;
        }
        intern_arc_slice(&mut self.body, input, pool)?;
        if let Some(delimiters) = &mut self.delimiters {
            let delimiters = Arc::make_mut(delimiters);
            for chunk in &mut delimiters.chunks {
                intern_slice(&mut chunk.tokens, input, pool)?;
            }
        }
        Ok(())
    }

    fn remap(&mut self, arena_delta: u32, code_delta: u32) -> Result<(), SpanLimit> {
        if let Some(default) = &mut self.default {
            remap_slice(default, arena_delta, code_delta)?;
        }
        if let Some(signature) = &mut self.signature {
            Arc::make_mut(signature).remap_tokens(arena_delta, code_delta)?;
        }
        remap_arc_slice(&mut self.body, arena_delta, code_delta)?;
        if let Some(delimiters) = &mut self.delimiters {
            let delimiters = Arc::make_mut(delimiters);
            for chunk in &mut delimiters.chunks {
                remap_slice(&mut chunk.tokens, arena_delta, code_delta)?;
            }
        }
        Ok(())
    }
}

trait EnvironmentMacroExt {
    fn intern(&mut self, input: &str, pool: &mut TextPool) -> Result<(), SpanLimit>;
    fn remap(&mut self, arena_delta: u32, code_delta: u32) -> Result<(), SpanLimit>;
}

impl EnvironmentMacroExt for EnvironmentMacro {
    fn intern(&mut self, input: &str, pool: &mut TextPool) -> Result<(), SpanLimit> {
        if let Some(default) = &mut self.default {
            intern_slice(default, input, pool)?;
        }
        if let Some(signature) = &mut self.signature {
            Arc::make_mut(signature).intern_tokens(input, pool)?;
        }
        intern_slice(&mut self.begin, input, pool)?;
        intern_slice(&mut self.end, input, pool)?;
        Ok(())
    }

    fn remap(&mut self, arena_delta: u32, code_delta: u32) -> Result<(), SpanLimit> {
        if let Some(default) = &mut self.default {
            remap_slice(default, arena_delta, code_delta)?;
        }
        if let Some(signature) = &mut self.signature {
            Arc::make_mut(signature).remap_tokens(arena_delta, code_delta)?;
        }
        remap_slice(&mut self.begin, arena_delta, code_delta)?;
        remap_slice(&mut self.end, arena_delta, code_delta)?;
        Ok(())
    }
}

impl<'a, 'c> Cold<'_, 'a, 'c> {
    /// Gives the parser the macros of `state`.
    pub(crate) fn set_macro_state(&mut self, mut state: MacroState) -> R<()> {
        if state.is_empty() {
            return Ok(());
        }
        let (arena_delta, code_delta) = self.pool.merge_from(state.pool)?;
        if arena_delta != 0 || code_delta != 0 {
            let mut err = None;
            state.macros.for_each_mut(|m| {
                if err.is_none()
                    && let Err(e) = m.remap(arena_delta, code_delta)
                {
                    err = Some(e);
                }
            });
            state.environments.for_each_mut(|e| {
                if err.is_none()
                    && let Err(e) = e.remap(arena_delta, code_delta)
                {
                    err = Some(e);
                }
            });
            if let Some(e) = err {
                return Err(e.into());
            }
        }
        self.macros = state.macros;
        self.environments = state.environments;
        Ok(())
    }

    /// Takes the macros of the parser, with the definitions that it read.
    pub(crate) fn take_macro_state(&mut self) -> R<MacroState> {
        if self.macros.is_empty() && self.environments.is_empty() {
            return Ok(MacroState::default());
        }
        let p = &mut *self.0;
        let input = p.input;
        let pool = &mut p.pool;
        let mut err = None;
        p.macros.for_each_mut(|m| {
            if err.is_none()
                && let Err(e) = m.intern(input, pool)
            {
                err = Some(e);
            }
        });
        p.environments.for_each_mut(|e| {
            if err.is_none()
                && let Err(e) = e.intern(input, pool)
            {
                err = Some(e);
            }
        });
        if let Some(e) = err {
            return Err(e.into());
        }
        Ok(MacroState {
            macros: std::mem::take(&mut p.macros),
            environments: std::mem::take(&mut p.environments),
            pool: std::mem::take(&mut p.pool),
        })
    }

    /// The text of the whole input after macro expansion, as Pandoc expands
    /// the macros of TeX math in Markdown. The text keeps its spaces.
    pub(crate) fn expanded_input(&mut self) -> R<Text> {
        let mut text = Text::default();
        let mut word = false;
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            self.expand()?;
            let Some(tok) = self.bump() else {
                break;
            };
            let tok_text = self.tok_text(&tok);
            if word && tok_text.starts_with(char::is_alphabetic) {
                text.push(' ');
            }
            word = tok.tag() == KindTag::Word && tok_text.ends_with(char::is_alphabetic);
            text.push_str(tok_text);
        }
        Ok(text)
    }

    /// Expands a Markdown raw block and keeps its definitions in the output.
    pub(crate) fn expanded_raw_block(&mut self) -> R<Text> {
        let mut text = Text::default();
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            self.expand()?;
            if let Some(name) = self
                .peek_raw()
                .and_then(|tok| self.tok_word(tok))
                .filter(|word| is_definition(word))
                .map(str::to_owned)
            {
                let origin = self
                    .peek_raw()
                    .map_or(Origin::Pos(1, 1), |tok| self.tok_origin(tok));
                self.start_record();
                self.bump();
                let result = self.definition(&name, origin);
                text.push_str(&self.stop_record());
                result?;
            } else if let Some(tok) = self.bump() {
                text.push_str(self.tok_text(&tok));
            } else {
                return Ok(text);
            }
        }
    }

    /// The number of tokens that the parser consumed, a measure of its work.
    #[cfg(test)]
    pub(crate) fn steps(&self) -> usize {
        self.bumps + self.scanned.get()
    }

    pub(crate) fn field_inlines(&mut self, options: FieldOptions) -> R<Vec<Inline>> {
        self.field = Some(options);
        self.skip_spaces();
        while let Some(name) = self.as_ref().field_definition_name() {
            self.consume_field_definition(&name)?;
            self.skip_spaces();
        }
        let inlines = self.inlines(Until::Close)?;
        let result = self.finish_inlines_trimmed(inlines);
        if self.peek_raw().is_some() {
            return Err(self.unexpected());
        }
        Ok(result)
    }

    pub(super) fn expand_slow(&mut self) -> R<()> {
        let macros = self.extensions.contains(Extension::LatexMacros);
        let mut rounds = Rounds::default();
        let mut expanded_any = false;
        loop {
            if expanded_any {
                self.round(&mut rounds)?;
            }
            let Some(&tok) = self.peek_raw() else {
                return Ok(());
            };
            if tok.frozen {
                return Ok(());
            }
            let depth = self.next_depth();
            let mut symbol_buf = [0u8; 4];
            let name_cow: std::borrow::Cow<'a, str>;
            let name_str: &str = match tok.kind() {
                Kind::Word => {
                    name_cow = self.tok_word_cow(&tok).unwrap_or_default();
                    &name_cow
                }
                Kind::Symbol(c) if macros && !self.macros.is_empty() => {
                    let s = c.encode_utf8(&mut symbol_buf);
                    if self.macros.contains_key(s) {
                        s
                    } else {
                        return Ok(());
                    }
                }
                _ => return Ok(()),
            };
            match name_str {
                "bgroup" | "egroup" => {
                    let is_bgroup = name_str == "bgroup";
                    let before = self.bumps;
                    // The word is read again after `unread`, and recorded then.
                    let Some(mut token) = self.unrecorded(|parser| {
                        let token = parser.bump();
                        parser.skip_word_spaces();
                        token
                    }) else {
                        return Ok(());
                    };
                    // As in Pandoc, the text of the word holds the spaces after it.
                    if self.bumps > before + 1 && token.span.is_source() {
                        let start = token.span.byte_start();
                        let end = start + token.span.len();
                        let spaces = self.input[end..]
                            .bytes()
                            .take_while(|byte| matches!(byte, b' ' | b'\t'))
                            .count();
                        if let Ok(span) = TextSpan::try_source(start, token.span.len() + spaces) {
                            token.span = span;
                        }
                    }
                    token.set_group_word(is_bgroup);
                    self.unread(vec![token]);
                    return Ok(());
                }
                "expandafter" => {
                    expanded_any = true;
                    self.bump();
                    self.skip_word_spaces();
                    if macros {
                        self.expand_after(depth)?;
                    }
                    continue;
                }
                _ if is_stream_noop(name_str) => {
                    expanded_any = true;
                    let is_xspace = name_str == "xspace";
                    self.bump();
                    self.skip_word_spaces();
                    if is_xspace
                        && self
                            .peek_raw()
                            .is_some_and(|tok| tok.kind() == Kind::Letters || self.expands(tok))
                    {
                        let space = self.synthetic(Kind::Space, " ")?;
                        self.push_tokens("xspace", depth, vec![space])?;
                    }
                    continue;
                }
                _ => {}
            }
            if let Some(value) = self.condition_value(name_str, macros) {
                if !self.conditional(name_str, value, depth)? {
                    return Ok(());
                }
                expanded_any = true;
                continue;
            }
            if self.math_mode.is_some()
                && weavon_ast::is_name!(
                    name_str,
                    "newtoggle" | "toggletrue" | "togglefalse" | "iftoggle"
                )
            {
                let owned = name_str.to_owned();
                if self.toggle_command(&owned, depth)? {
                    expanded_any = true;
                    continue;
                }
            }
            if !macros {
                return Ok(());
            }
            if self.math_mode != Some(true) && (name_str == "newif" || !self.flags.is_empty()) {
                let owned = name_str.to_owned();
                if self.flag_command(&owned) {
                    expanded_any = true;
                    continue;
                }
            }
            if matches!(name_str, "begin" | "end") {
                if self.environments.is_empty() {
                    return Ok(());
                }
                let is_begin = name_str == "begin";
                if !self.expand_environment(is_begin)? {
                    return Ok(());
                }
                expanded_any = true;
                continue;
            }
            let Some(definition) = (!self.macros.is_empty())
                .then(|| self.macros.get(name_str).cloned())
                .flatten()
            else {
                if is_document_helper_candidate(name_str) {
                    let owned = name_str.to_owned();
                    if self.expand_document_helper(&owned, depth)? {
                        expanded_any = true;
                        continue;
                    }
                }
                return Ok(());
            };
            expanded_any = true;
            let name = name_str.to_owned();
            if let Some(signature) = &definition.signature {
                self.expand_document_command(&name, depth, &definition, signature)?;
                continue;
            }
            if let Some(delimiters) = &definition.delimiters {
                let Some(DelimitedMatch {
                    arguments,
                    consumed,
                    carry,
                }) = self.delimited_arguments(delimiters)?
                else {
                    return Ok(());
                };
                let recorded = self.recorders.mark();
                let call = self.take_call_origin();
                let _token = self.bump();
                for _ in 0..consumed {
                    self.bump();
                }
                if let Some(tok) = carry {
                    self.pending.push(tok);
                }
                self.recorders.truncate(recorded);
                self.push_macro(&name, depth, &definition, &arguments, call)?;
                continue;
            }
            let required = definition
                .parameters
                .saturating_sub(usize::from(definition.default.is_some()));
            if !self.arguments_ahead(required) {
                return Ok(());
            }
            let recorded = self.recorders.mark();
            let call = self.take_call_origin();
            let token = self.bump();
            if token.is_some_and(|tok| tok.tag() == KindTag::Word) {
                self.skip_word_spaces();
            }
            let arguments =
                self.macro_arguments(definition.parameters, definition.default.clone(), true)?;
            self.recorders.truncate(recorded);
            self.push_macro(&name, depth, &definition, &arguments, call)?;
        }
    }

    /// Expands the token after the next token, then puts the next token back.
    fn expand_after(&mut self, depth: u32) -> R<()> {
        let Some(mut next) = self.bump() else {
            return Ok(());
        };
        let expands = self.peek_raw().is_some_and(|tok| {
            self.tok_word(tok).is_some_and(|name| {
                self.macros.get(name).is_some_and(|definition| {
                    definition.parameters == 0
                        && definition.signature.is_none()
                        && definition.delimiters.is_none()
                })
            })
        });
        if !expands {
            self.unread(vec![next]);
            return Ok(());
        }
        let Some(second) = self.bump() else {
            return Ok(());
        };
        self.skip_word_spaces();
        let mut expanded = self.expand_tokens(vec![second])?;
        if next.tag() == KindTag::Word
            && let Some(first) = expanded.first().copied()
            && first.kind() == Kind::Letters
            && self.tok_text(&first).chars().all(char::is_alphabetic)
        {
            let combined = weavon_ast::join_text!(self.tok_text(&next), self.tok_text(&first));
            next.span = self.pool.push_str(&combined)?;
            expanded.remove_at(0);
        }
        expanded.insert(0, next);
        self.push_tokens("expandafter", depth, expanded)
    }

    /// Puts the expansion of a call of the macro `name` into the input.
    /// A package holds LaTeX kernel code that the reader does not model.
    /// For example, `\def\tiny{\@setfontsize\tiny...}` gives `\tiny` to
    /// itself as an argument. Native mode gives no text for a call of a
    /// package macro whose body calls it again.
    pub(super) fn push_macro(
        &mut self,
        name: &str,
        depth: u32,
        definition: &Macro,
        arguments: &[Vec<Tok>],
        call: Option<(Tok, Origin, bool)>,
    ) -> R<()> {
        if self.native_features
            && definition.from_package
            && definition
                .body
                .iter()
                .any(|tok| self.tok_word(tok) == Some(name))
        {
            return Ok(());
        }
        let limit = self.expansion_limit();
        let (replacement, missing) = substitute(&definition.body, arguments, limit)
            .ok_or_else(|| self.budget_spent(name))?;
        if let Some((call_tok, call_origin, with_note)) = call.as_ref().filter(|_| missing) {
            if replacement.is_empty() {
                return Err(self.macro_not_found(call_tok, *call_origin, false, *with_note));
            }
            let mut nesting = 0usize;
            for token in &replacement {
                match token.kind() {
                    Kind::Open => nesting += 1,
                    Kind::Close => nesting = nesting.saturating_sub(1),
                    _ => {}
                }
            }
            if nesting != 0 {
                let width = u32::try_from(self.tok_text(call_tok).chars().count()).unwrap_or(1);
                let (line, column) = self.resolve_origin(*call_origin);
                return Err(self.error_at_position(
                    line,
                    column + width.saturating_sub(1),
                    "unexpected end of input",
                ));
            }
        }
        if missing {
            self.pending.clear();
            self.pending_origins.clear();
            self.position = self.tokens.len();
            self.profile_valid = 0;
        }
        let has_tokens = !replacement.is_empty();
        self.push_called(name, depth, replacement, call.map(|(_, origin, _)| origin))?;
        if has_tokens {
            self.expansion_call = call;
        }
        Ok(())
    }

    /// Puts the tokens of an expansion into the input. As in Pandoc, the
    /// tokens have the position of the call at `origin`.
    fn push_called(
        &mut self,
        name: &str,
        depth: u32,
        tokens: Vec<Tok>,
        origin: Option<Origin>,
    ) -> R<()> {
        let has_tokens = !tokens.is_empty();
        let floor = self.pending.len();
        self.push_tokens(name, depth, tokens)?;
        if has_tokens && let Some(origin) = origin {
            self.pending_origins.push((floor, origin));
        }
        Ok(())
    }

    pub(super) fn expansion_limit(&self) -> usize {
        self.max_expanded
            .saturating_add(EXPANDED_PER_INPUT_TOKEN.saturating_mul(self.input_tokens))
            .saturating_sub(self.expanded)
    }

    /// Records that the macro expansions used their token budget, and
    /// returns the error of a macro loop, as Pandoc gives for an endless
    /// macro.
    pub(super) fn budget_spent(&self, name: &str) -> Stop {
        self.budget_spent.set(true);
        Stop::Loop(name.into_text())
    }

    fn push_expansion(
        &mut self,
        name: &str,
        depth: u32,
        body: &[Tok],
        arguments: &[Vec<Tok>],
    ) -> R<()> {
        let (replacement, _) = substitute(body, arguments, self.expansion_limit())
            .ok_or_else(|| self.budget_spent(name))?;
        self.push_tokens(name, depth, replacement)
    }

    /// Puts the tokens of an expansion into the input.
    pub(super) fn push_tokens(&mut self, name: &str, depth: u32, mut out: Vec<Tok>) -> R<()> {
        if depth + 1 > MAX_EXPANSION_DEPTH {
            // This stop is not a budget stop, so the flag follows the last stop.
            self.budget_spent.set(false);
            return Err(Stop::Loop(text_from(name)));
        }
        let cost = token_cost(&out);
        if cost > self.expansion_limit() {
            return Err(self.budget_spent(name));
        }
        self.expanded += cost;
        let next_depth = (depth + 1) as u16;
        let input = self.input;
        let pool = &self.pool;
        for tok in &mut out {
            tok.depth = next_depth;
            if tok.tag() == KindTag::Word {
                if tok.is_word("bgroup", input, pool) {
                    tok.set_group_word(true);
                } else if tok.is_word("egroup", input, pool) {
                    tok.set_group_word(false);
                }
            }
        }
        self.pending.extend(out.into_iter().rev());
        Ok(())
    }

    /// Expands the start or end of an environment that the input defines.
    /// Returns false when NAME is not such an environment.
    fn expand_environment(&mut self, begin: bool) -> R<bool> {
        let Some(name) = self.environment_name_ahead() else {
            return Ok(false);
        };
        let Some(definition) = self.environments.get(&name).cloned() else {
            return Ok(false);
        };
        let depth = self.next_depth();
        let call = self.take_call_origin();
        self.bump();
        self.argument_tokens();
        // Pandoc keeps the end code of an xparse environment in a macro that
        // the begin code defines.
        let end_macro = (definition.signature.is_some() && !self.native_features)
            .then(|| weavon_ast::join_text!("\\pandocxparseenvend", name));
        if !begin {
            if let Some(end_macro) = &end_macro {
                let end = vec![
                    self.synthetic(Kind::Word, end_macro)?,
                    self.group_word(false)?,
                ];
                self.push_called(&name, depth, end, call.map(|(_, origin, _)| origin))?;
            } else {
                self.push_expansion(&name, depth, &definition.end, &[])?;
            }
            return Ok(true);
        }
        let begin_origin = call.map(|(_, origin, _)| origin);
        let (arguments, body, end_origin) = if let Some(signature) = &definition.signature {
            let (arguments, body, closed) =
                self.document_environment_arguments(signature, &name)?;
            (arguments, body, closed.then_some(begin_origin).flatten())
        } else {
            let arguments =
                self.macro_arguments(definition.parameters, definition.default, false)?;
            let (body, end) = self.environment_body_and_end(&name);
            (arguments, body, end)
        };
        let closed = end_origin.is_some();
        let limit = self
            .expansion_limit()
            .saturating_sub(token_cost(&body))
            .saturating_sub(2);
        let (begin, _) = substitute(&definition.begin, &arguments, limit)
            .ok_or_else(|| self.budget_spent(&name))?;
        if !self.native_features {
            // Pandoc puts the environment between a `\bgroup` and an
            // `\egroup`. The parser decides if they make a group. The begin
            // code has the position of the `\begin`, the end code has the
            // position of the `\end`, and the body keeps its own positions.
            let body_origin = self
                .pending_origins
                .last()
                .map_or(Origin::Included, |&(_, origin)| origin);
            let rest = limit.saturating_sub(token_cost(&begin));
            let (mut end, _) = substitute(&definition.end, &arguments, rest)
                .ok_or_else(|| self.budget_spent(&name))?;
            let mut open = vec![self.group_word(true)?];
            if let Some(end_macro) = &end_macro {
                open.push(self.synthetic(Kind::Word, "\\def")?);
                open.push(self.synthetic(Kind::Word, end_macro)?);
                open.push(self.synthetic(Kind::Open, "{")?);
                open.append(&mut end);
                open.push(self.synthetic(Kind::Close, "}")?);
                end.push(self.synthetic(Kind::Word, end_macro)?);
            }
            if closed {
                end.push(self.group_word(false)?);
                self.push_called(&name, depth, end, end_origin)?;
            }
            self.push_called(&name, depth, body, Some(body_origin))?;
            open.extend(begin);
            self.push_called(&name, depth, open, begin_origin)?;
            return Ok(true);
        }
        let mut all = begin;
        all.extend(body);
        if closed {
            let (end, _) = substitute(&definition.end, &arguments, limit - token_cost(&all))
                .ok_or_else(|| self.budget_spent(&name))?;
            all.extend(end);
        }
        let mut groups = 0usize;
        let declaration = all.iter().any(|token| {
            match token.kind() {
                Kind::Open => groups += 1,
                Kind::Close => groups = groups.saturating_sub(1),
                Kind::Word if groups == 0 => {
                    return self.tok_word(token).is_some_and(is_declaration);
                }
                _ => {}
            }
            false
        });
        let opens_with_line_end = self.block_start
            && all
                .iter()
                .find(|token| token.tag() != KindTag::Space)
                .is_some_and(|token| token.tag() == KindTag::Newline);
        if !declaration && !opens_with_line_end {
            let open = self.synthetic(Kind::Open, "{")?;
            let close = self.synthetic(Kind::Close, "}")?;
            all.insert(0, open);
            all.push(close);
        }
        self.push_tokens(&name, depth, all)?;
        Ok(true)
    }

    /// The `\bgroup ` or `\egroup ` that Pandoc puts around an environment.
    fn group_word(&mut self, open: bool) -> R<Tok> {
        let text = if open { "\\bgroup " } else { "\\egroup " };
        let mut token = self.synthetic(Kind::Word, text)?;
        token.set_group_word(open);
        Ok(token)
    }

    /// The tokens after macro expansion, read in a copy. Tokens without a
    /// defined macro stay as they are.
    pub(super) fn expand_tokens(&mut self, tokens: Vec<Tok>) -> R<Vec<Tok>> {
        if self.macros.is_empty() {
            return Ok(tokens);
        }
        let defined = |tok: &Tok| match tok.kind() {
            Kind::Word => self
                .tok_word(tok)
                .is_some_and(|name| self.macros.contains_key(name)),
            Kind::Symbol(c) => {
                let mut buf = [0u8; 4];
                self.macros.contains_key(c.encode_utf8(&mut buf))
            }
            _ => false,
        };
        if !tokens.iter().any(defined) {
            return Ok(tokens);
        }
        self.with_tokens(tokens, |parser| {
            let mut out = Vec::new();
            let mut rounds = Rounds::default();
            while parser.peek_kind()?.is_some() {
                parser.round(&mut rounds)?;
                if let Some(tok) = parser.bump() {
                    out.push(tok);
                }
            }
            Ok(out)
        })
    }

    /// The text of a verbatim argument after macro expansion, as Pandoc
    /// reads a URL.
    pub(super) fn expand_text(&mut self, text: Text) -> R<Text> {
        if !text.contains('\\') || self.macros.is_empty() {
            return Ok(text);
        }
        let lhs = self.extensions.contains(Extension::LiterateHaskell);
        let tokens = tokenize_into_arena(&text, &mut self.pool, lhs)?;
        let expanded = self.expand_tokens(tokens.clone())?;
        if expanded.len() == tokens.len()
            && expanded
                .iter()
                .zip(&tokens)
                .all(|(a, b)| self.tok_text(a) == self.tok_text(b))
        {
            return Ok(text);
        }
        Ok(self.tokens_text(&expanded))
    }
}

#[inline]
fn is_document_helper_candidate(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "IfNoValueTF"
            | "IfNoValueT"
            | "IfNoValueF"
            | "IfValueTF"
            | "IfValueT"
            | "IfValueF"
            | "IfBooleanTF"
            | "IfBooleanT"
            | "IfBooleanF"
            | "IfBlankTF"
            | "IfBlankT"
            | "IfBlankF"
            | "ShowCommand"
            | "ifstrequal"
            | "BooleanTrue"
            | "BooleanFalse"
            | "UseName"
            | "ExpandArgs"
            | "ProcessList"
            | "inteval"
            | "fpeval"
            | "dimeval"
            | "skipeval"
            | "expandableinput"
    )
}

/// The tokens of a macro body with its parameters replaced by arguments.
pub(super) fn token_cost(tokens: &[Tok]) -> usize {
    // A long literal uses more memory than a one-character token.
    tokens.iter().map(|tok| 1 + tok.span.len() / 64).sum()
}

pub(super) fn substitute(
    body: &[Tok],
    arguments: &[Vec<Tok>],
    mut limit: usize,
) -> Option<(Vec<Tok>, bool)> {
    let mut tokens = body.iter().peekable();
    let mut out = Vec::new();
    while let Some(tok) = tokens.next() {
        let replacement = if tok.kind() == Kind::Param(0)
            && tok.span.len() == 1
            && let Some(next) = tokens.next_if(|tok| matches!(tok.kind(), Kind::Param(_)))
        {
            std::slice::from_ref(next)
        } else if let Kind::Param(n @ 1..) = tok.kind() {
            let Some(argument) = arguments.get(usize::from(n) - 1) else {
                return Some((out, true));
            };
            argument
        } else {
            std::slice::from_ref(tok)
        };
        limit = limit.checked_sub(token_cost(replacement))?;
        out.extend_from_slice(replacement);
    }
    Some((out, false))
}
