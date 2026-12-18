//! Hot unknown-command raw-suffix scanning and `\texttt` inline code formatting.

use super::*;
use weavon_ast::Block;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

impl<'a, 'c> Parser<'a, 'c> {
    pub fn unknown_inline(&mut self, source: &str, out: &mut Inlines) -> R<()> {
        let after_overlay = self.bumps == self.overlay_end;
        // Pandoc drops the overlay but keeps the spaces before it.
        let with_spaces;
        let source = if after_overlay && !self.overlay_spaces.is_empty() {
            with_spaces = format!("{source}{}", self.overlay_spaces);
            with_spaces.as_str()
        } else {
            source
        };
        // A word such as `\egroup ` that holds its spaces takes no more.
        let skip_spaces = source
            .get(1..)
            .and_then(|rest| rest.chars().next())
            .is_some_and(|ch| ch.is_alphabetic() || ch == '@')
            && !source.ends_with([' ', '\t'])
            && !after_overlay;
        // Pandoc reads a star only before the overlay. The spaces and the
        // overlay after the star are not in the raw text.
        let star = !after_overlay
            && self
                .scan()
                .find(|tok| !(skip_spaces && tok.tag() == KindTag::Space))
                .is_some_and(|tok| tok.kind() == Kind::Other('*'));
        let space = !after_overlay && self.space_after_expanded(source);
        if !star
            && !space
            && !self.finished
            && self.recorders.is_empty()
            && self.pending.is_empty()
            && self.skips.is_empty()
            && self.copies == 0
        {
            let raw_tex = self.raw_tex();
            let start_pos = self.position;
            let start_bumps = self.bumps;
            let zero_copy_ok = if raw_tex {
                if skip_spaces {
                    self.skip_word_spaces();
                }
                self.try_raw_inline_suffix_zero_copy()?
            } else {
                self.skip_raw_inline_suffix_fast(skip_spaces)?
            };
            if zero_copy_ok {
                let end_pos = self.position;
                if raw_tex || (self.field.is_none() && self.context.records_info()) {
                    let raw = if end_pos == start_pos {
                        text_from(source)
                    } else if self.tokens.at(start_pos).span.is_source()
                        && self.tokens.at(end_pos - 1).span.is_source()
                    {
                        let first = self.tokens[start_pos];
                        let last = self.tokens[end_pos - 1];
                        let rest_start = first.span.byte_start();
                        let rest_end = last.span.byte_start() + last.span.len();
                        if start_pos > 0
                            && self.tokens[start_pos - 1].span.is_source()
                            && self.tokens[start_pos - 1].span.byte_start()
                                + self.tokens[start_pos - 1].span.len()
                                == rest_start
                            && self.tokens[start_pos - 1].span.len() == source.len()
                            && (std::ptr::eq(
                                self.input
                                    [self.tokens[start_pos - 1].span.byte_start()..rest_start]
                                    .as_ptr(),
                                source.as_ptr(),
                            ) || &self.input
                                [self.tokens.at(start_pos - 1).span.byte_start()..rest_start]
                                == source)
                        {
                            text_from(
                                self.input
                                    .at(self.tokens.at(start_pos - 1).span.byte_start()..rest_end),
                            )
                        } else {
                            let rest = self.input.at(rest_start..rest_end);
                            let mut s = Text::with_capacity(source.len() + rest.len());
                            s.push_str(source);
                            s.push_str(rest);
                            s
                        }
                    } else {
                        let rest = self.tokens_text(self.tokens.at(start_pos..end_pos));
                        let mut s = Text::with_capacity(source.len() + rest.len());
                        s.push_str(source);
                        s.push_str(&rest);
                        s
                    };
                    if raw_tex {
                        out.push(Inline::raw_inline(Format::new("latex"), raw));
                    } else {
                        let pos = if let Some(&next) = self.tokens.get(end_pos)
                            && next.span.is_source()
                        {
                            let (line, column) = self.offset_line_column(next.span.byte_start());
                            SourcePos::new(self.source_name.clone(), line, column)
                        } else {
                            self.position_of_next()
                        };
                        self.context.report(LogMessage::SkippedContent(raw, pos));
                    }
                }
                return Ok(());
            }
            self.position = start_pos;
            self.bumps = start_bumps;
        }
        let need_raw = self.raw_tex() || (self.field.is_none() && self.context.records_info());
        if need_raw {
            self.start_record_with(source);
        }
        if space {
            self.recorders.push_str(" ");
        }
        if skip_spaces {
            self.skip_word_spaces();
        }
        if star {
            self.take_raw_star(&mut Vec::new());
            self.unrecorded(|parser| parser.skip_overlay(false));
        }
        let result = (self.cold.raw_inline_suffix)(self);
        let raw = need_raw.then(|| self.stop_record());
        result?;
        if let Some(raw) = raw {
            if self.raw_tex() {
                out.push(Inline::raw_inline(Format::new("latex"), raw));
            } else if self.field.is_none() && self.context.records_info() {
                let pos = self.position_of_next();
                self.context.report(LogMessage::SkippedContent(raw, pos));
            }
        }
        Ok(())
    }

    /// Runs `read`, and keeps the tokens that it reads out of the raw text.
    pub fn unrecorded<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        let mark = self.recorders.mark();
        let result = read(self);
        self.recorders.truncate(mark);
        result
    }

    /// Reads the star of an unknown command into `consumed`. As in Pandoc,
    /// the spaces, line ends and comments after the star are not in the raw
    /// text.
    pub fn take_raw_star(&mut self, consumed: &mut Vec<Tok>) {
        self.take_raw(consumed);
        self.unrecorded(|parser| {
            parser.take_raw_while(consumed, |tok| is_option_space(tok.tag()));
        });
    }

    pub fn take_raw(&mut self, consumed: &mut Vec<Tok>) {
        if let Some(tok) = self.bump() {
            consumed.push(tok);
        }
    }

    pub fn take_raw_while(&mut self, consumed: &mut Vec<Tok>, keep: impl Fn(&Tok) -> bool) {
        while self.peek_raw().is_some_and(&keep) {
            self.take_raw(consumed);
        }
    }

    /// True when Pandoc puts a space after the control word `source`. The
    /// word comes from a macro, and a letter or a digit comes after it.
    pub fn space_after_expanded(&self, source: &str) -> bool {
        self.last_depth > 0
            && !matches!(self.last_origin, Some(Origin::Included))
            && source.len() > 1
            && source
                .at(1..)
                .chars()
                .all(|ch| ch.is_alphabetic() || ch == '@')
            && self
                .peek_raw()
                .is_some_and(|tok| self.tok_text(tok).starts_with(char::is_alphanumeric))
    }

    /// Scans the arguments of an unknown command without a copy. False when
    /// an overlay or a line end before an option needs the full grammar.
    fn skip_raw_inline_suffix_fast(&mut self, skip_spaces: bool) -> R<bool> {
        let tokens = &self.tokens;
        let start_pos = self.position;
        let mut pos = start_pos;
        let mut extra_bumps = 0usize;
        if skip_spaces {
            while tokens
                .get(pos)
                .is_some_and(|tok| tok.tag() == KindTag::Space)
            {
                pos += 1;
            }
        }
        let Some(end) = raw_options_end(tokens, pos, &mut extra_bumps) else {
            return Ok(false);
        };
        pos = end;
        if may_start_raw_dimension(tokens, pos, self.input, &self.pool) {
            return Ok(false);
        }
        while let Some(&tok) = tokens.get(pos) {
            if tok.literal_tag() == KindTag::Open {
                pos += 1;
                let mut nesting = 0usize;
                let mut closed = false;
                while let Some(&t) = tokens.get(pos) {
                    pos += 1;
                    match t.literal_tag() {
                        KindTag::Open => nesting += 1,
                        KindTag::Close if nesting == 0 => {
                            closed = true;
                            break;
                        }
                        KindTag::Close => nesting -= 1,
                        KindTag::TextRun => {
                            extra_bumps += t.raw_payload() as usize * 2 - 2;
                        }
                        _ => {}
                    }
                }
                if !closed {
                    if pos > start_pos {
                        if self.spans.is_some() {
                            let last = tokens.copy_at(pos - 1);
                            if last.depth == 0 && last.span.is_source() {
                                self.source_end = last.span.byte_start() + last.span.len();
                            }
                        }
                        self.bumps += (pos - start_pos) + extra_bumps;
                        self.position = pos;
                        self.expansion_call = None;
                    }
                    self.ends_inside("unexpected end of input")?;
                    return Ok(true);
                }
            } else {
                break;
            }
        }
        if pos > start_pos {
            if self.spans.is_some() {
                let last = tokens.copy_at(pos - 1);
                if last.depth == 0 && last.span.is_source() {
                    self.source_end = last.span.byte_start() + last.span.len();
                }
            }
            self.bumps += (pos - start_pos) + extra_bumps;
            self.position = pos;
            self.expansion_call = None;
        }
        Ok(true)
    }

    fn try_raw_inline_suffix_zero_copy(&mut self) -> R<bool> {
        let mut rounds = Rounds::default();
        let initial_gap = self.bracket_gap().map_or(0, |(gap, _)| gap);
        if initial_gap > 0 && self.closed_raw_option(initial_gap) {
            for _ in 0..initial_gap {
                self.bump();
            }
        }
        loop {
            self.round(&mut rounds)?;
            match self.tokens.get(self.position).map(Tok::kind) {
                Some(Kind::Other('<')) => return Ok(false),
                Some(Kind::Other('[')) if self.closed_raw_option(0) => {
                    if self.skip_bracket_tokens() {
                        self.skip_spaces();
                    }
                }
                _ => break,
            }
        }
        if may_start_raw_dimension(&self.tokens, self.position, self.input, &self.pool) {
            return Ok(false);
        }
        let mut group_rounds = Rounds::default();
        loop {
            self.round(&mut group_rounds)?;
            if self
                .tokens
                .get(self.position)
                .is_some_and(|tok| tok.literal_tag() == KindTag::Open)
            {
                let mut p = self.position + 1;
                let mut nesting = 0usize;
                let mut closed = false;
                while let Some(&tok) = self.tokens.get(p) {
                    if !tok.span.is_source() {
                        return Ok(false);
                    }
                    match tok.literal_kind() {
                        Kind::Open => nesting += 1,
                        Kind::Close if nesting == 0 => {
                            p += 1;
                            closed = true;
                            break;
                        }
                        Kind::Close => nesting -= 1,
                        Kind::Word => {
                            let bytes = tok.text(self.input, &self.pool).as_bytes();
                            if !self.word_bytes_cannot_expand(bytes)
                                && (self.cold.expands_raw_token)(self, &tok)
                            {
                                return Ok(false);
                            }
                        }
                        Kind::Symbol(_)
                            if !self.macros.is_empty()
                                && (self.cold.expands_raw_token)(self, &tok) =>
                        {
                            return Ok(false);
                        }
                        _ => {}
                    }
                    p += 1;
                }
                if !closed {
                    return Ok(false);
                }
                self.bumps += p - self.position;
                self.position = p;
                self.expansion_call = None;
            } else {
                break;
            }
        }
        Ok(true)
    }

    pub fn raw_dimension_tokens(&self) -> Option<usize> {
        let mut iter = self.scan().peekable();
        let mut count = 0usize;
        while iter.next_if(|tok| tok.tag() == KindTag::Space).is_some() {
            count += 1;
        }
        if iter.next_if(|tok| tok.tag() == KindTag::Newline).is_some() {
            count += 1;
            while iter.next_if(|tok| tok.tag() == KindTag::Space).is_some() {
                count += 1;
            }
        }
        let mut dim = 0usize;
        if iter.next_if(|tok| tok.kind() == Kind::Other('=')).is_some() {
            dim += 1;
        }
        if iter.next_if(|tok| tok.kind() == Kind::Other('-')).is_some() {
            dim += 1;
        }
        let first = iter.next()?;
        match first.kind() {
            Kind::Other('.') => {
                let frac = iter.next()?;
                if frac.kind() != Kind::Letters {
                    return None;
                }
                let text = self.tok_first_text(frac);
                if !text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    return None;
                }
                let unit = text.trim_start_matches(|c: char| c.is_ascii_digit());
                if !unit.is_empty() && !is_raw_dimension_unit(unit) {
                    return None;
                }
                dim += 2;
            }
            Kind::Letters => {
                let text = self.tok_first_text(first);
                if !text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    return None;
                }
                let unit = text.trim_start_matches(|c: char| c.is_ascii_digit());
                if !unit.is_empty() {
                    if !is_raw_dimension_unit(unit) {
                        return None;
                    }
                    dim += 1;
                } else {
                    dim += 1;
                    if first.tag() != KindTag::TextRun
                        && iter
                            .peek()
                            .is_some_and(|tok| tok.kind() == Kind::Other('.'))
                    {
                        iter.next();
                        if let Some(after) = iter.peek()
                            && after.kind() == Kind::Letters
                        {
                            let after_text = self.tok_first_text(after);
                            if after_text
                                .as_bytes()
                                .first()
                                .is_some_and(u8::is_ascii_digit)
                            {
                                let after_unit =
                                    after_text.trim_start_matches(|c: char| c.is_ascii_digit());
                                if !after_unit.is_empty() && !is_raw_dimension_unit(after_unit) {
                                    return None;
                                }
                                dim += 2;
                            } else if after_text.chars().next().is_some_and(char::is_alphabetic) {
                                return None;
                            }
                        }
                    }
                }
            }
            _ => return None,
        }
        Some(count + dim)
    }

    pub fn consume_raw_dimension(&mut self, mut consumed: Option<&mut Vec<Tok>>) -> bool {
        let Some(count) = self.raw_dimension_tokens() else {
            return false;
        };
        for _ in 0..count {
            if let Some(tok) = self.bump()
                && let Some(out) = consumed.as_deref_mut()
            {
                out.push(tok);
            }
        }
        true
    }

    /// True when a `]` ends the option whose `[` is `offset` tokens ahead,
    /// before a line end and within `MAX_OPTION_TOKENS` tokens.
    pub fn closed_raw_option(&self, offset: usize) -> bool {
        self.option_end_ahead(offset).is_some_and(|end| {
            end < MAX_OPTION_TOKENS
                && !self
                    .scan()
                    .skip(offset + 1)
                    .take(end)
                    .any(|tok| matches!(tok.tag(), KindTag::Newline | KindTag::Par))
        })
    }
}

/// `\texttt`: text becomes code, also inside each container; a quotation
/// becomes its quotation marks in the code text.
pub fn code_inlines_into(content: &mut Vec<Inline>, out: &mut Inlines) {
    if content.len() == 1 && matches!(content.first(), Some(Inline::Str(_))) {
        if let Some(Inline::Str(text)) = content.pop()
            && !text.is_empty()
        {
            out.push(Inline::code(Attr::default(), text));
        }
        return;
    }
    let mut code = Text::default();
    code_into(content.drain(..), &mut code, out);
    flush_code(&mut code, out);
}

fn code_inlines(content: Vec<Inline>) -> Inlines {
    let mut out = Inlines::default();
    let mut code = Text::default();
    code_into(content.into_iter(), &mut code, &mut out);
    flush_code(&mut code, &mut out);
    out
}

fn flush_code(code: &mut Text, out: &mut Inlines) {
    if !code.is_empty() {
        out.push(Inline::code(Attr::default(), std::mem::take(code)));
    }
}

fn code_into(content: impl Iterator<Item = Inline>, code: &mut Text, out: &mut Inlines) {
    let container = |code: &mut Text, out: &mut Inlines, inline: Inline| {
        flush_code(code, out);
        out.push(inline);
    };
    for inline in content {
        match inline {
            Inline::Str(text) => code.push_str(&text),
            Inline::Space | Inline::SoftBreak => code.push(' '),
            Inline::Quoted(kind, inner) => {
                let (open, close) = match kind {
                    QuoteType::DoubleQuote => ('\u{201c}', '\u{201d}'),
                    QuoteType::SingleQuote => ('\u{2018}', '\u{2019}'),
                };
                code.push(open);
                code_into(inner.into_iter(), code, out);
                code.push(close);
            }
            Inline::Emph(inner) => container(code, out, Inline::Emph(code_inlines(inner).0)),
            Inline::Strong(inner) => container(code, out, Inline::Strong(code_inlines(inner).0)),
            Inline::SmallCaps(inner) => {
                container(code, out, Inline::SmallCaps(code_inlines(inner).0));
            }
            Inline::Underline(inner) => {
                container(code, out, Inline::Underline(code_inlines(inner).0));
            }
            Inline::Strikeout(inner) => {
                container(code, out, Inline::Strikeout(code_inlines(inner).0));
            }
            Inline::Superscript(inner) => {
                container(code, out, Inline::Superscript(code_inlines(inner).0));
            }
            Inline::Subscript(inner) => {
                container(code, out, Inline::Subscript(code_inlines(inner).0));
            }
            Inline::Span(b) => {
                let (attr, inner) = *b;
                container(code, out, Inline::span(attr, code_inlines(inner).0));
            }
            Inline::Link(b) => {
                let (attr, inner, target) = *b;
                container(code, out, Inline::link(attr, code_inlines(inner).0, target));
            }
            Inline::Image(b) => {
                let (attr, inner, target) = *b;
                container(
                    code,
                    out,
                    Inline::image(attr, code_inlines(inner).0, target),
                );
            }
            Inline::Note(blocks) => {
                let blocks = blocks
                    .into_iter()
                    .map(|block| match block {
                        Block::Para(inner) => Block::Para(code_inlines(inner).0),
                        Block::Plain(inner) => Block::Plain(code_inlines(inner).0),
                        other => other,
                    })
                    .collect();
                container(code, out, Inline::Note(blocks));
            }
            other => container(code, out, other),
        }
    }
}

pub(super) fn may_start_raw_dimension(
    tokens: &[Tok],
    mut pos: usize,
    input: &str,
    pool: &TextPool,
) -> bool {
    while tokens
        .get(pos)
        .is_some_and(|tok| tok.tag() == KindTag::Space)
    {
        pos += 1;
    }
    if tokens
        .get(pos)
        .is_some_and(|tok| tok.tag() == KindTag::Newline)
    {
        pos += 1;
        while tokens
            .get(pos)
            .is_some_and(|tok| tok.tag() == KindTag::Space)
        {
            pos += 1;
        }
    }
    let Some(&tok) = tokens.get(pos) else {
        return false;
    };
    match tok.tag() {
        KindTag::Other => matches!(tok.raw_payload() as u8, b'=' | b'-' | b'.'),
        KindTag::Letters | KindTag::TextRun => tok
            .text(input, pool)
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_digit),
        _ => false,
    }
}

fn is_raw_dimension_unit(unit: &str) -> bool {
    weavon_ast::is_name!(
        unit,
        "pt" | "pc" | "in" | "bp" | "cm" | "mm" | "dd" | "cc" | "sp" | "em" | "ex" | "mu" | "px"
    )
}

/// Where the options of an unknown command end, from `scan` after the
/// spaces of its name. As in Pandoc, an option in brackets holds the spaces,
/// the line end and the comments after it. None when a star, an overlay, a
/// space before the first option, or an option that no `]` ends within
/// `MAX_OPTION_TOKENS` tokens needs the full grammar. `extra` gets the bumps
/// of the text runs in the options.
pub(super) fn raw_options_end(tokens: &[Tok], mut scan: usize, extra: &mut usize) -> Option<usize> {
    let mut gap = scan;
    while tokens
        .get(gap)
        .is_some_and(|tok| is_option_space(tok.tag()))
    {
        gap += 1;
    }
    if gap > scan && tokens.get(gap).is_some_and(|tok| is_other(tok, b'[')) {
        return None;
    }
    while let Some(tok) = tokens.get(scan) {
        if is_other(tok, b'*') || is_other(tok, b'<') {
            return None;
        }
        if !is_other(tok, b'[') {
            break;
        }
        scan += 1;
        let option = scan;
        let mut nesting = 0usize;
        loop {
            if scan - option == MAX_OPTION_TOKENS {
                return None;
            }
            let inner = *tokens.get(scan)?;
            scan += 1;
            match inner.literal_tag() {
                KindTag::Open => nesting += 1,
                KindTag::Close => nesting = nesting.saturating_sub(1),
                KindTag::Other if inner.raw_payload() == u32::from(b']') && nesting == 0 => break,
                KindTag::TextRun => *extra += inner.raw_payload() as usize * 2 - 2,
                _ => {}
            }
        }
        while tokens
            .get(scan)
            .is_some_and(|inner| is_option_space(inner.tag()))
        {
            scan += 1;
        }
    }
    Some(scan)
}

/// True for a token that Pandoc reads before and after an option: a space,
/// a line end or a comment.
pub fn is_option_space(tag: KindTag) -> bool {
    matches!(tag, KindTag::Space | KindTag::Newline | KindTag::Comment)
}

fn is_other(tok: &Tok, byte: u8) -> bool {
    tok.tag() == KindTag::Other && tok.raw_payload() == u32::from(byte)
}
