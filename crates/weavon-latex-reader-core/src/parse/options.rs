//! The `[...]` options of commands: where an option ends, its tokens and
//! its inlines.

use super::*;
use weavon_ast::slicing::SliceExt as _;

impl<'a, 'c> Parser<'a, 'c> {
    /// Skips the spaces, comments and line ends before a `[`: Pandoc
    /// reads an optional argument after them. Consumes nothing when no `[`
    /// follows.
    fn skip_to_bracket(&mut self) {
        if let Some((skip, _)) = self.bracket_gap() {
            for _ in 0..skip {
                self.bump();
            }
        }
    }

    /// The number of tokens before the `[` of an optional argument, and
    /// true when a line end is among them.
    pub fn bracket_gap(&self) -> Option<(usize, bool)> {
        let first = self.peek_raw()?;
        match first.kind() {
            Kind::Other('[') => {
                self.scanned.set(self.scanned.get() + 1);
                return Some((0, false));
            }
            Kind::Space | Kind::Newline | Kind::Comment => {}
            _ => {
                self.scanned.set(self.scanned.get() + 1);
                return None;
            }
        }
        let mut tokens = self.scan().peekable();
        let gap = skip_option_gap(&mut tokens, usize::MAX);
        tokens
            .next()
            .filter(|tok| tok.kind() == Kind::Other('['))
            .map(|_| gap)
    }

    /// The `[...]` argument of `\caption` and of a macro: Pandoc reads it
    /// after spaces, but not after a line end.
    pub fn bracket_tokens_on_line(&mut self) -> Option<Vec<Tok>> {
        if self.bracket_gap().is_some_and(|(_, line_end)| line_end) {
            return None;
        }
        self.bracket_tokens()
    }

    /// Skips each `[...]` argument that follows, as Pandoc does after a
    /// footnote, a section, a table and most environments.
    pub fn skip_options(&mut self) -> R<()> {
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            if !self.skip_bracket_tokens() {
                return Ok(());
            }
        }
    }

    /// Consumes a `[...]` optional argument without allocating a `Vec<Tok>`.
    pub fn skip_bracket_tokens(&mut self) -> bool {
        self.take_option(|_| {}).is_some()
    }

    /// The tokens of a `[...]` argument without its brackets.
    pub fn bracket_tokens(&mut self) -> Option<Vec<Tok>> {
        let inner_brackets = self.open_option(&mut |_| {})?;
        let mut tokens = Vec::new();
        self.option_text(inner_brackets, &mut |tok| tokens.push(tok));
        if inner_brackets.is_some() {
            self.bump();
        }
        Some(tokens)
    }

    /// Consumes the spaces and the `[...]` option that come next, gives each
    /// token of the option, with its brackets, to `keep`, and tells if a `]`
    /// ends it. As Pandoc reads the option of a known command, an option that
    /// no `]` ends takes the rest of the input. `None` when no `[` comes next.
    pub fn take_option(&mut self, mut keep: impl FnMut(Tok)) -> Option<bool> {
        let inner_brackets = self.open_option(&mut keep)?;
        self.option_text(inner_brackets, &mut keep);
        let closed = inner_brackets.is_some();
        if closed && let Some(close) = self.bump() {
            keep(close);
        }
        Some(closed)
    }

    /// Consumes the spaces and the `[` of the option that comes next, and
    /// gives the `[` to `keep`. The inner value is the number of `]` in the
    /// text of the option, or `None` when no `]` ends the option. `None`
    /// when no `[` comes next.
    fn open_option(&mut self, keep: &mut impl FnMut(Tok)) -> Option<Option<usize>> {
        let (gap, _) = self.bracket_gap()?;
        let inner_brackets = self.option_end_ahead(gap).map(|end| {
            self.scan()
                .skip(gap + 1)
                .take(end)
                .filter(|tok| tok.kind() == Kind::Other(']'))
                .count()
        });
        for _ in 0..gap {
            self.bump();
        }
        if let Some(open) = self.bump() {
            keep(open);
        }
        Some(inner_brackets)
    }

    /// Consumes the text of an option up to the `]` that ends it, and gives
    /// each token to `keep`.
    fn option_text(&mut self, mut inner_brackets: Option<usize>, keep: &mut impl FnMut(Tok)) {
        loop {
            if self
                .peek_raw()
                .is_some_and(|tok| tok.kind() == Kind::Other(']'))
            {
                match &mut inner_brackets {
                    Some(0) => return,
                    Some(left) => *left -= 1,
                    None => {}
                }
            }
            let Some(tok) = self.bump() else {
                return;
            };
            keep(tok);
        }
    }

    /// The `option_end` of the tokens after the `[` that is `offset` tokens
    /// ahead. The input tokens use a table, so that a run of unclosed
    /// options is linear. After a macro expansion, the option can end at most
    /// `MAX_OPTION_TOKENS` tokens past the expansion.
    pub fn option_end_ahead(&self, offset: usize) -> Option<usize> {
        let tokens = self.scan().skip(offset + 1);
        if plain_scans() {
            return option_end(tokens);
        }
        if !self.pending.is_empty() {
            return option_end(tokens.take(self.pending.len() + MAX_OPTION_TOKENS));
        }
        if let Ok(end) = first_option_end(tokens.take(MAX_OPTION_TOKENS)) {
            return Some(end);
        }
        let start = self.raw_position() + offset + 1;
        let ends = self.option_ends.get_or_init(|| option_ends(&self.tokens));
        let end = *ends.get(start)?;
        (end != u32::MAX).then(|| end as usize - start)
    }

    /// The inlines of a `[...]` option, as Pandoc reads most options. Only
    /// `{` and `}` nest in the option. Its text is a paragraph that ends at a
    /// token that starts no inline, such as a `}` or a blank line. The raw
    /// text holds the option as this parse reads it, with its macros
    /// expanded. The option is not a group, so a definition in it stays
    /// after it.
    pub fn bracket_inlines(&mut self) -> R<Option<Vec<Inline>>> {
        let Some(inner_brackets) = self.open_option(&mut |_| {}) else {
            return Ok(None);
        };
        let tokens = self.unrecorded(|parser| {
            let mut tokens = Vec::new();
            parser.option_text(inner_brackets, &mut |tok| tokens.push(tok));
            tokens
        });
        let inlines = self.with_tokens(tokens, |parser| {
            let inlines = parser.inlines(Until::Paragraph)?;
            while parser.bump().is_some() {}
            Ok(inlines)
        })?;
        if inner_brackets.is_some() {
            self.bump();
        }
        Ok(Some(self.finish_inlines_trimmed(inlines)))
    }

    /// The inlines of a `[...]` option up to the first `]` outside a group,
    /// as Pandoc reads the short title of a caption and the unit option of
    /// `\SI`.
    pub fn inlines_until_bracket(&mut self, trim: bool) -> R<Option<Vec<Inline>>> {
        self.skip_to_bracket();
        if !self
            .peek_raw()
            .is_some_and(|tok| tok.kind() == Kind::Other('['))
        {
            return Ok(None);
        }
        self.bump();
        let inlines = self.nested(|parser| parser.inlines(Until::Bracket))?;
        if self
            .peek_raw()
            .is_some_and(|tok| tok.kind() == Kind::Other(']'))
        {
            self.bump();
        }
        Ok(Some(if trim {
            self.finish_inlines_trimmed(inlines)
        } else {
            self.finish_inlines(inlines)
        }))
    }
}

/// The index of the `]` that ends an option whose text starts with
/// `tokens`, or `None` when no `]` ends it. As in Pandoc, only `{` and `}`
/// nest in an option, and a `{` that no `}` closes is plain text.
pub fn option_end<'t>(tokens: impl Iterator<Item = &'t Tok> + Clone) -> Option<usize> {
    match first_option_end(tokens.clone()) {
        Ok(end) => return Some(end),
        Err(0) => return None,
        Err(_) => {}
    }
    let mut open = Vec::new();
    for (index, tok) in tokens.clone().enumerate() {
        match tok.literal_kind() {
            Kind::Open => open.push(index),
            Kind::Close => {
                open.pop();
            }
            _ => {}
        }
    }
    let mut unclosed = open.into_iter().peekable();
    let mut depth = 0usize;
    for (index, tok) in tokens.enumerate() {
        match tok.literal_kind() {
            Kind::Open if unclosed.next_if_eq(&index).is_none() => depth += 1,
            Kind::Close => depth = depth.saturating_sub(1),
            Kind::Other(']') if depth == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

/// The index of the first `]` outside `{}`, or the number of `{` that are
/// open at the end of `tokens`.
fn first_option_end<'t>(tokens: impl Iterator<Item = &'t Tok>) -> Result<usize, usize> {
    let mut depth = 0usize;
    for (index, tok) in tokens.enumerate() {
        match tok.literal_kind() {
            Kind::Open => depth += 1,
            Kind::Close => depth = depth.saturating_sub(1),
            Kind::Other(']') if depth == 0 => return Ok(index),
            _ => {}
        }
    }
    Err(depth)
}

/// The `option_end` of the text that starts at each token, as an index of
/// `tokens`, or `u32::MAX` when no `]` ends that option. Two passes.
fn option_ends(tokens: &[Tok]) -> Vec<u32> {
    let mut ends = vec![u32::MAX; tokens.len()];
    let mut open = Vec::new();
    for (index, tok) in tokens.iter().enumerate() {
        match tok.literal_kind() {
            Kind::Open => open.push(index),
            Kind::Close => {
                if let Some(start) = open.pop() {
                    *ends.at_mut(start) = index as u32;
                }
            }
            _ => {}
        }
    }
    for index in (0..tokens.len()).rev() {
        let close = ends.copy_at(index);
        let next = match tokens[index].literal_kind() {
            Kind::Other(']') => {
                ends[index] = index as u32;
                continue;
            }
            Kind::Open if close != u32::MAX => close as usize + 1,
            _ => index + 1,
        };
        ends[index] = ends.get(next).copied().unwrap_or(u32::MAX);
    }
    ends
}
