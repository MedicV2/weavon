//! The Mermaid configuration of a source: the `config:` of the front
//! matter and the `%%{init: ...}%%` directives.
//!
//! YAML is a superset of JSON, so one reader takes both the block form of
//! the front matter and the flow form of a directive. Only the keys that a
//! renderer asks for are read, and an unknown key is ignored, as Mermaid
//! ignores it.

/// The largest nesting depth of a configuration value.
const MAX_DEPTH: usize = 32;
/// The largest number of entries in one mapping.
const MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Map(Vec<(String, Value)>),
    Sequence,
    Scalar(String),
}

/// The merged configuration of one Mermaid source, a later setting
/// overriding an earlier one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MermaidConfig {
    root: Value,
}

impl Default for MermaidConfig {
    fn default() -> Self {
        Self {
            root: Value::Map(Vec::new()),
        }
    }
}

impl MermaidConfig {
    /// Reads a boolean at a path such as `sequence.mirrorActors`.
    pub(crate) fn boolean(&self, path: &str) -> Option<bool> {
        match self.text(path)?.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    /// Reads a scalar at a path, such as `theme`.
    pub(crate) fn text(&self, path: &str) -> Option<&str> {
        match self.get(path)? {
            Value::Scalar(text) => Some(text),
            Value::Map(_) | Value::Sequence => None,
        }
    }

    /// Returns the value at a dotted path.
    fn get(&self, path: &str) -> Option<&Value> {
        let mut value = &self.root;
        for key in path.split('.') {
            let Value::Map(entries) = value else {
                return None;
            };
            value = entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, v)| v)?;
        }
        Some(value)
    }

    /// Adds the value of one `init` directive. A directive that does not
    /// parse, or that is not a mapping, is ignored, as Mermaid ignores it.
    pub(crate) fn add_init(&mut self, text: &str) {
        if let Some(value @ Value::Map(_)) = parse_flow(text) {
            merge(&mut self.root, value);
        }
    }
}

/// Merges `from` into `into`, a later value winning.
fn merge(into: &mut Value, from: Value) {
    match (into, from) {
        (Value::Map(into), Value::Map(from)) => {
            for (key, value) in from {
                if let Some(existing) = entry(into, key) {
                    merge(existing, value);
                }
            }
        }
        (into, from) => *into = from,
    }
}

fn entry(entries: &mut Vec<(String, Value)>, key: String) -> Option<&mut Value> {
    let index = match entries.iter().position(|(name, _)| *name == key) {
        Some(index) => index,
        None if entries.len() < MAX_ENTRIES => {
            entries.push((key, Value::Map(Vec::new())));
            entries.len() - 1
        }
        None => return None,
    };
    entries.get_mut(index).map(|(_, value)| value)
}

/// Parses the lines of a front matter and returns its `config:` value.
/// The other top-level keys, such as `title`, do not apply.
pub(crate) fn parse_front_matter(lines: &[(usize, &str)]) -> crate::StrResult<MermaidConfig> {
    let mut cleaned: Vec<(usize, usize, &str)> = Vec::new();
    for &(line_number, line) in lines {
        let text = line.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        cleaned.push((line_number, indent, text));
    }
    let indent = cleaned.first().map_or(0, |&(_, indent, _)| indent);
    let mut at = 0;
    let root = parse_block(&cleaned, &mut at, indent, 0)?;
    if let Some(&(line_number, _, _)) = cleaned.get(at) {
        return Err(unexpected_indentation(line_number));
    }
    let config = match root {
        Value::Map(entries) => entries
            .into_iter()
            .find(|(key, _)| key == "config")
            .map(|(_, value)| value)
            .unwrap_or(Value::Map(Vec::new())),
        scalar => scalar,
    };
    Ok(MermaidConfig { root: config })
}

/// Parses a block mapping whose keys start at `indent`.
fn parse_block(
    lines: &[(usize, usize, &str)],
    at: &mut usize,
    indent: usize,
    depth: usize,
) -> crate::StrResult<Value> {
    if depth > MAX_DEPTH {
        return Err("the front matter is nested too deeply".into());
    }
    let mut entries: Vec<(String, Value)> = Vec::new();
    while let Some(&(line_number, line_indent, text)) = lines.get(*at) {
        if line_indent < indent {
            break;
        }
        if line_indent > indent {
            return Err(unexpected_indentation(line_number));
        }
        let Some((key, rest)) = text.split_once(':') else {
            return Err(crate::StrErr::from("a front matter line has no ':'").at_line(line_number));
        };
        let key = unquote(key.trim());
        *at += 1;
        let rest = rest.trim();
        let value = if rest.is_empty() {
            match lines.get(*at) {
                Some(&(_, next_indent, next))
                    if next_indent >= indent && is_sequence_item(next) =>
                {
                    skip_value_lines(lines, at, indent);
                    Value::Sequence
                }
                Some(&(_, next_indent, _)) if next_indent > indent => {
                    parse_block(lines, at, next_indent, depth + 1)?
                }
                _ => Value::Scalar(String::new()),
            }
        } else {
            let value = if rest.starts_with(['{', '[']) {
                parse_flow(rest).unwrap_or(Value::Scalar(rest.to_owned()))
            } else {
                Value::Scalar(unquote(rest))
            };
            skip_value_lines(lines, at, indent);
            value
        };
        let Some(existing) = entry(&mut entries, key) else {
            return Err("the front matter has too many entries".into());
        };
        *existing = value;
    }
    Ok(Value::Map(entries))
}

fn unexpected_indentation(line_number: usize) -> crate::StrErr {
    crate::StrErr::from("unexpected indentation in the front matter").at_line(line_number)
}

fn is_sequence_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

fn skip_value_lines(lines: &[(usize, usize, &str)], at: &mut usize, indent: usize) {
    while let Some(&(_, line_indent, text)) = lines.get(*at) {
        if line_indent < indent || (line_indent == indent && !is_sequence_item(text)) {
            break;
        }
        *at += 1;
    }
}

/// Parses one flow value, the form of an `init` directive.
fn parse_flow(text: &str) -> Option<Value> {
    let mut flow = Flow { text, at: 0 };
    let value = flow.value(0)?;
    flow.skip_space();
    (flow.at == text.len()).then_some(value)
}

/// A reader of a flow value, with the byte position.
struct Flow<'a> {
    text: &'a str,
    at: usize,
}

impl Flow<'_> {
    fn peek(&self) -> Option<char> {
        self.text.get(self.at..)?.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        Some(c)
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.bump();
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_space();
        match self.peek()? {
            '{' => self.mapping(depth),
            '[' => self.sequence(depth),
            '\'' | '"' => Some(Value::Scalar(self.quoted()?)),
            _ => {
                let start = self.at;
                while let Some(c) = self.peek() {
                    if matches!(c, ',' | '}' | ']') {
                        break;
                    }
                    self.bump();
                }
                let text = self.text.get(start..self.at)?.trim();
                if text.is_empty() {
                    return None;
                }
                Some(Value::Scalar(text.to_owned()))
            }
        }
    }

    fn mapping(&mut self, depth: usize) -> Option<Value> {
        let mut entries: Vec<(String, Value)> = Vec::new();
        self.items('}', |flow| {
            let key = match flow.peek()? {
                '\'' | '"' => flow.quoted()?,
                _ => {
                    let start = flow.at;
                    while let Some(c) = flow.peek() {
                        if matches!(c, ':' | ',' | '}') {
                            break;
                        }
                        flow.bump();
                    }
                    flow.text.get(start..flow.at)?.trim().to_owned()
                }
            };
            flow.skip_space();
            if flow.peek()? != ':' {
                return None;
            }
            flow.bump();
            let value = flow.value(depth + 1)?;
            *entry(&mut entries, key)? = value;
            Some(())
        })?;
        Some(Value::Map(entries))
    }

    fn sequence(&mut self, depth: usize) -> Option<Value> {
        self.items(']', |flow| flow.value(depth + 1).map(drop))?;
        Some(Value::Sequence)
    }

    fn items(&mut self, close: char, mut item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        self.bump();
        loop {
            self.skip_space();
            if self.peek()? == close {
                self.bump();
                return Some(());
            }
            item(self)?;
            self.skip_space();
            match self.peek()? {
                ',' => {
                    self.bump();
                }
                c if c == close => {}
                _ => return None,
            }
        }
    }

    /// Reads a quoted scalar. A double-quoted scalar takes the escapes of
    /// JSON, and a single-quoted scalar writes its quote as `''`, as in YAML.
    fn quoted(&mut self) -> Option<String> {
        let quote = self.bump()?;
        let mut out = String::new();
        loop {
            match self.bump()? {
                '\'' if quote == '\'' && self.peek() == Some('\'') => {
                    self.bump();
                    out.push('\'');
                }
                c if c == quote => return Some(out),
                '\\' if quote == '"' => out.push(self.escape()?),
                c => out.push(c),
            }
        }
    }

    fn escape(&mut self) -> Option<char> {
        Some(match self.bump()? {
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let first = self.code_unit()?;
                let second = if (0xD800..0xDC00).contains(&first) {
                    if self.bump()? != '\\' || self.bump()? != 'u' {
                        return None;
                    }
                    Some(self.code_unit()?)
                } else {
                    None
                };
                char::decode_utf16([first].into_iter().chain(second))
                    .next()?
                    .ok()?
            }
            other => other,
        })
    }

    fn code_unit(&mut self) -> Option<u16> {
        let hex = self.text.get(self.at..self.at + 4)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.at += 4;
        u16::from_str_radix(hex, 16).ok()
    }
}

/// Removes the matching quotes around a scalar.
fn unquote(text: &str) -> String {
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return inner.to_owned();
        }
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_reads_the_config_subtree() {
        let lines = [
            (1, "title: A title"),
            (2, "config:"),
            (3, "  sequence:"),
            (4, "    mirrorActors: false"),
            (5, "  theme: dark"),
        ];
        let config = parse_front_matter(&lines).unwrap();
        assert_eq!(config.boolean("sequence.mirrorActors"), Some(false));
        assert_eq!(config.boolean("theme"), None);
        assert_eq!(config.boolean("title"), None);
    }

    #[test]
    fn init_directives_override_the_front_matter() {
        let lines = [
            (1, "config:"),
            (2, "  sequence:"),
            (3, "    mirrorActors: false"),
        ];
        let mut config = parse_front_matter(&lines).unwrap();
        assert_eq!(config.boolean("sequence.mirrorActors"), Some(false));
        config.add_init(r#"{"sequence": {"mirrorActors": true}}"#);
        assert_eq!(config.boolean("sequence.mirrorActors"), Some(true));
        // Single quotes and a nested merge keep the other keys.
        config.add_init("{'sequence': {'showSequenceNumbers': true}}");
        assert_eq!(config.boolean("sequence.mirrorActors"), Some(true));
        assert_eq!(config.boolean("sequence.showSequenceNumbers"), Some(true));
    }

    #[test]
    fn a_broken_init_directive_is_ignored() {
        let mut config = MermaidConfig::default();
        config.add_init(r#"{"theme": }"#);
        config.add_init("not a mapping");
        assert_eq!(config, MermaidConfig::default());
    }

    #[test]
    fn a_broken_front_matter_is_an_error() {
        assert!(parse_front_matter(&[(1, "no colon")]).is_err());
        assert!(parse_front_matter(&[(1, "  a: 1"), (2, " b: 2")]).is_err());
    }
}
