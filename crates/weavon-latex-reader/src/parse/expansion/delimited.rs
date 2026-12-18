use super::*;

pub(super) struct DelimitedMatch {
    pub(in super::super) arguments: Vec<Vec<Tok>>,
    pub(in super::super) consumed: usize,
    pub(super) carry: Option<Tok>,
}

enum DelimiterMiss {
    Mismatch,
    End(usize),
    Paragraph,
}

impl<'a, 'c> Cold<'_, 'a, 'c> {
    /// The arguments of a macro with delimited parameters, as TeX matches
    /// its parameter text: the arguments, the number of tokens after the
    /// macro name that they take, and the rest of a letter run that the
    /// last undelimited argument split. `None` when the input does not
    /// match: Pandoc then reads the macro as an unknown command.
    pub(super) fn delimited_arguments(
        &mut self,
        delimiters: &Delimiters,
    ) -> R<Option<DelimitedMatch>> {
        if self.has_text_runs {
            self.materialize_all_text_runs();
        }
        let in_input = self.pending.is_empty() && self.skips.is_empty() && !plain_scans();
        let start = self.raw_position();
        let key = (delimiters.id, self.restricted_inlines);
        if in_input
            && let Some(&(from, to)) = self.failed_delimiters.get(&key)
            && from <= start
            && start < to
        {
            return Ok(None);
        }
        match self.match_delimited(&delimiters.chunks) {
            Ok(found) => Ok(Some(found)),
            Err(DelimiterMiss::End(used)) => {
                self.remember_failed_delimiter(in_input, key, start, used);
                Ok(None)
            }
            Err(DelimiterMiss::Mismatch) => Ok(None),
            Err(DelimiterMiss::Paragraph) => {
                if let Some(tok) = self.peek_raw() {
                    return Err(self.error_at(tok, "unexpected ()"));
                }
                Ok(None)
            }
        }
    }

    /// The plain match of `delimited_arguments`. The error holds the
    /// number of tokens examined when the input ends before a delimiter.
    fn match_delimited(&self, delimiters: &[Delimiter]) -> Result<DelimitedMatch, DelimiterMiss> {
        let mut tokens = self.scan().skip(1).peekable();
        let mut used = 0usize;
        while tokens.next_if(|tok| tok.tag() == KindTag::Space).is_some() {
            used += 1;
        }
        let (prefix, rest) = delimiters.split_first().ok_or(DelimiterMiss::Mismatch)?;
        for index in 0..prefix.tokens.len() {
            used += 1;
            if tokens
                .next()
                .is_none_or(|tok| !prefix.matches(index, tok.literal_kind(), self.tok_text(tok)))
            {
                return Err(DelimiterMiss::Mismatch);
            }
        }
        let mut carry: Option<Tok> = None;
        let mut arguments = Vec::new();
        for delimiter in rest {
            let mut argument = Vec::new();
            if delimiter.tokens.is_empty() {
                if carry.is_none() {
                    while tokens.next_if(|tok| tok.tag() == KindTag::Space).is_some() {
                        used += 1;
                    }
                }
                let tok = match carry.take() {
                    Some(tok) => tok,
                    None => {
                        used += 1;
                        *tokens.next().ok_or(DelimiterMiss::Mismatch)?
                    }
                };
                match tok.literal_kind() {
                    Kind::Open => {
                        let mut nesting = 0usize;
                        loop {
                            used += 1;
                            let inner = *tokens.next().ok_or(DelimiterMiss::Mismatch)?;
                            match inner.literal_kind() {
                                Kind::Open => nesting += 1,
                                Kind::Close if nesting == 0 => break,
                                Kind::Close => nesting -= 1,
                                _ => {}
                            }
                            argument.push(inner);
                        }
                    }
                    Kind::Close => return Err(DelimiterMiss::Mismatch),
                    Kind::Letters => {
                        let text = self.tok_text(&tok);
                        let mut chars = text.chars();
                        if let Some(first_ch) = chars.next()
                            && !chars.as_str().is_empty()
                        {
                            let first_len = first_ch.len_utf8();
                            argument.push(Tok::with_meta(
                                Kind::Letters,
                                tok.span.slice(0, first_len),
                                tok.depth,
                                tok.frozen,
                            ));
                            carry = Some(Tok::with_meta(
                                Kind::Letters,
                                tok.span.slice(first_len, text.len() - first_len),
                                tok.depth,
                                tok.frozen,
                            ));
                        } else {
                            argument.push(tok);
                        }
                    }
                    _ => argument.push(tok),
                }
            } else {
                let mut nesting = 0usize;
                if let Some(tok) = carry.take() {
                    argument.push(tok);
                }
                let mut matched = 0;
                loop {
                    used += 1;
                    let Some(&tok) = tokens.next() else {
                        return Err(DelimiterMiss::End(used));
                    };
                    if self.restricted_inlines && tok.tag() == KindTag::Par {
                        return Err(DelimiterMiss::Paragraph);
                    }
                    if nesting == 0 {
                        matched =
                            delimiter.advance(matched, tok.literal_kind(), self.tok_text(&tok));
                    }
                    match tok.literal_kind() {
                        Kind::Open => nesting += 1,
                        Kind::Close if nesting == 0 => return Err(DelimiterMiss::Mismatch),
                        Kind::Close => nesting -= 1,
                        _ => {}
                    }
                    argument.push(tok);
                    if matched == delimiter.tokens.len() {
                        argument.truncate(argument.len() - matched);
                        break;
                    }
                }
                // Pandoc drops the braces of the groups at the top of a
                // delimited argument.
                let mut depth = 0usize;
                argument.retain(|tok| match tok.literal_kind() {
                    Kind::Open => {
                        depth += 1;
                        depth > 1
                    }
                    Kind::Close => {
                        depth = depth.saturating_sub(1);
                        depth > 0
                    }
                    _ => true,
                });
            }
            arguments.push(argument);
        }
        Ok(DelimitedMatch {
            arguments,
            consumed: used,
            carry,
        })
    }

    /// Remembers that a delimiter does not follow `start` up to the end of
    /// the input, when no group is in that range: a later search from a
    /// position in it fails too.
    fn remember_failed_delimiter(
        &mut self,
        in_input: bool,
        key: (usize, bool),
        start: usize,
        used: usize,
    ) {
        let grouped = self
            .tokens
            .get(start..start + used)
            .is_none_or(|range| range.iter().any(|tok| tok.tag() == KindTag::Open));
        if in_input && !grouped {
            self.failed_delimiters.insert(key, (start, start + used));
        }
    }

    /// True when `count` required arguments follow the macro name. Pandoc
    /// reads a macro without them as an unknown command. An argument is a
    /// group or one token after blank space; a `}` or the end of the input
    /// is none.
    pub(in super::super) fn arguments_ahead(&mut self, count: usize) -> bool {
        if plain_scans() {
            return self.count_arguments(count).0;
        }
        let in_input = self.pending.is_empty() && self.skips.is_empty();
        let start = self.raw_position();
        if in_input
            && let Some((from, to, found)) = self.failed_arguments
            && from < start
            && start < to
            && found < count
        {
            return false;
        }
        let (ahead, found, examined) = self.count_arguments(count);
        // Without a group in the range, a search from a later position in
        // it sees a part of the same tokens, so it finds fewer arguments.
        let grouped = self
            .tokens
            .get(start..start + examined)
            .is_none_or(|range| range.iter().any(|tok| tok.tag() == KindTag::Open));
        if !ahead && in_input && !grouped {
            self.failed_arguments = Some((start, start + examined, found));
        }
        ahead
    }

    /// The plain search of `arguments_ahead`: whether `count` arguments
    /// follow, the arguments found, and the number of tokens examined.
    fn count_arguments(&self, count: usize) -> (bool, usize, usize) {
        let examined = std::cell::Cell::new(1usize);
        let mut tokens = self
            .scan()
            .skip(1)
            .inspect(|_| examined.set(examined.get() + 1));
        let mut found = 0usize;
        while found < count {
            let Some(tok) = tokens.next() else {
                return (false, found, examined.get());
            };
            match tok.literal_kind() {
                Kind::Space | Kind::Newline | Kind::Comment | Kind::Par => {}
                Kind::Close => return (false, found, examined.get()),
                Kind::Dollar if self.math_mode == Some(true) => {
                    return (false, found, examined.get());
                }
                Kind::Open => {
                    let mut nesting = 1usize;
                    while nesting > 0 {
                        match tokens.next().map(Tok::literal_kind) {
                            None => return (false, found, examined.get()),
                            Some(Kind::Open) => nesting += 1,
                            Some(Kind::Close) => nesting -= 1,
                            Some(_) => {}
                        }
                    }
                    found += 1;
                }
                Kind::Letters => {
                    if tok.tag() == KindTag::TextRun {
                        found += tok.span.len() - (tok.raw_payload() as usize - 1);
                    } else {
                        found += self.tok_text(tok).chars().count();
                    }
                }
                _ => found += 1,
            }
        }
        (true, found, examined.get())
    }

    /// The arguments of a macro use. The option of an environment must
    /// follow its name directly; the option of a command can follow spaces.
    pub(super) fn macro_arguments(
        &mut self,
        count: usize,
        default: Option<Vec<Tok>>,
        option_after_spaces: bool,
    ) -> R<Vec<Vec<Tok>>> {
        let mut arguments = Vec::new();
        if let Some(default) = default {
            let gap = self.bracket_gap().is_some_and(|(skip, _)| skip > 0);
            let option = if gap && !option_after_spaces {
                None
            } else {
                self.bracket_tokens_on_line()
            };
            arguments.push(option.unwrap_or(default));
        }
        while arguments.len() < count {
            self.skip_blank();
            let Some(argument) = self.argument_tokens() else {
                break;
            };
            arguments.push(argument);
        }
        Ok(arguments)
    }
}
