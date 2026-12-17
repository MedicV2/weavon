use super::flow::is_flow_indicator;
use super::{
    LineIndex, Marker, Parsed, Parser, Props, Raw, RawKind, Result, YamlError, marker, shown,
};

/// Reads the directive lines at `pos` and the `---` marker after them.
/// Returns the position after the marker and the tag handles.
pub(super) fn directives(
    text: &str,
    mut pos: usize,
    lines: &LineIndex<'_>,
) -> Result<(usize, Handles)> {
    let mut handles = Handles::new();
    let mut version = false;
    loop {
        let rest = text.get(pos..).unwrap_or("");
        let line_len = rest.find('\n').unwrap_or(rest.len());
        crate::steps::add(line_len + 1);
        let line = rest.get(..line_len).unwrap_or("");
        if line.starts_with('%') {
            // A comment starts at a `#` after a space or a tab.
            let comment = line
                .char_indices()
                .find(|(i, c)| {
                    *c == '#' && line.get(..*i).is_some_and(|b| b.ends_with([' ', '\t']))
                })
                .map_or(line.len(), |(i, _)| i);
            let content = line.get(..comment).unwrap_or(line);
            let mut words = content.split([' ', '\t']).filter(|w| !w.is_empty());
            let end = pos + content.trim_end().len();
            match words.next() {
                Some("%YAML") => {
                    if version {
                        return Err(lines.error(pos, "duplicate %YAML directive"));
                    }
                    version = true;
                    let Some(number) = words.next() else {
                        return Err(lines.error(end, "expected a version such as 1.2 after %YAML"));
                    };
                    let at = pos + content.find(number).unwrap_or(0);
                    let valid = number.split_once('.').is_some_and(|(a, b)| {
                        !a.is_empty()
                            && !b.is_empty()
                            && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
                    });
                    if !valid {
                        return Err(lines.error(at, "expected a version such as 1.2 after %YAML"));
                    }
                    let (major, minor) = number.split_once('.').unwrap_or((number, ""));
                    let (major, minor) =
                        (major.trim_start_matches('0'), minor.trim_start_matches('0'));
                    // Pandoc refuses a version number above 1,000,000 without its text.
                    let too_big =
                        |n: &str| n.len() > 7 || n.parse::<u32>().is_ok_and(|m| m > 1_000_000);
                    if too_big(major) || too_big(minor) {
                        return Err(lines.error(pos, "unsupported YAML version"));
                    }
                    if major != "1" {
                        let digits = |n: &str| if n.is_empty() { "0" } else { n }.to_string();
                        let (major, minor) = (digits(major), digits(minor));
                        return Err(
                            lines.error(pos, format!("unsupported YAML version {major}.{minor}"))
                        );
                    }
                    if let Some(extra) = words.next() {
                        let at = pos + content.rfind(extra).unwrap_or(0);
                        return Err(lines.error(at, "unexpected content after the %YAML version"));
                    }
                }
                Some("%TAG") => {
                    let Some(handle) = words.next() else {
                        return Err(lines.error(end, "expected a tag handle after %TAG"));
                    };
                    let Some(prefix) = words.next() else {
                        return Err(lines.error(
                            end,
                            "expected a prefix after the tag handle, e.g. tag:example.com,2000:",
                        ));
                    };
                    let inner = handle.strip_prefix('!').and_then(|h| h.strip_suffix('!'));
                    let valid_handle = handle == "!"
                        || inner.is_some_and(|h| {
                            h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                        });
                    if !valid_handle {
                        let at = pos + content.find(handle).unwrap_or(0);
                        return Err(lines.error(at, "invalid tag handle"));
                    }
                    if decode_tag(prefix).is_none() {
                        let at = pos + content.find(prefix).unwrap_or(0);
                        return Err(lines.error(
                            at,
                            "invalid escape in the tag, write '%' and two hexadecimal digits",
                        ));
                    }
                    if let Some(extra) = words.next() {
                        let at = pos + content.rfind(extra).unwrap_or(0);
                        return Err(lines.error(at, "unexpected text after the directive"));
                    }
                    if handles.iter().any(|(h, _)| h == handle) {
                        return Err(
                            lines.error(pos, format!("duplicate %TAG directive for {handle}"))
                        );
                    }
                    handles.push((handle.to_string(), prefix.to_string()));
                }
                _ => {}
            }
        } else if !{
            let trimmed = line.trim_start_matches([' ', '\t']);
            trimmed.is_empty() || trimmed.starts_with('#')
        } {
            if matches!(marker(rest), Some(Marker::Start)) {
                return Ok((pos + 3, handles));
            }
            return Err(lines.error(
                pos,
                "expected a document start marker (---) after the directives",
            ));
        }
        if line_len == rest.len() {
            return Err(lines.error(
                text.len(),
                "expected a document start marker (---) after the directives",
            ));
        }
        pos += line_len + 1;
    }
}

/// Returns the text from the first line at `pos` that is not blank and not a
/// comment.
pub(super) fn first_content(text: &str, mut pos: usize) -> &str {
    loop {
        let rest = text.get(pos..).unwrap_or("");
        let line_len = rest.find('\n').unwrap_or(rest.len());
        crate::steps::add(line_len + 1);
        let line = rest
            .get(..line_len)
            .unwrap_or("")
            .trim_start_matches([' ', '\t']);
        if !(line.is_empty() || line.starts_with('#')) || line_len == rest.len() {
            return rest;
        }
        pos += line_len + 1;
    }
}

/// The tag handles of a document, from its `%TAG` directives.
pub(super) type Handles = Vec<(String, String)>;

const CORE_PREFIX: &str = "tag:yaml.org,2002:";

/// Decodes the `%XX` escapes of a tag. Returns `None` for a bad escape and
/// `Some(Err(()))` for escapes that are not UTF-8.
fn decode_tag(text: &str) -> Option<std::result::Result<String, ()>> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        if b == b'%' {
            let hex = tail.get(..2)?;
            let value = std::str::from_utf8(hex)
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())?;
            bytes.push(value);
            rest = tail.get(2..).unwrap_or(&[]);
        } else {
            bytes.push(b);
            rest = tail;
        }
    }
    Some(String::from_utf8(bytes).map_err(|_| ()))
}

/// The number of characters of the full form of a short tag. The tag `!`
/// of a non-specific node has no characters.
pub(crate) fn full_tag_size(short: &str) -> usize {
    if short == "!" {
        0
    } else if let Some(full) = short.strip_prefix("!<").and_then(|t| t.strip_suffix('>')) {
        full.chars().count()
    } else if let Some(name) = short.strip_prefix("!!") {
        CORE_PREFIX.len() + name.chars().count()
    } else {
        short.chars().count()
    }
}

/// Writes a full tag in its short form: `!!name` for the core schema, `!name`
/// for a local tag, else `!<uri>`. A local tag that starts with `!!` keeps
/// the verbatim form `!<!!name>`, so that it is not a core tag.
fn short_tag(full: &str) -> String {
    if let Some(name) = full.strip_prefix(CORE_PREFIX) {
        format!("!!{name}")
    } else if full.starts_with('!') && !full.starts_with("!!") {
        full.to_string()
    } else {
        format!("!<{full}>")
    }
}

fn is_uri_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-#;/?:@&=+$,_.!~*'()[]%".contains(c)
}

/// The scheme of a URI (RFC 3986): a letter, then letters, digits, `+`, `-`
/// or `.`.
fn is_uri_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

/// A character of a tag after its handle: a URI character, but not `!` and
/// not a flow indicator.
fn is_tag_char(c: char) -> bool {
    is_uri_char(c) && c != '!' && !is_flow_indicator(c)
}

impl<'a, 'b> Parser<'a, 'b> {
    /// Reads the anchor and the tag in front of a node. In a flow collection,
    /// `flow` is the error text for a token that cannot follow the node.
    pub(super) fn properties(&mut self, flow: Option<&'static str>) -> Result<Props> {
        let mut props = Props::default();
        loop {
            match self.peek() {
                Some('&') => {
                    let named = self
                        .rest()
                        .chars()
                        .nth(1)
                        .is_some_and(|c| !c.is_whitespace() && !is_flow_indicator(c));
                    if props.anchor.is_some() && named {
                        return Err(self.duplicate_property(flow));
                    }
                    self.bump();
                    let name = self.take_name();
                    if name.is_empty() {
                        let at = if flow.is_some() {
                            self.pos - 1
                        } else {
                            self.pos
                        };
                        return Err(self.error(at, "expected an anchor name after '&'"));
                    }
                    let id = self.anchor_name_lengths.len();
                    self.anchor_name_lengths.push(name.chars().count());
                    self.anchors.insert(name.to_string(), id);
                    props.anchor = Some((name.to_string(), id));
                }
                Some('!') => {
                    if props.tag.is_some() {
                        return Err(self.duplicate_property(flow));
                    }
                    let verbatim = self.rest().starts_with("!<");
                    props.tag = Some(self.tag()?);
                    // A verbatim tag ends at '>', so a ':' right after it
                    // follows an empty node.
                    if verbatim && self.peek() == Some(':') {
                        let plain = self
                            .peek_second()
                            .is_some_and(|c| !c.is_whitespace() && !is_flow_indicator(c));
                        return match flow {
                            Some(expected) if plain => Err(self.error(self.pos, expected)),
                            _ => Ok(props),
                        };
                    }
                }
                _ => return Ok(props),
            }
            match self.peek() {
                None | Some(' ' | '\t' | '\n') => self.skip_spaces(),
                Some(',' | ']' | '}') if flow.is_some() => return Ok(props),
                Some(c @ ('|' | '>')) if flow.is_some() => {
                    return Err(self.error(
                        self.pos,
                        format!(
                            "unexpected {}, a block scalar cannot be inside a flow collection",
                            shown(c)
                        ),
                    ));
                }
                Some('`' | '@' | '%') => return Ok(props),
                Some(c) => {
                    return Err(match flow {
                        Some(_) if c == '*' => self.error(
                            self.pos,
                            "unexpected '*', an alias cannot have an anchor or a tag",
                        ),
                        Some(expected) => self.error(self.pos, expected),
                        None => self.unexpected_here(),
                    });
                }
            }
            if self.peek() == Some('*') {
                return Err(self.error(
                    self.pos,
                    "unexpected '*', an alias cannot have an anchor or a tag",
                ));
            }
        }
    }

    fn duplicate_property(&self, flow: Option<&'static str>) -> YamlError {
        match flow {
            Some(expected) => self.error(self.pos, expected),
            None => self.unexpected_here(),
        }
    }

    fn tag(&mut self) -> Result<String> {
        let start = self.pos;
        self.bump();
        if self.peek() == Some('<') {
            let rest = self.rest();
            let Some(end) = rest.find('>') else {
                return Err(self.error(start, "invalid verbatim tag"));
            };
            let inner = rest.get(1..end).unwrap_or("");
            let valid = if inner.starts_with('!') {
                inner.chars().count() > 1
            } else {
                inner
                    .split_once(':')
                    .is_some_and(|(scheme, _)| is_uri_scheme(scheme))
            };
            if !valid || !inner.chars().all(|c| is_uri_char(c) || c == '!') {
                return Err(self.error(start, "invalid verbatim tag"));
            }
            self.pos += end + 1;
            return match decode_tag(inner) {
                None => Err(self.error(start, "invalid verbatim tag")),
                Some(Err(())) => {
                    Err(self.error(start, "the escapes of the tag are not valid UTF-8"))
                }
                Some(Ok(decoded)) => Ok(short_tag(&decoded)),
            };
        }
        let word_end = self
            .rest()
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(self.rest().len());
        let handle = if self.rest().as_bytes().get(word_end) == Some(&b'!') {
            self.pos += word_end + 1;
            let handle = self.slice(start, self.pos);
            if !self.peek().is_some_and(is_tag_char) {
                return Err(self.error(
                    self.pos,
                    format!("expected the rest of the tag after {handle}"),
                ));
            }
            if word_end > 0 && !self.handles.iter().any(|(h, _)| h == handle) {
                return Err(self.error(start, format!("undefined tag handle {handle}")));
            }
            handle
        } else {
            "!"
        };
        let suffix_start = self.pos;
        while let Some(c) = self.peek() {
            if c == '%' {
                let hex = self.rest().get(1..3).unwrap_or("");
                if hex.len() != 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(self.error(
                        self.pos,
                        "invalid escape in the tag, write '%' and two hexadecimal digits",
                    ));
                }
            }
            if !is_tag_char(c) {
                break;
            }
            self.bump();
        }
        let suffix = self.slice(suffix_start, self.pos);
        if handle == "!" && suffix.is_empty() {
            return Ok("!".to_string());
        }
        let prefix = match (
            self.handles
                .iter()
                .find(|(h, _)| h == handle)
                .map(|(_, p)| p.as_str()),
            handle,
        ) {
            (Some(prefix), _) => prefix,
            (None, "!!") => CORE_PREFIX,
            (None, _) => "!",
        };
        match decode_tag(&format!("{prefix}{suffix}")) {
            Some(Ok(full)) => Ok(short_tag(&full)),
            _ => Err(self.error(start, "the escapes of the tag are not valid UTF-8")),
        }
    }

    pub(super) fn take_name(&mut self) -> &'a str {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_whitespace() || is_flow_indicator(c) {
                break;
            }
            self.bump();
        }
        self.slice(start, self.pos)
    }

    pub(super) fn finish_node(&mut self, parsed: Parsed, props: Props) -> Raw {
        let (pos, kind) = match parsed {
            Parsed::Below(mut raw) => {
                raw.anchors.extend(props.anchor.map(|(_, id)| id));
                if raw.tag.is_none() {
                    raw.tag = props.tag;
                }
                return raw;
            }
            Parsed::Node(kind, pos) => (pos, kind),
            Parsed::Scalar(s) => (
                s.pos,
                RawKind::Scalar {
                    text: s.text,
                    style: s.style,
                },
            ),
        };
        Raw {
            pos,
            tag: props.tag,
            anchors: props.anchor.map(|(_, id)| id).into_iter().collect(),
            kind,
        }
    }
}
