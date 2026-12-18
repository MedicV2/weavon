use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'c> Cold<'_, 'a, 'c> {
    pub(super) fn measurement(&mut self, name: &str, out: &mut Inlines) -> R<()> {
        let options = self
            .bracket_tokens()
            .map_or_else(Text::default, |tokens| self.tokens_text(&tokens));
        let per_symbol = weavon_ast::is_name!(name, "si" | "unit" | "SIlist" | "qtylist")
            && key_value_options(&options)
                .any(|(key, value)| key == "per-mode" && value == "symbol");
        if name == "ang" {
            let angle = self.argument_text()?;
            for (part, suffix) in angle.split(';').zip(["°", "′", "″"]) {
                let part = part.trim().trim_start_matches('+');
                if !part.is_empty() {
                    out.push_str(part);
                    out.push_str(suffix);
                }
            }
            return Ok(());
        }
        let mut values = Vec::new();
        let count = weavon_ast::match_name! { name,
            "si" | "unit" => 0,
            "SIrange" | "qtyrange" | "numrange" => 2,
            _ => 1,
        };
        let has_unit = !name.starts_with("num");
        let is_list = name.ends_with("list");
        for index in 0..count {
            if index > 0 {
                self.check_argument(name, 0)?;
            }
            let value = self.argument_text()?;
            let prefix = if has_unit
                && self
                    .peek_raw()
                    .is_some_and(|tok| tok.kind() == Kind::Other('['))
            {
                self.inlines_until_bracket(true)?.unwrap_or_default()
            } else {
                Vec::new()
            };
            if is_list {
                values.extend(value.split(';').map(|item| (item.to_owned(), Vec::new())));
            } else {
                values.push((value.into_string(), prefix));
            }
        }
        let mut unit = Inlines::default();
        if has_unit {
            if name == "si" || name == "unit" {
                self.skip_spaces();
                match self.peek_raw().map(|tok| tok.kind()) {
                    None | Some(Kind::Par) => {
                        self.ends_inside("unexpected ()")?;
                    }
                    Some(Kind::Open) => {
                        if let Some(tokens) = self.argument_tokens() {
                            let expanded = self.expand_tokens(tokens)?;
                            append_measurement_unit(
                                &mut unit, &expanded, per_symbol, self.input, &self.pool,
                            );
                        }
                    }
                    Some(_) => {
                        let mut tokens = Vec::new();
                        let mut nesting = 0usize;
                        while let Some(&tok) = self.peek_raw() {
                            match tok.kind() {
                                Kind::Open => nesting += 1,
                                Kind::Close if nesting == 0 => break,
                                Kind::Close => nesting -= 1,
                                _ => {}
                            }
                            if let Some(tok) = self.bump() {
                                tokens.push(tok);
                            }
                        }
                        while tokens.last().is_some_and(|tok| {
                            matches!(
                                tok.tag(),
                                KindTag::Space | KindTag::Newline | KindTag::Par | KindTag::Comment
                            )
                        }) {
                            tokens.pop();
                        }
                        let expanded = self.expand_tokens(tokens)?;
                        append_measurement_unit(
                            &mut unit, &expanded, per_symbol, self.input, &self.pool,
                        );
                    }
                }
            } else if let Some(tokens) = self.argument_tokens() {
                let expanded = self.expand_tokens(tokens)?;
                append_measurement_unit(&mut unit, &expanded, per_symbol, self.input, &self.pool);
            } else {
                self.ends_inside("unexpected ()")?;
            }
        }
        if name == "si" || name == "unit" {
            out.append(unit);
            return Ok(());
        }
        let count = values.len();
        for (index, (value, prefix)) in values.into_iter().enumerate() {
            if index > 0 && is_list {
                out.push_str(",");
                out.push(Inline::Space);
                if index + 1 == count {
                    out.push_str("&");
                    out.push(Inline::Space);
                }
            } else if index > 0 {
                out.push_str("–");
            }
            if !prefix.is_empty() {
                out.append(Inlines(prefix));
                out.push_str(NBSP);
            }
            append_measurement_number(out, value.trim());
            if !unit.0.is_empty() {
                out.push_str(NBSP);
                out.append(unit.clone());
            }
        }
        Ok(())
    }

    pub(super) fn has_tex_length_ahead(&self, skip: usize, allow_options: bool) -> bool {
        let mut tokens = self.scan().skip(skip).peekable();
        if allow_options {
            let mut look = tokens.clone();
            let mut gap = 0usize;
            while look.peek().is_some_and(|tok| {
                matches!(
                    tok.tag(),
                    KindTag::Space | KindTag::Newline | KindTag::Comment
                )
            }) {
                look.next();
                gap += 1;
            }
            if look
                .peek()
                .is_some_and(|tok| tok.kind() == Kind::Other('['))
            {
                for _ in 0..gap {
                    tokens.next();
                }
                while tokens
                    .next_if(|tok| tok.kind() == Kind::Other('['))
                    .is_some()
                {
                    let Some(end) = option_end(tokens.clone()) else {
                        return false;
                    };
                    tokens.nth(end);
                    while tokens
                        .peek()
                        .is_some_and(|tok| matches!(tok.tag(), KindTag::Space))
                    {
                        tokens.next();
                    }
                }
            }
        }
        while tokens.peek().is_some_and(|tok| {
            matches!(
                tok.tag(),
                KindTag::Space | KindTag::Newline | KindTag::Comment
            )
        }) {
            tokens.next();
        }
        if tokens
            .peek()
            .is_some_and(|tok| matches!(tok.kind(), Kind::Other('+' | '-')))
        {
            tokens.next();
        }
        let is_digits = |tok: &&Tok| {
            tok.kind() == Kind::Letters
                && self.tok_first_text(tok).bytes().all(|b| b.is_ascii_digit())
        };
        let integer = tokens.next_if(is_digits).is_some();
        let decimal = tokens
            .next_if(|tok| tok.kind() == Kind::Other('.'))
            .is_some();
        if integer || decimal {
            let _ = tokens.next_if(is_digits);
        }
        while tokens.next_if(|tok| tok.tag() == KindTag::Space).is_some() {}
        let Some(tok) = tokens.next() else {
            return false;
        };
        let tok_text = self.tok_first_text(tok);
        let unit = tok_text.trim_start_matches(|c: char| c.is_ascii_digit());
        !(!integer && unit == tok_text)
            && weavon_ast::is_name!(
                unit,
                "pt" | "pc" | "in" | "bp" | "cm" | "mm" | "dd" | "cc" | "sp" | "em" | "ex" | "mu"
            )
    }

    pub(super) fn tex_length(&mut self) -> R<()> {
        self.skip_spaces();
        if self
            .peek_raw()
            .is_some_and(|tok| matches!(tok.kind(), Kind::Other('+' | '-')))
        {
            self.bump();
        }
        let is_digits = |parser: &Self| {
            parser.peek_raw().is_some_and(|tok| {
                tok.kind() == Kind::Letters
                    && parser
                        .tok_first_text(tok)
                        .bytes()
                        .all(|b| b.is_ascii_digit())
            })
        };
        let integer = is_digits(self);
        if integer {
            self.bump();
        }
        let decimal = self
            .peek_raw()
            .is_some_and(|tok| tok.kind() == Kind::Other('.'));
        if decimal {
            self.bump();
        }
        if (integer || decimal) && is_digits(self) {
            self.bump();
        }
        self.skip_word_spaces();
        let Some(tok) = self.peek_raw() else {
            return self.ends_inside("unexpected ()");
        };
        let tok_text = self.tok_first_text(tok);
        let unit = tok_text.trim_start_matches(|c: char| c.is_ascii_digit());
        if (!integer && unit == tok_text)
            || !weavon_ast::is_name!(
                unit,
                "pt" | "pc" | "in" | "bp" | "cm" | "mm" | "dd" | "cc" | "sp" | "em" | "ex" | "mu"
            )
        {
            return Err(self.unexpected_word());
        }
        self.bump();
        Ok(())
    }
}

fn append_measurement_number(out: &mut Inlines, value: &str) {
    let mut factors = value.split(" x ").peekable();
    while let Some(factor) = factors.next() {
        append_measurement_factor(out, factor);
        if factors.peek().is_some() {
            out.push_str("\u{a0}×\u{a0}");
        }
    }
}

fn append_measurement_factor(out: &mut Inlines, value: &str) {
    let number = value.trim().trim_start_matches('+').replace(',', ".");
    let value = number.as_str();
    let (base, exponent) = split_measurement_exponent(value);
    if let Some((first, second)) = base.split_once("\\pm").or_else(|| base.split_once("+-")) {
        out.push_str(&first.trim().replace('-', "−"));
        out.push_str("\u{a0}±\u{a0}");
        out.push_str(&second.trim().replace('-', "−"));
    } else if let Some((num, digits)) = base
        .strip_suffix(')')
        .and_then(|value| value.split_once('('))
        && let Ok(uncertainty_val) = digits.parse::<u64>()
        && num.parse::<f64>().is_ok()
    {
        let places = num
            .split_once('.')
            .map_or(0, |(_, fraction)| fraction.len());
        let formatted = format_uncertainty(uncertainty_val, places);
        out.push_str(&num.replace('-', "−"));
        out.push_str("\u{a0}±\u{a0}");
        out.push_str(&formatted);
    } else if exponent.is_some() && base.parse::<f64>().is_ok() {
        let normalized = base.replace('-', "−");
        if let Some(fraction) = normalized.strip_prefix("−.") {
            out.push_str(&weavon_ast::join_text!("−0.", fraction));
        } else {
            if normalized.starts_with('.') {
                out.push_str("0");
            }
            out.push_str(&normalized);
        }
    } else {
        out.push_str(&value.replace('-', "−"));
        return;
    }
    if let Some(exponent) = exponent {
        out.push_str("\u{a0}×\u{a0}10");
        let mut exp = Text::default();
        if exponent < 0 {
            exp.push('−');
            let _ =
                std::fmt::Write::write_fmt(&mut exp, format_args!("{}", exponent.unsigned_abs()));
        } else {
            let _ = std::fmt::Write::write_fmt(&mut exp, format_args!("{exponent}"));
        }
        out.push(Inline::Superscript(vec![Inline::Str(exp)]));
    }
}

fn split_measurement_exponent(value: &str) -> (&str, Option<i64>) {
    if let Some(pos) = value.rfind(['e', 'E']) {
        let before = value.at(..pos).trim_end();
        let after = value.at(pos + 1..).trim();
        if !before.is_empty()
            && !before.ends_with('\\')
            && let Ok(exp) = after.parse::<i64>()
        {
            return (before, Some(exp));
        }
    }
    (value, None)
}

fn format_uncertainty(value: u64, places: usize) -> String {
    let digits = value.to_string();
    if places == 0 {
        return digits;
    }
    if value == 0 {
        return String::from("0.0");
    }
    if digits.len() > places {
        let split = digits.len() - places;
        let mut out = String::with_capacity(digits.len() + 1);
        out.push_str(digits.at(..split));
        out.push('.');
        out.push_str(digits.at(split..));
        let trimmed = out.trim_end_matches('0').trim_end_matches('.');
        return trimmed.to_owned();
    }
    if digits.len() == places {
        let mut out = String::with_capacity(digits.len() + 1);
        out.push('.');
        out.push_str(digits.trim_end_matches('0'));
        return out;
    }
    let mut out = String::with_capacity(places + 2);
    out.push_str("0.");
    out.extend(std::iter::repeat_n('0', places - digits.len()));
    out.push_str(digits.trim_end_matches('0'));
    out
}

fn append_measurement_unit(
    out: &mut Inlines,
    tokens: &[Tok],
    per_symbol: bool,
    input: &str,
    pool: &TextPool,
) {
    if !tokens.iter().any(|token| token.tag() == KindTag::Word) {
        let mut tokens = tokens.iter().peekable();
        while let Some(token) = tokens.next() {
            match token.kind() {
                Kind::Other('.') | Kind::Space | Kind::Newline | Kind::Par | Kind::Tilde => {
                    if !matches!(out.0.last(), Some(Inline::Str(s)) if s.ends_with(NBSP)) {
                        out.push_str(NBSP);
                    }
                }
                Kind::Sup | Kind::Sub => {
                    let raw = unit_power(&mut tokens, input, pool);
                    let mut value = Text::with_capacity(raw.len());
                    for ch in raw.chars() {
                        value.push(if ch == '-' { '−' } else { ch });
                    }
                    let text = vec![Inline::Str(value)];
                    out.push(if token.tag() == KindTag::Sup {
                        Inline::Superscript(text)
                    } else {
                        Inline::Subscript(text)
                    });
                }
                Kind::Comment => {}
                _ => out.push_str(token.text(input, pool)),
            }
        }
        return;
    }
    let mut tokens = tokens
        .iter()
        .filter(|tok| tok.tag() != KindTag::Comment)
        .peekable();
    let mut first = true;
    while tokens.peek().is_some() {
        let next = |tokens: &mut std::iter::Peekable<_>, word| {
            tokens
                .next_if(|tok: &&Tok| tok.is_word(word, input, pool))
                .is_some()
        };
        while tokens
            .next_if(|tok| matches!(tok.tag(), KindTag::Space | KindTag::Newline | KindTag::Par))
            .is_some()
        {}
        if tokens.peek().is_none() {
            break;
        }
        let per = next(&mut tokens, "per");
        let power = if next(&mut tokens, "square") {
            Some("2".into_text())
        } else if next(&mut tokens, "cubic") {
            Some("3".into_text())
        } else if next(&mut tokens, "raisetothe") {
            Some(unit_power(&mut tokens, input, pool))
        } else {
            None
        };
        let mut unit = Text::default();
        while let Some(prefix) = tokens
            .next_if(|tok| unit_prefix(tok, input, pool).is_some())
            .and_then(|tok| unit_prefix(tok, input, pool))
        {
            unit.push_str(prefix);
        }
        let Some(base) = tokens.next() else {
            break;
        };
        match base.kind() {
            Kind::Word => {
                if let Some(name) = base.word(input, pool) {
                    unit.push_str(unit_symbol(name));
                }
            }
            Kind::Symbol(symbol) => unit.push(symbol),
            _ => {
                unit.push_str(base.text(input, pool));
                while let Some(tok) =
                    tokens.next_if(|tok| matches!(tok.kind(), Kind::Letters | Kind::Other(_)))
                {
                    unit.push_str(tok.text(input, pool));
                }
            }
        }
        let power = power.or_else(|| {
            if next(&mut tokens, "squared") {
                Some("2".into_text())
            } else if next(&mut tokens, "cubed") {
                Some("3".into_text())
            } else if next(&mut tokens, "tothe") {
                Some(unit_power(&mut tokens, input, pool))
            } else {
                None
            }
        });
        if per && per_symbol {
            out.push_str("/");
        } else if !first || per {
            out.push_str(NBSP);
        }
        out.push_str(&unit);
        let inverse = per && !first && !per_symbol;
        if let Some(power) = power.or_else(|| inverse.then(|| text_from("1"))) {
            let mut value =
                Text::with_capacity(power.len() + usize::from(inverse) * '−'.len_utf8());
            if inverse {
                value.push('−');
            }
            for ch in power.chars() {
                value.push(if ch == '-' { '−' } else { ch });
            }
            out.push(Inline::Superscript(vec![Inline::Str(value)]));
        }
        first = false;
    }
}

fn unit_power<'a>(
    tokens: &mut std::iter::Peekable<impl Iterator<Item = &'a Tok>>,
    input: &str,
    pool: &TextPool,
) -> Text {
    if tokens.next_if(|tok| tok.tag() == KindTag::Open).is_none() {
        return tokens
            .next()
            .map_or_else(Text::default, |tok| text_from(tok.text(input, pool)));
    }
    let mut depth = 1usize;
    let mut power = Text::default();
    for tok in tokens {
        match tok.kind() {
            Kind::Open => depth += 1,
            Kind::Close => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        power.push_str(tok.text(input, pool));
    }
    power
}

fn unit_prefix(tok: &Tok, input: &str, pool: &TextPool) -> Option<&'static str> {
    let name = tok.word(input, pool)?;
    Some(weavon_ast::match_name! { name,
        "yocto" => "y",
        "zepto" => "z",
        "atto" => "a",
        "femto" => "f",
        "pico" => "p",
        "nano" => "n",
        "micro" => "μ",
        "milli" => "m",
        "centi" => "c",
        "deci" | "deca" | "deka" => "d",
        "hecto" => "h",
        "kilo" => "k",
        "mega" => "M",
        "giga" => "G",
        "tera" => "T",
        "peta" => "P",
        "exa" => "E",
        "zetta" => "Z",
        "yotta" => "Y",
        _ => return None,
    })
}

fn unit_symbol(name: &str) -> &'static str {
    weavon_ast::match_name! { name,
        "metre" | "meter" | "m" => "m",
        "ms" => "ms",
        "gram" => "g",
        "kilogram" => "kg",
        "second" => "s",
        "minute" => "min",
        "hour" => "h",
        "day" => "d",
        "ampere" => "A",
        "kelvin" => "K",
        "mole" => "mol",
        "candela" => "cd",
        "radian" => "rad",
        "steradian" => "sr",
        "hertz" => "Hz",
        "newton" => "N",
        "pascal" => "Pa",
        "joule" => "J",
        "watt" => "W",
        "coulomb" => "C",
        "volt" => "V",
        "farad" => "F",
        "ohm" => "Ω",
        "siemens" => "S",
        "weber" => "Wb",
        "tesla" => "T",
        "henry" => "H",
        "lumen" => "lm",
        "lux" => "lx",
        "becquerel" => "Bq",
        "gray" => "Gy",
        "sievert" => "Sv",
        "katal" => "kat",
        "liter" => "L",
        "litre" => "l",
        "tonne" => "t",
        "degree" => "°",
        "arcminute" => "′",
        "arcsecond" => "″",
        "electronvolt" => "eV",
        "angstrom" => "Å",
        "percent" => "%",
        "bar" => "bar",
        "celsius" | "degreeCelsius" => "°C",
        _ => letter_symbol(name).unwrap_or_default(),
    }
}
