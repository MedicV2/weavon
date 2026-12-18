use super::*;
use weavon_ast::slicing::SliceExt as _;

mod blocks;
mod fast_list;
mod fast_run;
mod plain_scan;
mod symbols;
mod words;

use fast_run::{FastRun, LastInline};
pub use plain_scan::push_extracting_spaces_from;
use plain_scan::{coalesce_plain_text, is_plain_other_payload, try_fast_inline_cmd};
pub use symbols::letter_symbol;
pub use words::{URL_ESCAPES, unescape};

impl<'a, 'c> Parser<'a, 'c> {
    pub fn inlines(&mut self, until: Until) -> R<Inlines> {
        let mut out = self.take_inlines();
        let previous = self.restricted_inlines;
        self.restricted_inlines |= matches!(until, Until::Argument | Until::Bracket);
        let result = self.inlines_into(&mut out, until);
        self.restricted_inlines = previous;
        if let Err(err) = result {
            self.recycle_inlines(out);
            return Err(err);
        }
        Ok(out)
    }

    /// The inlines up to `until`. On an error, `out` holds the inlines before it.
    pub fn inlines_into(&mut self, out: &mut Inlines, until: Until) -> R<()> {
        self.inlines_into_inner(out, until, false)
    }

    /// Like `inlines_into`, dropping leading spaces/newlines while `out` is empty
    /// because the caller immediately trims the resulting list.
    pub fn inlines_into_trimmed(&mut self, out: &mut Inlines, until: Until) -> R<()> {
        self.inlines_into_inner(out, until, true)
    }

    fn inlines_into_inner(&mut self, out: &mut Inlines, until: Until, trim_leading: bool) -> R<()> {
        let paragraph = matches!(until, Until::Paragraph);
        let outer_trials = if paragraph {
            std::mem::take(&mut self.group_trials)
        } else {
            Vec::new()
        };
        let mut open_quotes: Vec<(QuoteType, Inlines, usize)> = Vec::new();
        let result = self.inlines_into_loop(out, &mut open_quotes, until, trim_leading);
        if !matches!(result, Err(Stop::TooDeep)) {
            self.flush_open_quotes(out, &mut open_quotes);
        }
        if paragraph {
            self.end_group_trials();
            self.group_trials = outer_trials;
        }
        result
    }

    /// Pandoc first tries to read a group word as a group up to the end of
    /// the paragraph. The failed try keeps its messages, so the messages
    /// after the word come one more time before the messages of the word.
    pub fn end_group_trials(&mut self) {
        while let Some(word) = self.group_trials.pop() {
            let after = self.context.release_messages();
            for message in after.clone().into_iter().chain(word).chain(after) {
                self.context.report(message);
            }
        }
    }

    fn flush_open_quotes(
        &mut self,
        out: &mut Inlines,
        open_quotes: &mut Vec<(QuoteType, Inlines, usize)>,
    ) {
        for (kind, mut inner, _) in open_quotes.drain(..) {
            out.push_str(if kind == QuoteType::DoubleQuote {
                "\u{201c}"
            } else {
                "\u{2018}"
            });
            out.append_from(&mut inner);
            self.recycle_inlines(inner);
        }
    }

    fn inlines_into_loop(
        &mut self,
        root_out: &mut Inlines,
        open_quotes: &mut Vec<(QuoteType, Inlines, usize)>,
        until: Until,
        root_trim_leading: bool,
    ) -> R<()> {
        let mut rounds = Rounds::default();
        let is_bracket = until == Until::Bracket;
        loop {
            self.mark_body_progress();
            let effective_until = open_quotes
                .last()
                .map_or(until, |&(kind, _, _)| Until::Quote(kind));
            let is_quote = matches!(effective_until, Until::Quote(_));
            let trim_leading = root_trim_leading && open_quotes.is_empty();
            // Tight inner fast loop for contiguous plain-text & whitespace source tokens:
            // skips `peek_kind`, `expand`, `round`, and per-token field reloads.
            if !self.finished
                && self.pending.is_empty()
                && self.skips.is_empty()
                && self.recorders.is_empty()
            {
                let out: &mut Inlines = open_quotes
                    .last_mut()
                    .map_or(&mut *root_out, |(_, buf, _)| buf);
                self.fast_run(out, is_bracket, is_quote, trim_leading);
                match self.word_after_fast_run(out, &mut rounds, until, effective_until)? {
                    LoopStep::Continue => continue,
                    LoopStep::Break => break,
                    LoopStep::Fallback => {}
                }
            }
            let Some(kind) = self.peek_kind()? else {
                break;
            };
            self.round(&mut rounds)?;
            if kind == Kind::Other('`')
                && self.code_text == 0
                && self.extensions.contains(Extension::Smart)
            {
                self.bump();
                let qkind = if self
                    .peek_raw()
                    .is_some_and(|tok| tok.kind() == Kind::Other('`'))
                {
                    self.bump();
                    QuoteType::DoubleQuote
                } else {
                    QuoteType::SingleQuote
                };
                // An empty buffer allocates nothing: a run of open quotes uses
                // memory in proportion to the input.
                open_quotes.push((qkind, Inlines::default(), 0));
                continue;
            }
            if kind == Kind::Other('\'') && self.code_text == 0 {
                match effective_until {
                    Until::Quote(QuoteType::DoubleQuote) if self.next_is_other_after('\'') => {
                        if self.close_open_quote(root_out, open_quotes, 2)? == QuoteClose::Closed {
                            continue;
                        }
                        break;
                    }
                    Until::Quote(QuoteType::SingleQuote) if !self.next_is_letters_after() => {
                        if self.close_open_quote(root_out, open_quotes, 1)? == QuoteClose::Closed {
                            continue;
                        }
                        break;
                    }
                    _ => {}
                }
            }
            match (until, kind) {
                (Until::Paragraph | Until::Quote(_), Kind::Open | Kind::Close)
                    if !self.native_features && self.raw_group_word_ahead(kind) =>
                {
                    let out = open_quotes
                        .last_mut()
                        .map_or(&mut *root_out, |(_, buf, _)| buf);
                    self.raw_group_word(out)?;
                    continue;
                }
                (
                    Until::Close | Until::Argument | Until::Quote(_) | Until::Bracket,
                    Kind::Close,
                ) => {
                    break;
                }
                (Until::Bracket, Kind::Other(']')) => break,
                (Until::Paragraph, Kind::Close) if self.depth == self.top_depth => {
                    if !self.native_features && !self.peek_raw().is_some_and(Tok::is_group_word) {
                        return Err(self.unexpected());
                    }
                    self.bump();
                    continue;
                }
                (Until::Paragraph, Kind::Close) => break,
                (Until::Paragraph | Until::Quote(_), Kind::Par) => break,
                (Until::Argument | Until::Bracket, Kind::Par) => {
                    if !open_quotes.is_empty() {
                        self.flush_open_quotes(root_out, open_quotes);
                    }
                    if let Some(tok) = self.bump() {
                        if self.native_features {
                            root_out.push(Inline::SoftBreak);
                            continue;
                        }
                        let text = self.tok_text(&tok);
                        if text == "\\par" {
                            self.skip_word_spaces();
                            return Err(self.unexpected_word());
                        }
                        if text.bytes().filter(|&byte| byte == b'\n').count() > 1 {
                            let (line, _) = self.tok_position(&tok);
                            self.stop_at(line + 2, 1, "unexpected ()")?;
                        }
                    }
                    continue;
                }
                (_, Kind::Open) if self.unclosed_group_word_ahead() => {
                    self.bump();
                    continue;
                }
                (Until::Paragraph | Until::Quote(_), Kind::Open)
                    if (self.cold.group_holds_block)(self) =>
                {
                    break;
                }
                (_, Kind::Word) if self.spans.is_none() && self.field.is_none() => {
                    if let Some(&tok) = self.peek_raw() {
                        let source = self.tok_text_cow(&tok);
                        let name = source.strip_prefix('\\').unwrap_or(&source);
                        if matches!(until, Until::Paragraph | Until::Quote(_))
                            && self.starts_block(name)
                            || self.native_group_ends_at(name, until)
                        {
                            break;
                        }
                        let out = open_quotes
                            .last_mut()
                            .map_or(&mut *root_out, |(_, buf, _)| buf);
                        self.inline_word(tok, &source, name, out, effective_until)?;
                        continue;
                    }
                }
                (Until::Paragraph | Until::Quote(_), Kind::Word)
                    if self
                        .peek_raw()
                        .and_then(|tok| self.tok_word(tok))
                        .is_some_and(|name| self.starts_block(name)) =>
                {
                    break;
                }
                _ => {}
            }
            let out = open_quotes
                .last_mut()
                .map_or(&mut *root_out, |(_, buf, _)| buf);
            self.inline(out, effective_until)?;
        }
        Ok(())
    }

    #[inline(always)]
    fn fast_run(
        &mut self,
        out: &mut Inlines,
        is_bracket: bool,
        is_quote: bool,
        trim_leading: bool,
    ) {
        let fast_symbols = self.spans.is_none() && self.field.is_none();
        let fast_unknown = fast_symbols
            && !self.extensions.contains(Extension::RawTex)
            && self.copies == 0
            && self.depth < self.max_depth
            && self.flags.is_empty();
        let context = &mut *self.context;
        let records_info = context.records_info();
        let mut run = FastRun {
            tokens: &self.tokens,
            input: self.input,
            input_is_ascii: self.input_is_ascii,
            code_text: self.code_text > 0,
            fast_symbols,
            macro_mask: if self.extensions.contains(Extension::LatexMacros) {
                self.macros.active_first_byte_mask()
            } else {
                0
            },
            env_non_empty: !self.environments.is_empty(),
            fast_unknown,
            native_features: self.native_features,
            can_inline_cmd: fast_symbols && self.depth + 2 <= self.max_depth,
            can_fast_label: fast_unknown && self.floats.is_empty() && self.active_note.is_none(),
            below_max_depth: self.depth < self.max_depth,
            is_bracket,
            is_quote,
            trim_leading,
            lc: self.line_cursor.get(),
            lc_dirty: false,
            line_offsets: &self.line_offsets,
            last_line_idx: &self.last_line_idx,
            source_name: &self.source_name,
            pool: &self.pool,
            context,
            records_info,
            pos: self.position,
            extra_bumps: 0,
            last_inline: LastInline::of(out),
        };
        run.run(out);
        let FastRun {
            pos,
            lc,
            lc_dirty,
            extra_bumps,
            ..
        } = run;
        if lc_dirty {
            self.line_cursor.set(lc);
        }
        if pos > self.position {
            self.bumps += (pos - self.position) + extra_bumps;
            self.position = pos;
            self.expansion_call = None;
            self.mark_body_progress();
        }
    }

    #[inline(always)]
    fn word_after_fast_run(
        &mut self,
        out: &mut Inlines,
        rounds: &mut Rounds,
        until: Until,
        effective_until: Until,
    ) -> R<LoopStep> {
        if self.spans.is_none()
            && self.field.is_none()
            && let Some(&tok) = self.tokens.get(self.position)
            && tok.tag() == KindTag::Word
            && tok.span.is_source()
            && !tok.frozen
        {
            let start_byte = tok.span.byte_start();
            let source = self.input.at(start_byte..start_byte + tok.span.len());
            if self.word_bytes_cannot_expand(source.as_bytes()) {
                self.round(rounds)?;
                let name = source.strip_prefix('\\').unwrap_or(source);
                if matches!(until, Until::Paragraph | Until::Quote(_)) && self.starts_block(name)
                    || self.native_group_ends_at(name, until)
                {
                    return Ok(LoopStep::Break);
                }
                self.inline_word(tok, source, name, out, effective_until)?;
                return Ok(LoopStep::Continue);
            }
        }
        Ok(LoopStep::Fallback)
    }

    #[inline(always)]
    fn close_open_quote(
        &mut self,
        root_out: &mut Inlines,
        open_quotes: &mut Vec<(QuoteType, Inlines, usize)>,
        closer_tokens: usize,
    ) -> R<QuoteClose> {
        let Some((qkind, inner, child_depth)) = open_quotes.pop() else {
            return Ok(QuoteClose::NoneOpen);
        };
        let quoted_depth = child_depth + 1;
        if self.depth + quoted_depth > self.max_depth {
            self.recycle_inlines(inner);
            return Err(Stop::TooDeep);
        }
        for _ in 0..closer_tokens {
            self.bump();
        }
        let exact = self.finish_inlines(inner);
        if let Some((_, parent, parent_depth)) = open_quotes.last_mut() {
            parent.push(Inline::Quoted(qkind, exact));
            *parent_depth = (*parent_depth).max(quoted_depth);
        } else {
            root_out.push(Inline::Quoted(qkind, exact));
        }
        Ok(QuoteClose::Closed)
    }

    pub fn next_is_other_after(&self, c: char) -> bool {
        self.ahead()
            .nth(1)
            .is_some_and(|tok| tok.kind() == Kind::Other(c))
    }

    pub fn next_is_letters_after(&self) -> bool {
        self.ahead()
            .nth(1)
            .is_some_and(|tok| tok.kind() == Kind::Letters)
    }

    #[inline(always)]
    fn fast_is_latex_block_only(&self, name: &str) -> bool {
        let bytes = name.as_bytes();
        let Some(&b0) = bytes.first() else {
            return false;
        };
        if !matches!(
            b0,
            b'a' | b'b'
                | b'c'
                | b'd'
                | b'e'
                | b'f'
                | b'g'
                | b'i'
                | b'l'
                | b'm'
                | b'n'
                | b'p'
                | b'r'
                | b's'
                | b't'
                | b'u'
                | b'D'
                | b'E'
        ) || bytes.last() == Some(&b'k')
            || (b0 == b't' && bytes.get(1) == Some(&b'e'))
        {
            return false;
        }
        (self.cold.is_latex_block_only)(name)
    }

    #[inline(always)]
    fn fast_is_active_definition(&self, name: &str) -> bool {
        if !self.extensions.contains(Extension::LatexMacros) {
            return false;
        }
        let bytes = name.as_bytes();
        let Some(&b0) = bytes.first() else {
            return false;
        };
        if !matches!(
            b0,
            b'n' | b'r' | b'p' | b'd' | b'g' | b'e' | b'x' | b'l' | b'D' | b'N' | b'R' | b'P'
        ) || !matches!(bytes.last(), Some(b'd' | b'f' | b'l' | b'r' | b't' | b'y'))
        {
            return false;
        }
        (self.cold.is_active_definition)(self, name)
    }

    /// True when the next token is a group word that Pandoc reads as a
    /// command in a paragraph. Each close is such a word. An open is such a
    /// word when its group does not close, holds a block, or holds a
    /// declaration such as `\bf`.
    pub fn raw_group_word_ahead(&self, kind: Kind) -> bool {
        if !self.peek_raw().is_some_and(Tok::is_group_word) {
            return false;
        }
        if kind == Kind::Close {
            return true;
        }
        if self.group_word_unclosed_in_input() {
            return self
                .group_close_in_expansion()
                .is_none_or(|declaration| declaration);
        }
        (self.cold.group_holds_block)(self) || self.group_holds_declaration()
    }

    /// For a group word ahead that no token of the input closes: `Some`
    /// when a macro in its paragraph expands to the group word that closes
    /// it, because Pandoc expands macros while it reads a group. The value
    /// is true when the group holds a declaration such as `\bf`. The scan
    /// reads the body of each macro in place of its name, and the arguments
    /// after it as input.
    pub fn group_close_in_expansion(&self) -> Option<bool> {
        if self.macros.is_empty() || !self.extensions.contains(Extension::LatexMacros) {
            return None;
        }
        let budget = EXPANSION_SCANS_PER_TOKEN * self.input_tokens + BASE_EXPANSION_SCANS;
        let mut bodies: Vec<std::slice::Iter<'_, Tok>> = Vec::new();
        let mut input = self.scan();
        let mut nesting = 0usize;
        let mut declaration = false;
        loop {
            let scans = self.expansion_scans.get();
            if scans >= budget {
                return None;
            }
            self.expansion_scans.set(scans + 1);
            let tok = match bodies.last_mut() {
                Some(body) => match body.next() {
                    Some(tok) => tok,
                    None => {
                        bodies.pop();
                        continue;
                    }
                },
                None => input.next()?,
            };
            match self.group_kind(tok) {
                Kind::Open => nesting += 1,
                Kind::Close if nesting == 1 => return Some(declaration),
                Kind::Close => nesting = nesting.saturating_sub(1),
                Kind::Par => return None,
                Kind::Word => {
                    let name = self.tok_word(tok)?;
                    match self.macros.get(name) {
                        Some(definition) if !tok.frozen => {
                            if bodies.len() == MAX_BODY_DEPTH {
                                return None;
                            }
                            bodies.push(definition.body.iter());
                        }
                        _ if matches!(name, "begin" | "end")
                            || self.fast_is_latex_block_only(name) =>
                        {
                            return None;
                        }
                        _ => declaration |= nesting == 1 && is_declaration(name),
                    }
                }
                _ => {}
            }
        }
    }

    /// True when the group that the next token opens holds a declaration
    /// such as `\bf` outside its inner groups. In Pandoc, the declaration
    /// reads on past the group word that closes the group.
    fn group_holds_declaration(&self) -> bool {
        let mut nesting = 0usize;
        for tok in self.scan().skip(1) {
            match self.group_kind(tok) {
                Kind::Open => nesting += 1,
                Kind::Close if nesting == 0 => return false,
                Kind::Close => nesting -= 1,
                Kind::Word if nesting == 0 && self.tok_word(tok).is_some_and(is_declaration) => {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// The kind of a token when Pandoc matches groups. In compatibility
    /// mode, a `\bgroup` or an `\egroup` that no expansion marked yet is an
    /// open or a close.
    pub fn group_kind(&self, tok: &Tok) -> Kind {
        match tok.kind() {
            Kind::Word if !self.native_features => match self.tok_word(tok) {
                Some("bgroup") => Kind::Open,
                Some("egroup") => Kind::Close,
                _ => Kind::Word,
            },
            kind => kind,
        }
    }

    /// Reads a group word as an unknown command, as Pandoc does when the
    /// word opens or closes no group of the paragraph.
    pub fn raw_group_word(&mut self, out: &mut Inlines) -> R<()> {
        let Some(tok) = self.bump() else {
            return Ok(());
        };
        self.skip_overlay(true);
        let source = self.tok_text_cow(&tok);
        if tok.tag() == KindTag::Close {
            return self.unknown_inline(&source, out);
        }
        self.context.hold_messages();
        let result = self.unknown_inline(&source, out);
        let word = self.context.release_messages();
        self.group_trials.push(word);
        self.context.hold_messages();
        result
    }

    fn starts_block(&self, name: &str) -> bool {
        weavon_ast::match_name! { name,
            "begin" => self
                .environment_name_ahead_cow()
                .is_none_or(|environment| !(self.cold.is_inline_environment)(&environment)),
            "end" => true,
            "textcolor" | "colorbox" => (self.cold.color_holds_block)(self),
            "write" => self.write_stream(),
            _ => self.fast_is_latex_block_only(name),
        }
    }

    pub fn write_stream(&self) -> bool {
        self.ahead()
            .nth(1)
            .is_some_and(|tok| tok.tag() != KindTag::TextRun && self.tok_text(tok) == "18")
            && self
                .ahead()
                .nth(2)
                .is_some_and(|tok| tok.tag() == KindTag::Open)
    }
}

/// True for a declaration such as `\bf` that in Pandoc reads the rest of
/// the paragraph, also a group word that closes its group.
pub fn is_declaration(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "em" | "it"
            | "itshape"
            | "sl"
            | "slshape"
            | "bf"
            | "bfseries"
            | "scshape"
            | "tt"
            | "ttfamily"
    )
}

/// The deepest chain of macro bodies that
/// [`Parser::group_close_in_expansion`] reads.
const MAX_BODY_DEPTH: usize = 64;

#[derive(Clone, Copy)]
enum LoopStep {
    Continue,
    Break,
    Fallback,
}

#[derive(PartialEq, Eq)]
enum QuoteClose {
    Closed,
    NoneOpen,
}

fn overlay_may_follow(tokens: &[Tok], pos: usize) -> bool {
    let after_word = match tokens.get(pos).map(Tok::tag) {
        Some(KindTag::Word) => true,
        Some(KindTag::Symbol) => false,
        _ => return false,
    };
    tokens[pos + 1..]
        .iter()
        .find(|tok| !(after_word && tok.tag() == KindTag::Space))
        .is_some_and(|tok| tok.tag() == KindTag::Other && tok.raw_payload() == u32::from(b'<'))
}
