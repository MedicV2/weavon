use std::collections::HashSet;

use weavon_ast::json::{JsonKind, JsonTape, JsonValue};

use super::model::ChartError;

pub(crate) const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Val {
    Null,
    Plain(String),
    Text(String),
    Seq(Vec<Val>),
    Map(Vec<(String, Val)>),
}

impl Val {
    pub(crate) fn get(&self, key: &str) -> Option<&Val> {
        match self {
            Val::Map(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub(crate) fn get_any(&self, keys: &[&str]) -> Option<&Val> {
        keys.iter().find_map(|key| self.get(key))
    }

    pub(crate) fn as_text(&self) -> Option<&str> {
        match self {
            Val::Plain(text) | Val::Text(text) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn as_seq(&self) -> Option<&[Val]> {
        match self {
            Val::Seq(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn as_map(&self) -> Option<&[(String, Val)]> {
        match self {
            Val::Map(entries) => Some(entries),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        let Val::Plain(text) = self else {
            return None;
        };
        let text = text.trim();
        let unsigned = text.trim_start_matches(['+', '-']);
        if unsigned.eq_ignore_ascii_case(".nan") {
            return Some(f64::NAN);
        }
        if unsigned.eq_ignore_ascii_case(".inf") {
            return Some(if text.starts_with('-') {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            });
        }
        text.parse().ok()
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        weavon_ast::match_name! { self.as_text()?.trim().to_ascii_lowercase().as_str(),
            "true" | "yes" | "on" => Some(true),
            "false" | "no" | "off" => Some(false),
            _ => None,
        }
    }
}

fn too_deep() -> ChartError {
    ChartError::limit(weavon_ast::join_text!(
        "The chart block nests more than ",
        MAX_DEPTH,
        " levels"
    ))
}

#[derive(Default)]
struct Entries {
    list: Vec<(String, Val)>,
    keys: HashSet<String>,
}

impl Entries {
    fn push(&mut self, key: String, value: Val) -> Result<(), ChartError> {
        if !self.keys.insert(key.clone()) {
            return Err(ChartError::parse(format!(
                "The key {key:?} occurs twice in one mapping"
            )));
        }
        self.list.push((key, value));
        Ok(())
    }

    fn into_map(self) -> Val {
        Val::Map(self.list)
    }
}

pub(crate) fn from_json(text: &str, max_values: usize) -> Result<Val, ChartError> {
    let tape = JsonTape::parse_with_max_values(text.as_bytes(), max_values).map_err(|error| {
        if error.is_too_deep() || error.is_too_many_values() {
            ChartError::limit(weavon_ast::join_text!(
                "The JSON of the chart is larger than a limit (",
                error,
                ")"
            ))
        } else {
            ChartError::parse(weavon_ast::join_text!(
                "The chart is not valid JSON (",
                error,
                ")"
            ))
        }
    })?;
    json_value(tape.root(), 1)
}

fn json_value(value: JsonValue<'_>, depth: usize) -> Result<Val, ChartError> {
    Ok(match value.kind() {
        JsonKind::Null => Val::Null,
        JsonKind::Bool(flag) => Val::Plain(flag.to_string()),
        JsonKind::Number(raw) => Val::Plain(raw.to_owned()),
        JsonKind::String(text) => Val::Text(text.to_owned()),
        JsonKind::Array | JsonKind::Object if depth > MAX_DEPTH => return Err(too_deep()),
        JsonKind::Array => Val::Seq(
            value
                .items()
                .map(|item| json_value(item, depth + 1))
                .collect::<Result<_, _>>()?,
        ),
        JsonKind::Object => {
            let mut entries = Entries::default();
            for (key, item) in value.entries() {
                entries.push(key.to_owned(), json_value(item, depth + 1)?)?;
            }
            entries.into_map()
        }
    })
}

pub(crate) fn from_yaml(text: &str, max_values: usize) -> Result<Val, ChartError> {
    let mut budget = Budget {
        left: max_values,
        limit: max_values,
    };
    let lines = lines(text, &mut budget)?;
    let mut parser = Parser {
        lines,
        at: 0,
        budget,
    };
    let Some(first) = parser.lines.first() else {
        return Err(ChartError::parse("The chart block is empty"));
    };
    let value = parser.block(first.indent, 1)?;
    match parser.lines.get(parser.at) {
        Some(line) => Err(ChartError::parse(weavon_ast::join_text!(
            "Line ",
            line.number,
            " of the chart block has an indentation that does not fit"
        ))),
        None => Ok(value),
    }
}

struct Budget {
    left: usize,
    limit: usize,
}

impl Budget {
    fn take(&mut self) -> Result<(), ChartError> {
        self.left = self.left.checked_sub(1).ok_or_else(|| {
            ChartError::limit(weavon_ast::join_text!(
                "The chart block has more than ",
                self.limit,
                " lines and values"
            ))
        })?;
        Ok(())
    }
}

struct Line {
    indent: usize,
    text: String,
    number: usize,
}

struct UnquotedChars<'t> {
    chars: std::iter::Peekable<std::str::CharIndices<'t>>,
    quote: Option<char>,
    previous: Option<char>,
}

impl Iterator for UnquotedChars<'_> {
    type Item = (usize, char);

    fn next(&mut self) -> Option<(usize, char)> {
        loop {
            let (at, ch) = self.chars.next()?;
            let plain = match self.quote {
                Some('"') if ch == '\\' => {
                    self.chars.next();
                    false
                }
                Some('\'')
                    if ch == '\'' && self.chars.peek().is_some_and(|(_, next)| *next == '\'') =>
                {
                    self.chars.next();
                    false
                }
                Some(open) if ch == open => {
                    self.quote = None;
                    false
                }
                Some(_) => false,
                None if matches!(ch, '"' | '\'')
                    && self
                        .previous
                        .is_none_or(|before| before.is_whitespace() || "[{,:".contains(before)) =>
                {
                    self.quote = Some(ch);
                    false
                }
                None => true,
            };
            self.previous = Some(ch);
            if plain {
                return Some((at, ch));
            }
        }
    }
}

fn unquoted_chars(text: &str) -> UnquotedChars<'_> {
    UnquotedChars {
        chars: text.char_indices().peekable(),
        quote: None,
        previous: None,
    }
}

fn strip_comment(text: &str) -> &str {
    let bytes = text.as_bytes();
    let comment = unquoted_chars(text).find(|&(at, ch)| {
        ch == '#' && (at == 0 || bytes.get(at - 1).is_some_and(u8::is_ascii_whitespace))
    });
    match comment {
        Some((at, _)) => text.get(..at).unwrap_or(text),
        None => text,
    }
    .trim_end()
}

fn value_part(text: &str) -> &str {
    let mut rest = text;
    while let Some(after) = rest
        .strip_prefix('-')
        .filter(|after| after.starts_with(' '))
    {
        rest = after.trim_start();
    }
    match split_key(rest) {
        Some((_, value)) => value,
        None => rest,
    }
}

fn bracket_depth(text: &str) -> isize {
    unquoted_chars(text)
        .map(|(_, ch)| match ch {
            '[' | '{' => 1,
            ']' | '}' => -1,
            _ => 0,
        })
        .sum()
}

fn lines(text: &str, budget: &mut Budget) -> Result<Vec<Line>, ChartError> {
    let mut out = Vec::new();
    let mut raw = text.split('\n').enumerate();
    while let Some((index, line)) = raw.next() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let body = line.trim_start_matches([' ', '\t']);
        let indent = line.get(..line.len() - body.len()).unwrap_or_default();
        let content = strip_comment(body);
        if content.is_empty() {
            continue;
        }
        if indent.contains('\t') {
            return Err(ChartError::parse(weavon_ast::join_text!(
                "Line ",
                index + 1,
                " of the chart block has a tab in its indentation"
            )));
        }
        budget.take()?;
        let mut content = content.to_owned();
        let value = value_part(&content).trim_start();
        if value.starts_with(['[', '{']) {
            let mut depth = bracket_depth(value);
            while depth > 0 {
                let Some((_, next)) = raw.next() else { break };
                budget.take()?;
                let next = strip_comment(next.trim());
                depth += bracket_depth(next);
                content.push(' ');
                content.push_str(next);
            }
        }
        out.push(Line {
            indent: indent.len(),
            text: content,
            number: index + 1,
        });
    }
    Ok(out)
}

fn split_key(text: &str) -> Option<(&str, &str)> {
    if text.starts_with(['[', '{']) {
        return None;
    }
    let mut depth = 0_isize;
    for (at, ch) in unquoted_chars(text) {
        match ch {
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            ':' if depth == 0 => {
                let after = text.get(at + 1..)?;
                if after.is_empty() || after.starts_with(' ') {
                    return Some((text.get(..at)?.trim_end(), after.trim_start()));
                }
            }
            _ => {}
        }
    }
    None
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

fn key_text(raw: &str) -> Result<String, ChartError> {
    if raw.starts_with(['"', '\'']) {
        let mut cursor = Cursor::new(raw);
        let key = cursor.quoted()?;
        cursor.end()?;
        Ok(key)
    } else {
        Ok(raw.to_owned())
    }
}

struct Parser {
    lines: Vec<Line>,
    at: usize,
    budget: Budget,
}

impl Parser {
    fn block(&mut self, indent: usize, depth: usize) -> Result<Val, ChartError> {
        if depth > MAX_DEPTH {
            return Err(too_deep());
        }
        match self.lines.get(self.at) {
            Some(line) if is_item(&line.text) => self.seq(indent, depth),
            Some(line) if split_key(&line.text).is_none() => {
                let value = scalar_or_flow(&line.text, depth, &mut self.budget)?;
                self.at += 1;
                Ok(value)
            }
            _ => self.map(indent, depth),
        }
    }

    fn map(&mut self, indent: usize, depth: usize) -> Result<Val, ChartError> {
        self.budget.take()?;
        let mut entries = Entries::default();
        while let Some(line) = self.lines.get(self.at).filter(|line| line.indent == indent) {
            let number = line.number;
            let pair = (!is_item(&line.text))
                .then(|| split_key(&line.text))
                .flatten();
            let Some((key, rest)) = pair else {
                return Err(ChartError::parse(weavon_ast::join_text!(
                    "Line ",
                    number,
                    " of the chart block is not a key and a value"
                )));
            };
            let key = key_text(key)?;
            let rest = rest.to_owned();
            self.at += 1;
            let value = if rest.is_empty() {
                self.nested(indent, depth)?
            } else {
                scalar_or_flow(&rest, depth, &mut self.budget)?
            };
            entries.push(key, value)?;
        }
        Ok(entries.into_map())
    }

    fn nested(&mut self, indent: usize, depth: usize) -> Result<Val, ChartError> {
        match self.lines.get(self.at) {
            Some(next) if next.indent > indent => self.block(next.indent, depth + 1),
            Some(next) if next.indent == indent && is_item(&next.text) => {
                self.seq(indent, depth + 1)
            }
            _ => {
                self.budget.take()?;
                Ok(Val::Null)
            }
        }
    }

    fn seq(&mut self, indent: usize, depth: usize) -> Result<Val, ChartError> {
        if depth > MAX_DEPTH {
            return Err(too_deep());
        }
        self.budget.take()?;
        let mut items = Vec::new();
        while let Some(line) = self
            .lines
            .get(self.at)
            .filter(|line| line.indent == indent && is_item(&line.text))
        {
            let after = line.text.get(1..).unwrap_or_default();
            let rest = after.trim_start().to_owned();
            let column = indent + 1 + after.len() - rest.len();
            let value = if rest.is_empty() {
                self.at += 1;
                match self.lines.get(self.at) {
                    Some(next) if next.indent > indent => self.block(next.indent, depth + 1)?,
                    _ => {
                        self.budget.take()?;
                        Val::Null
                    }
                }
            } else if is_item(&rest) || split_key(&rest).is_some() {
                if let Some(line) = self.lines.get_mut(self.at) {
                    line.text = rest;
                    line.indent = column;
                }
                self.block(column, depth + 1)?
            } else {
                self.at += 1;
                scalar_or_flow(&rest, depth + 1, &mut self.budget)?
            };
            items.push(value);
        }
        Ok(Val::Seq(items))
    }
}

fn scalar_or_flow(text: &str, depth: usize, budget: &mut Budget) -> Result<Val, ChartError> {
    let mut cursor = Cursor::new(text);
    let value = cursor.flow(depth, Stop::Value, budget)?;
    cursor.end()?;
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Value,
    Item,
    Key,
}

struct Cursor<'t> {
    text: &'t str,
    at: usize,
}

impl<'t> Cursor<'t> {
    fn new(text: &'t str) -> Self {
        Cursor { text, at: 0 }
    }

    fn rest(&self) -> &'t str {
        self.text.get(self.at..).unwrap_or_default()
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.at += rest.len() - rest.trim_start().len();
    }

    fn bump(&mut self, ch: char) {
        self.at += ch.len_utf8();
    }

    fn end(&mut self) -> Result<(), ChartError> {
        self.skip_space();
        match self.rest() {
            "" => Ok(()),
            rest => Err(ChartError::parse(format!(
                "The chart block has unexpected text {rest:?}"
            ))),
        }
    }

    fn expect(&mut self, wanted: char) -> Result<(), ChartError> {
        self.skip_space();
        match self.peek() {
            Some(ch) if ch == wanted => {
                self.bump(ch);
                Ok(())
            }
            _ => Err(ChartError::parse(format!(
                "The chart block has no {wanted:?} before {:?}",
                self.rest()
            ))),
        }
    }

    fn flow(&mut self, depth: usize, stop: Stop, budget: &mut Budget) -> Result<Val, ChartError> {
        budget.take()?;
        self.skip_space();
        match self.peek() {
            Some('[' | '{') if depth > MAX_DEPTH => Err(too_deep()),
            Some('[') => {
                self.bump('[');
                let mut items = Vec::new();
                if !self.empty(']') {
                    loop {
                        items.push(self.flow(depth + 1, Stop::Item, budget)?);
                        if self.after_item(']')? {
                            break;
                        }
                    }
                }
                Ok(Val::Seq(items))
            }
            Some('{') => {
                self.bump('{');
                let mut entries = Entries::default();
                if !self.empty('}') {
                    loop {
                        let key = match self.flow(depth + 1, Stop::Key, budget)? {
                            Val::Plain(key) | Val::Text(key) => key,
                            _ => return Err(ChartError::parse("A flow mapping has an empty key")),
                        };
                        self.expect(':')?;
                        let value = self.flow(depth + 1, Stop::Item, budget)?;
                        entries.push(key, value)?;
                        if self.after_item('}')? {
                            break;
                        }
                    }
                }
                Ok(entries.into_map())
            }
            Some('"' | '\'') => Ok(Val::Text(self.quoted()?)),
            _ => Ok(self.plain(stop)),
        }
    }

    fn empty(&mut self, closing: char) -> bool {
        self.skip_space();
        let found = self.peek() == Some(closing);
        if found {
            self.bump(closing);
        }
        found
    }

    fn after_item(&mut self, closing: char) -> Result<bool, ChartError> {
        if self.empty(closing) {
            return Ok(true);
        }
        if self.peek() == Some(',') {
            self.bump(',');
            return Ok(self.empty(closing));
        }
        Err(ChartError::parse(format!(
            "A flow collection of the chart block does not end with {closing:?}"
        )))
    }

    fn plain(&mut self, stop: Stop) -> Val {
        let rest = self.rest();
        let end = match stop {
            Stop::Value => rest.len(),
            Stop::Item => rest.find([',', ']', '}']).unwrap_or(rest.len()),
            Stop::Key => rest.find([':', ',', ']', '}']).unwrap_or(rest.len()),
        };
        let text = rest.get(..end).unwrap_or_default().trim();
        self.at += end;
        if text.is_empty() || weavon_ast::is_name!(text, "~" | "null" | "Null" | "NULL") {
            Val::Null
        } else {
            Val::Plain(text.to_owned())
        }
    }

    fn quoted(&mut self) -> Result<String, ChartError> {
        let unclosed = || ChartError::parse("A quoted text of the chart block does not end");
        let quote = self.peek().ok_or_else(unclosed)?;
        self.bump(quote);
        let mut out = String::new();
        let mut chars = self.rest().char_indices();
        while let Some((at, ch)) = chars.next() {
            match ch {
                '\'' if quote == '\'' => {
                    if self
                        .rest()
                        .get(at + 1..)
                        .is_some_and(|after| after.starts_with('\''))
                    {
                        chars.next();
                        out.push('\'');
                    } else {
                        self.at += at + 1;
                        return Ok(out);
                    }
                }
                '"' if quote == '"' => {
                    self.at += at + 1;
                    return Ok(out);
                }
                '\\' if quote == '"' => {
                    let (_, code) = chars.next().ok_or_else(unclosed)?;
                    match code {
                        '"' | '\\' | '/' => out.push(code),
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        'u' => out.push(unicode_escape(&mut chars)?),
                        other => {
                            return Err(ChartError::parse(weavon_ast::join_text!(
                                "A quoted text of the chart block has the unknown escape \\",
                                other
                            )));
                        }
                    }
                }
                _ => out.push(ch),
            }
        }
        Err(unclosed())
    }
}

fn hex4(chars: &mut std::str::CharIndices<'_>) -> Result<u32, ChartError> {
    let digits: String = chars.by_ref().take(4).map(|(_, ch)| ch).collect();
    match u32::from_str_radix(&digits, 16) {
        Ok(code) if digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            Ok(code)
        }
        _ => Err(ChartError::parse(
            "A \\u escape of the chart block has no four hex digits",
        )),
    }
}

fn unicode_escape(chars: &mut std::str::CharIndices<'_>) -> Result<char, ChartError> {
    let bad = || ChartError::parse("A \\u escape of the chart block is not a character");
    let first = hex4(chars)?;
    let code = if (0xD800..0xDC00).contains(&first) {
        if !matches!(
            (chars.next(), chars.next()),
            (Some((_, '\\')), Some((_, 'u')))
        ) {
            return Err(bad());
        }
        let second = hex4(chars)?;
        if !(0xDC00..0xE000).contains(&second) {
            return Err(bad());
        }
        0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
    } else {
        first
    };
    char::from_u32(code).ok_or_else(bad)
}
