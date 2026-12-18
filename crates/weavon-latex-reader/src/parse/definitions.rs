use super::*;
use weavon_core::shared::{IntoText, text_from};

/// Macros handled directly by the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> LaTeX reader whose template
/// definitions must not be expanded.
pub(super) fn is_ignored_macro_def(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "pandocbounded" | "pandocfootnotemark" | "pandocfootnotetext"
    )
}

impl<'a, 'c> Cold<'_, 'a, 'c> {
    /// `\newcommand` and the other macro definitions.
    pub(super) fn definition(&mut self, command: &str, origin: Origin) -> R<()> {
        self.commit_body();
        self.skip_word_spaces();
        if command == "global" {
            return self.global_prefix(origin);
        }
        let global = std::mem::take(&mut self.global) || matches!(command, "gdef" | "xdef");
        if let Some(definition) = xparse::definition_kind(command) {
            return self.document_definition(definition, origin);
        }
        let level = self.group_level;
        self.star();
        match command {
            "let" => self.let_definition(level, global)?,
            _ if is_def_word(command) => self.def_definition(command, level, global)?,
            "newenvironment" | "renewenvironment" | "provideenvironment" => {
                self.environment_definition(command, level, global)?;
            }
            _ => self.command_definition(command, origin, level, global)?,
        }
        Ok(())
    }

    fn global_prefix(&mut self, origin: Origin) -> R<()> {
        // Pandoc accepts only a `\def` or a `\let` form after `\global`.
        // Native mode also reads the other prefixes of TeX, and ignores
        // `\global` before a command that it does not change.
        if self.native_features {
            while self.peek_raw().is_some_and(|tok| {
                matches!(
                    self.tok_word(tok),
                    Some("global" | "long" | "outer" | "protected")
                )
            }) {
                self.bump();
                self.skip_word_spaces();
            }
        }
        let next_word = self
            .peek_raw()
            .and_then(|tok| self.tok_word(tok))
            .map(str::to_owned);
        match next_word {
            Some(word) if is_def_word(&word) || word == "let" => {
                let tok = self.bump();
                let origin = tok.map_or(origin, |tok| self.tok_origin(&tok));
                self.as_ref().check_argument_slow(&word, 0)?;
                self.global = true;
                self.definition(&word, origin)
            }
            Some(word) if self.flag_assignment(&word).is_some() => {
                self.global = true;
                Ok(())
            }
            _ if self.native_features => Ok(()),
            _ => match self.peek_raw() {
                Some(tok) if tok.depth > 0 => Err(self.error_at_origin(
                    origin,
                    &weavon_ast::join_text!(
                        "unexpected ",
                        self.diagnostic_spelling(tok, self.scan().nth(1))
                    ),
                )),
                Some(_) => Err(self.unexpected_word()),
                None => self.ends_inside("unexpected end of input"),
            },
        }
    }

    fn let_definition(&mut self, level: u32, global: bool) -> R<()> {
        let name = self.defined_name()?;
        self.skip_blank();
        if matches!(self.peek_raw().map(|t| t.kind()), Some(Kind::Other('='))) {
            self.bump();
            self.skip_blank();
        }
        let Some(mut target) = self.bump() else {
            return self.ends_inside("unexpected end of input");
        };
        if target.tag() == KindTag::Word {
            self.skip_word_spaces();
        }
        if self.field.is_some() {
            return Ok(());
        }
        let existing = match target.kind() {
            Kind::Word => self
                .tok_word(&target)
                .and_then(|word| self.macros.get(word))
                .cloned(),
            Kind::Symbol(c) => {
                let mut buf = [0u8; 4];
                self.macros.get(c.encode_utf8(&mut buf)).cloned()
            }
            _ => None,
        };
        let definition = existing.unwrap_or_else(|| {
            target.frozen = true;
            Macro {
                parameters: 0,
                default: None,
                signature: None,
                body: vec![target].into(),
                delimiters: None,
                from_package: self.package_end.is_some(),
            }
        });
        if !is_ignored_macro_def(&name) {
            self.macros.define(name, definition, level, global);
        }
        Ok(())
    }

    fn def_definition(&mut self, command: &str, level: u32, global: bool) -> R<()> {
        let name = self.defined_name()?;
        while self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Space)
        {
            self.bump();
        }
        let mut parameters = 0;
        let mut delimiters: Option<Vec<Vec<Tok>>> = None;
        let mut unbraced_body = None;
        while let Some(&tok) = self.peek_raw() {
            match tok.kind() {
                Kind::Open => break,
                // TeX reads on, so native mode does too.
                Kind::Space | Kind::Newline | Kind::Par | Kind::Comment if self.native_features => {
                }
                Kind::Newline | Kind::Par | Kind::Comment => return Err(self.unexpected_word()),
                Kind::Space => {
                    if self.field.is_none() {
                        return Err(self.error_at(&tok, "unexpected  "));
                    }
                }
                Kind::Word | Kind::Symbol(_) => {
                    if self.field.is_none() {
                        self.bump();
                        unbraced_body = Some(vec![tok]);
                        break;
                    }
                }
                Kind::Param(n) => {
                    parameters = usize::from(n).max(parameters);
                    if self.field.is_none() {
                        delimiters
                            .get_or_insert_with(|| vec![Vec::new()])
                            .push(Vec::new());
                    }
                }
                _ => {
                    if self.field.is_none() {
                        let parts = delimiters.get_or_insert_with(|| vec![Vec::new()]);
                        if let Some(part) = parts.last_mut() {
                            part.push(tok);
                        }
                    }
                }
            }
            self.bump();
        }
        let mut body = match unbraced_body {
            Some(body) => body,
            None => self.definition_argument()?,
        };
        if self.field.is_some() {
            return Ok(());
        }
        if matches!(command, "edef" | "xdef") {
            body = self.expand_tokens(body)?;
        }
        // Delimiters of characters and words only; others keep the
        // rule of undelimited parameters.
        let delimiters = delimiters.and_then(|delimiters| {
            let delimited = delimiters.iter().flatten().next().is_some()
                && delimiters
                    .iter()
                    .flatten()
                    .all(|tok| matches!(tok.kind(), Kind::Other(_) | Kind::Letters));
            delimited.then(|| {
                self.next_delimiter_id += 1;
                let chunks = delimiters
                    .into_iter()
                    .map(|tokens| Delimiter::new(tokens, |tok| self.tok_text(tok).into_text()))
                    .collect();
                Arc::new(Delimiters {
                    id: self.next_delimiter_id,
                    chunks,
                })
            })
        });
        if !name.is_empty() && !is_ignored_macro_def(&name) {
            let from_package = self.package_end.is_some();
            self.macros.define(
                name,
                Macro {
                    parameters,
                    default: None,
                    signature: None,
                    body: body.into(),
                    delimiters,
                    from_package,
                },
                level,
                global,
            );
        }
        Ok(())
    }

    fn environment_definition(&mut self, command: &str, level: u32, global: bool) -> R<()> {
        let name = self.defined_environment_name()?;
        let (parameters, default) = self.parameter_specification();
        let begin = self.definition_argument()?;
        let end = self.definition_argument()?;
        if self.field.is_some() {
            return Ok(());
        }
        if command != "renewenvironment" && self.environments.contains_key(&name) {
            return Ok(());
        }
        self.environments.define(
            name,
            EnvironmentMacro {
                parameters,
                default,
                signature: None,
                begin,
                end,
            },
            level,
            global,
        );
        Ok(())
    }

    fn command_definition(
        &mut self,
        command: &str,
        origin: Origin,
        level: u32,
        global: bool,
    ) -> R<()> {
        let name = self.defined_name()?;
        let (parameters, default) = self.parameter_specification();
        let mut body = self.definition_argument()?;
        if self.field.is_some() {
            return Ok(());
        }
        if command == "DeclareMathOperator" {
            let op = self.tokens_text(&body);
            body = tokenize_into_arena(
                &format!("\\mathop{{\\mathrm{{{op}}}}}"),
                &mut self.pool,
                false,
            )?;
        }
        let exists = self.macros.contains_key(&name);
        if exists && command == "newcommand" {
            let mut msg = Text::with_capacity(1 + name.len());
            msg.push('\\');
            msg.push_str(&name);
            let pos = self.origin_pos(origin);
            self.context
                .report(LogMessage::MacroAlreadyDefined(msg, pos));
            return Ok(());
        }
        if exists && command == "providecommand" {
            return Ok(());
        }
        if !is_ignored_macro_def(&name) {
            let from_package = self.package_end.is_some();
            self.macros.define(
                name,
                Macro {
                    parameters,
                    default,
                    signature: None,
                    body: body.into(),
                    delimiters: None,
                    from_package,
                },
                level,
                global,
            );
        }
        if self.pending.is_empty()
            && weavon_ast::is_name!(command, "newcommand" | "renewcommand" | "providecommand")
        {
            self.after_newcommand_at = Some(self.position);
        }
        Ok(())
    }

    pub(super) fn consume_field_definition(&mut self, name: &str) -> R<()> {
        if let Some(tok) = self.bump() {
            let origin = self.tok_origin(&tok);
            self.definition(name, origin)?;
        }
        Ok(())
    }

    /// The name of the macro in `\newcommand{\name}` or `\def\name`.
    pub(super) fn defined_name(&mut self) -> R<Text> {
        self.skip_spaces();
        if let Some(&tok) = self.peek_raw() {
            match tok.kind() {
                Kind::Word => {
                    self.bump();
                    return Ok(text_from(self.tok_word(&tok).unwrap_or_default()));
                }
                Kind::Symbol(c) => {
                    self.bump();
                    let mut text = Text::default();
                    text.push(c);
                    return Ok(text);
                }
                _ => {}
            }
        }
        let tokens = self.closed_argument()?;
        Ok(tokens
            .iter()
            .find_map(|tok| match tok.kind() {
                Kind::Word => self.tok_word(tok).map(Text::new),
                Kind::Symbol(c) => {
                    let mut text = Text::default();
                    text.push(c);
                    Some(text)
                }
                _ => None,
            })
            .unwrap_or_default())
    }

    /// The name of the environment in `\newenvironment{name}`.
    pub(super) fn defined_environment_name(&mut self) -> R<Text> {
        let tokens = self.closed_argument()?;
        Ok(text_from(self.tokens_text(&tokens).trim()))
    }

    /// `[n][default]` of a definition.
    fn parameter_specification(&mut self) -> (usize, Option<Vec<Tok>>) {
        self.skip_spaces();
        let count = self
            .closed_bracket_tokens()
            .and_then(|tokens| parameter_count(self.tokens_text(&tokens).trim()))
            .unwrap_or(0);
        self.skip_spaces();
        let default = self.closed_bracket_tokens();
        (count, default)
    }

    /// The tokens of a `[...]` option. Pandoc reads a `[` that no `]` ends
    /// as one token, not as an option.
    fn closed_bracket_tokens(&mut self) -> Option<Vec<Tok>> {
        let (gap, _) = self.bracket_gap()?;
        self.option_end_ahead(gap)?;
        self.bracket_tokens()
    }

    pub(super) fn store_file_contents(&mut self) {
        let Some(tok) = self.bump() else {
            return;
        };
        if tok.tag() != KindTag::Verbatim {
            return;
        }
        let body = self.tok_text(&tok);
        let (header, contents) = body.split_once('\n').unwrap_or((body, ""));
        let header = header.trim();
        let header = header
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .map_or(header, |(_, rest)| rest.trim_start());
        if let Some(path) = header
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            let path: Text = path.into_text();
            let contents: Text = contents.into_text();
            self.file_contents.insert(path, contents);
        }
    }

    pub(super) fn char_code(&mut self) {
        let Some(tok) = self.peek_raw() else {
            return;
        };
        if tok.kind() == Kind::Letters {
            let text = self.tok_text(tok);
            let word = if tok.tag() == KindTag::TextRun {
                text.split(' ').next().unwrap_or(text)
            } else {
                text
            };
            if word.bytes().all(|b| b.is_ascii_digit()) {
                self.bump();
            }
        }
    }
}

pub(super) fn key_value_options(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut depth = 0usize;
    let mut escaped = false;
    text.split(move |ch| {
        let separator = !escaped && depth == 0 && ch == ',';
        if !escaped {
            match ch {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        escaped = !escaped && ch == '\\';
        separator
    })
    .map(str::trim)
    .filter(|option| !option.is_empty())
    .map(|option| {
        let (key, value) = option.split_once('=').unwrap_or((option, ""));
        let value = value.trim();
        (
            key.trim(),
            value
                .strip_prefix('{')
                .and_then(|value| value.strip_suffix('}'))
                .unwrap_or(value),
        )
    })
}

/// A dimension of `\includegraphics`: a fraction of the text width is a percentage.
pub(super) fn dimension(value: &str) -> Text {
    let plain_number = |number: &str| {
        let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
        !whole.is_empty()
            && !fraction.is_empty()
            && whole
                .chars()
                .chain(fraction.chars())
                .all(|c| c.is_ascii_digit())
    };
    for unit in ["\\textwidth", "\\linewidth", "\\textheight"] {
        if let Some(fraction) = value
            .strip_suffix(unit)
            .map(str::trim)
            .filter(|number| plain_number(number))
            .and_then(|number| number.parse::<f64>().ok())
        {
            let percent = fraction * 100.0;
            let mut out = Text::default();
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{}%", trim_number(percent)));
            return out;
        }
    }
    text_from(value)
}

/// The date `YYYY-MM-DD` of a time in seconds since 1970.
pub(super) fn iso_date(seconds: i64) -> Text {
    let days = seconds.div_euclid(86_400);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let mut out = Text::default();
    let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{year:04}-{month:02}-{day:02}"));
    out
}

#[inline]
pub(crate) fn is_definition(name: &str) -> bool {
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
    weavon_ast::is_name!(
        name,
        "newcommand"
            | "renewcommand"
            | "providecommand"
            | "DeclareRobustCommand"
            | "def"
            | "gdef"
            | "edef"
            | "xdef"
            | "global"
            | "let"
            | "newenvironment"
            | "renewenvironment"
            | "DeclareMathOperator"
    ) || xparse::definition_kind(name).is_some()
}

/// The TeX primitives that define a macro with a parameter text.
pub(super) fn is_def_word(name: &str) -> bool {
    weavon_ast::is_name!(name, "def" | "gdef" | "edef" | "xdef")
}

impl<'a, 'c> ColdRef<'_, 'a, 'c> {
    pub(super) fn field_definition_name(&self) -> Option<Text> {
        if self.field.is_some()
            && let Some(name) = self.peek_raw().and_then(|tok| self.tok_word(tok))
            && is_definition(name)
        {
            return Some(text_from(name));
        }
        None
    }

    pub(super) fn is_active_definition(&self, name: &str) -> bool {
        self.extensions.contains(Extension::LatexMacros)
            && (is_definition(name) || name == "provideenvironment")
    }
}
