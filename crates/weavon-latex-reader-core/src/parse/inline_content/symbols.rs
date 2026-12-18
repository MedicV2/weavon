use super::*;
use weavon_core::shared::text_from;

pub fn letter_symbol(name: &str) -> Option<&'static str> {
    let bytes = name.as_bytes();
    let &b0 = bytes.first()?;
    if b0 == b't' && bytes.len() < 8 {
        return None;
    }
    if !matches!(
        b0,
        b'a' | b'A'
            | b'b'
            | b'c'
            | b'd'
            | b'e'
            | b'f'
            | b'g'
            | b'h'
            | b'i'
            | b'j'
            | b'l'
            | b'L'
            | b'o'
            | b'O'
            | b'p'
            | b'P'
            | b's'
            | b'S'
            | b't'
    ) {
        return None;
    }
    Some(weavon_ast::match_name! { name,
        "ss" => "\u{df}",
        "o" => "\u{f8}",
        "O" => "\u{d8}",
        "ae" => "\u{e6}",
        "AE" => "\u{c6}",
        "oe" => "\u{153}",
        "OE" => "\u{152}",
        "aa" => "\u{e5}",
        "AA" => "\u{c5}",
        "l" => "\u{142}",
        "L" => "\u{141}",
        "i" => "\u{131}",
        "j" => "\u{237}",
        "textbackslash" => "\\",
        "copyright" | "textcopyright" => "\u{a9}",
        "textregistered" => "®",
        "textdegree" => "°",
        "textasciitilde" => "~",
        "textasciicircum" => "^",
        "textless" => "<",
        "textgreater" => ">",
        "textquoteleft" => "‘",
        "textquoteright" => "’",
        "textquotedblleft" => "“",
        "textquotedblright" => "”",
        "guillemotleft" => "«",
        "guillemotright" => "»",
        "S" => "§",
        "P" => "¶",
        "pounds" => "£",
        "euro" => "€",
        "hyp" => "-",
        "bshyp" => "\\\u{00ad}",
        "fshyp" => "/\u{00ad}",
        "dothyp" => ".\u{00ad}",
        "colonhyp" => ":\u{00ad}",
        "textbullet" => "•",
        "bar" => "|",
        "slash" => "/",
        "sep" => ",",
        _ => return None,
    })
}

impl<'a, 'c> Parser<'a, 'c> {
    #[inline]
    pub(super) fn punctuation(&mut self, c: char, out: &mut Inlines, until: Until) -> R<()> {
        if self.code_text > 0 {
            out.push_char(c);
            return Ok(());
        }
        let next_is = |parser: &Self, wanted: char| {
            parser
                .peek_raw()
                .is_some_and(|tok| tok.kind() == Kind::Other(wanted))
        };
        match c {
            '-' if next_is(self, '-') => {
                self.bump();
                if next_is(self, '-') {
                    self.bump();
                    out.push_str("\u{2014}");
                } else {
                    out.push_str("\u{2013}");
                }
            }
            '`' if self.extensions.contains(Extension::Smart) => {
                let kind = if next_is(self, '`') {
                    self.bump();
                    QuoteType::DoubleQuote
                } else {
                    QuoteType::SingleQuote
                };
                let mut inner = self.nested(|parser| parser.inlines(Until::Quote(kind)))?;
                if next_is(self, '\'') {
                    self.bump();
                    if kind == QuoteType::DoubleQuote {
                        self.bump();
                    }
                    let exact = self.finish_inlines(inner);
                    out.push(Inline::Quoted(kind, exact));
                } else {
                    out.push_str(if kind == QuoteType::DoubleQuote {
                        "\u{201c}"
                    } else {
                        "\u{2018}"
                    });
                    out.append_from(&mut inner);
                    self.recycle_inlines(inner);
                }
            }
            '\'' if next_is(self, '\'') && !matches!(until, Until::Quote(_)) => {
                self.bump();
                out.push_str("\u{201d}");
            }
            '\'' => out.push_str("\u{2019}"),
            c => out.push_char(c),
        }
        Ok(())
    }

    pub(super) fn symbol(&mut self, c: char, out: &mut Inlines) -> R<()> {
        if !matches!(c, ' ' | '\n' | '\t') {
            self.skip_overlay(false);
        }
        match c {
            '%' | '&' | '$' | '#' | '_' | '{' | '}' => out.push_char(c),
            ',' => out.push_str("\u{2006}"),
            '-' => out.push_str("\u{ad}"),
            ' ' | '\n' | '\t' => {
                out.push_str(NBSP);
                while self
                    .peek_raw()
                    .is_some_and(|tok| matches!(tok.tag(), KindTag::Space | KindTag::Newline))
                {
                    self.bump();
                }
                self.skip_overlay(false);
            }
            '\\' => {
                self.skip_spaces();
                if self.peek_raw().is_some_and(|tok| {
                    tok.tag() == KindTag::Par
                        && self.tok_text(tok).bytes().filter(|&b| b == b'\n').count() > 1
                }) {
                    self.bump();
                    self.skip_spaces();
                } else {
                    self.bracket_tokens();
                }
                out.push(Inline::LineBreak);
            }
            '(' => {
                let text = self.math_until(|kind| kind == Kind::Symbol(')'))?;
                out.push(Inline::Math(MathType::InlineMath, text));
            }
            '[' => {
                let text = self.math_until(|kind| kind == Kind::Symbol(']'))?;
                out.push(Inline::Math(MathType::DisplayMath, text));
            }
            '^' | '~'
                if self.code_text > 0
                    && self
                        .peek_raw()
                        .is_some_and(|tok| tok.tag() == KindTag::Close) =>
            {
                out.push_char(c);
            }
            '\'' | '`' | '^' | '"' | '~' | '=' | '.' => self.accent(c, out)?,
            _ => {}
        }
        Ok(())
    }

    pub(super) fn dollar_math(&mut self, out: &mut Inlines) -> R<()> {
        if self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Dollar)
        {
            if self.field.is_none()
                && self.macros.is_empty()
                && !self.scan().skip(1).any(|tok| tok.tag() == KindTag::Dollar)
            {
                self.bump();
                out.push(Inline::Math(MathType::InlineMath, Text::default()));
                return Ok(());
            }
            self.bump();
            let text = self.math_until(|kind| kind == Kind::Dollar)?;
            if !self
                .peek_raw()
                .is_some_and(|tok| tok.tag() == KindTag::Dollar)
            {
                return Err(self.unexpected());
            }
            self.bump();
            out.push(Inline::Math(MathType::DisplayMath, text));
        } else {
            let text = self.math_until(|kind| kind == Kind::Dollar)?;
            out.push(Inline::Math(MathType::InlineMath, text));
        }
        Ok(())
    }

    /// The source text up to a closing token, which it consumes.
    fn math_until(&mut self, closes: impl Fn(Kind) -> bool) -> R<Text> {
        let previous = self.math_mode.replace(true);
        let result = self.math_tokens_until(closes);
        self.math_mode = previous;
        result
    }

    fn math_tokens_until(&mut self, closes: impl Fn(Kind) -> bool) -> R<Text> {
        let mut text = Text::default();
        let mut previous_word = false;
        let mut escaped_space_end = 0;
        let mut groups = 0usize;
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            self.expand()?;
            let Some(tok) = self.bump() else {
                if self.field.is_some() {
                    return Err(self.unexpected());
                }
                self.ends_inside("unexpected end of input")?;
                break;
            };
            if groups == 0 && closes(tok.kind()) {
                break;
            }
            match tok.kind() {
                Kind::Open => groups += 1,
                Kind::Close => groups = groups.saturating_sub(1),
                _ => {}
            }
            if previous_word && tok.kind() == Kind::Letters {
                text.push(' ');
            }
            previous_word = tok.depth > 0 && tok.tag() == KindTag::Word;
            text.push_str(self.tok_text(&tok));
            if matches!(tok.kind(), Kind::Symbol(' ' | '\n' | '\t')) {
                escaped_space_end = text.len();
            }
        }
        text.truncate(text.trim_end().len().max(escaped_space_end));
        Ok(text_from(text.trim_start()))
    }

    pub fn accent(&mut self, accent: char, out: &mut Inlines) -> R<()> {
        self.commit_body();
        let combining = match accent {
            '\'' => '\u{301}',
            '`' => '\u{300}',
            '^' => '\u{302}',
            '"' => '\u{308}',
            '~' => '\u{303}',
            '=' => '\u{304}',
            '.' => '\u{307}',
            'c' => '\u{327}',
            'v' => '\u{30c}',
            'u' => '\u{306}',
            'H' => '\u{30b}',
            'r' => '\u{30a}',
            'k' => '\u{328}',
            'd' => '\u{323}',
            't' => '\u{361}',
            _ => '\u{331}',
        };
        self.skip_spaces();
        self.expand()?;
        let grouped = self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Open);
        let tokens = self.argument_tokens().unwrap_or_default();
        let tokens = (self.cold.expand_tokens)(self, tokens)?;
        let ends = match_groups(&tokens);
        let mut from = 0;
        let mut to = tokens.len();
        while to > from && ends.get(&from) == Some(&(to - 1)) {
            from += 1;
            to -= 1;
        }
        let tokens: Vec<_> = tokens.into_iter().skip(from).take(to - from).collect();
        if grouped
            && tokens
                .first()
                .is_some_and(|tok| tok.tag() == KindTag::Space)
            && !tokens.iter().all(|tok| {
                matches!(
                    tok.tag(),
                    KindTag::Space | KindTag::Newline | KindTag::Comment
                )
            })
        {
            out.append(Inlines(self.inlines_of(tokens)?));
            return Ok(());
        }
        let markup = |tok: &Tok| {
            matches!(
                tok.kind(),
                Kind::Word | Kind::Symbol(_) | Kind::Open | Kind::Tilde
            )
        };
        if grouped && tokens.len() > 1 && tokens.iter().any(markup) {
            // The argument is read as inlines, and the accent
            // goes on the first character of a leading `Str` only.
            let mut inlines = self.inlines_of(tokens)?;
            if let Some(Inline::Str(text)) = inlines.first_mut() {
                let mut chars = text.chars();
                if let Some(base) = chars.next() {
                    let mut combined = Text::default();
                    combined.push(base);
                    combined.push(combining);
                    let mut accented = Text::new(nfc(&combined));
                    accented.push_str(chars.as_str());
                    *text = accented;
                }
            }
            out.append(Inlines(inlines));
            return Ok(());
        }
        let text = match tokens.as_slice() {
            [tok] if tok.tag() == KindTag::Word => {
                let word = self.tok_word_cow(tok).unwrap_or_default();
                if !grouped {
                    self.skip_word_spaces();
                }
                letter_symbol(&word).map_or_else(|| self.tokens_text(&tokens), Text::from)
            }
            _ => self.tokens_text(&tokens),
        };
        let mut chars = text.chars();
        let Some(base) = chars
            .next()
            .filter(|_| !(grouped && text.trim().is_empty()))
        else {
            // Pandoc gives the character of a symbol accent, and the
            // combining mark of the other accents.
            if grouped || self.field.is_some() {
                match accent {
                    '~' | '\'' | '`' | '^' => out.push_char(accent),
                    _ => out.push_char(combining),
                }
            }
            return Ok(());
        };
        out.push_str(&nfc(&weavon_ast::join_text!(base, combining)));
        out.push_str(chars.as_str());
        Ok(())
    }
}
