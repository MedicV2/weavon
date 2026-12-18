//! XML event boundaries and attribute syntax for input in UTF-8.
//!
//! Callers check document structure, namespaces, and entity references.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use weavon_ast::slicing::SliceExt as _;

/// An XML event type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// An opening tag.
    Start,
    /// A tag that ends with `/>`.
    Empty,
    /// A closing tag.
    End,
    /// Character data.
    Text,
    /// A reference between `&` and `;`.
    Reference,
    /// A comment.
    Comment,
    /// A CDATA section.
    CData,
    /// A processing instruction.
    Pi,
    /// An XML declaration.
    Declaration,
    /// A document type declaration.
    Doctype,
    /// The end of the input.
    Eof,
}

/// One event and the byte range between its delimiters.
pub struct Token {
    /// The event type.
    pub kind: Kind,
    /// The event body in the input. Text includes its full range.
    pub body: Range<usize>,
}

/// A lexical error in an XML event.
#[derive(Clone, Copy, Debug)]
pub enum Error {
    /// Unknown markup after `<!`.
    Bang,
    /// A missing `>` on a tag.
    Tag,
    /// An unclosed quoted string in a tag.
    Quote(u8),
    /// A missing `-->`.
    Comment,
    /// A missing `]]>`.
    CData,
    /// A missing `?>` on a processing instruction.
    Pi,
    /// A missing `?>` on an XML declaration.
    Declaration,
    /// A missing end delimiter in a document type declaration.
    Doctype,
    /// A document type declaration without a name.
    DoctypeName,
}

impl Error {
    /// The text of the lexical error for archive readers.
    pub fn message(self) -> &'static str {
        match self {
            Self::Bang => "unknown or missed symbol in markup",
            Self::Tag => "tag not closed: `>` not found before end of input",
            Self::Quote(b'\'') => "attribute value not closed: `'` not found before end of input",
            Self::Quote(_) => "attribute value not closed: `\"` not found before end of input",
            Self::Comment => "comment not closed: `-->` not found before end of input",
            Self::CData => "CDATA not closed: `]]>` not found before end of input",
            Self::Pi => "processing instruction not closed: `?>` not found before end of input",
            Self::Declaration => "XML declaration not closed: `?>` not found before end of input",
            Self::Doctype => "DOCTYPE not closed: `>` not found before end of input",
            Self::DoctypeName => {
                "`<!DOCTYPE>` declaration does not contain a name of a document type"
            }
        }
    }
}

/// Scans XML from a byte slice so that callers can stop after the root tag.
pub struct Scanner<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Scanner<'a> {
    /// Starts at the first byte after an optional UTF-8 byte order mark.
    pub fn new(bytes: &'a [u8]) -> Self {
        let at = if bytes.starts_with(b"\xef\xbb\xbf") {
            3
        } else {
            0
        };
        Self { bytes, at }
    }

    /// Returns the current byte offset in the input.
    pub fn position(&self) -> usize {
        self.at
    }

    /// Reads one event. Offsets are valid string boundaries for UTF-8 input.
    pub fn read(&mut self) -> Result<Token, Error> {
        let start = self.at;
        let bytes = self.bytes.get(start..).unwrap_or_default();
        let (kind, head, tail, length) = match bytes.first() {
            None => (Kind::Eof, 0, 0, 0),
            Some(b'<') => match markup(bytes) {
                Ok(event) => event,
                Err(error) => {
                    self.at = self.bytes.len();
                    return Err(error);
                }
            },
            Some(b'&') => {
                let end = bytes
                    .get(1..)
                    .unwrap_or_default()
                    .iter()
                    .position(|b| matches!(b, b';' | b'<' | b'&'))
                    .map_or(bytes.len(), |at| at + 1);
                if bytes.get(end) == Some(&b';') {
                    (Kind::Reference, 1, 1, end + 1)
                } else {
                    (Kind::Text, 0, 0, end)
                }
            }
            Some(_) => {
                let end = bytes
                    .iter()
                    .position(|b| matches!(b, b'<' | b'&'))
                    .unwrap_or(bytes.len());
                (Kind::Text, 0, 0, end)
            }
        };
        self.at += length;
        let body = (start + head)..(self.at - tail);
        if kind == Kind::Doctype
            && self
                .bytes
                .get(body.clone())
                .is_some_and(|s| s.iter().all(|&b| is_space(b)))
        {
            return Err(Error::DoctypeName);
        }
        Ok(Token { kind, body })
    }
}

fn markup(bytes: &[u8]) -> Result<(Kind, usize, usize, usize), Error> {
    let (kind, head, delimiter, error) = match bytes.get(1) {
        Some(b'?') => {
            let body = bytes.get(2..).unwrap_or_default();
            let rest = body.strip_prefix(b"xml");
            let length = terminated(body, b"?>").ok_or_else(|| {
                if rest.is_some_and(|r| r.first().is_none_or(|&b| b == b'?' || is_space(b))) {
                    Error::Declaration
                } else {
                    Error::Pi
                }
            })?;
            let kind =
                if rest.is_some_and(|r| length == 5 || r.first().is_some_and(|&b| is_space(b))) {
                    Kind::Declaration
                } else {
                    Kind::Pi
                };
            return Ok((kind, 2, 2, 2 + length));
        }
        Some(b'!') if bytes.starts_with(b"<!--") => {
            (Kind::Comment, 4, b"-->".as_slice(), Error::Comment)
        }
        Some(b'!') if bytes.starts_with(b"<![CDATA[") => {
            (Kind::CData, 9, b"]]>".as_slice(), Error::CData)
        }
        Some(b'!') => {
            if !bytes
                .get(..9)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"<!DOCTYPE"))
            {
                return Err(Error::Bang);
            }
            let body = bytes.get(9..).unwrap_or_default();
            let end = doctype_end(body).ok_or(Error::Doctype)?;
            return Ok((Kind::Doctype, 9, 1, 9 + end + 1));
        }
        Some(b'/') => {
            let end = find_byte(bytes.get(2..).unwrap_or_default(), b'>').ok_or(Error::Tag)?;
            return Ok((Kind::End, 2, 1, 2 + end + 1));
        }
        _ => {
            let end = 1 + unquoted_end(bytes.get(1..).unwrap_or_default(), false)?;
            return if bytes.get(end - 1) == Some(&b'/') {
                Ok((Kind::Empty, 1, 2, end + 1))
            } else {
                Ok((Kind::Start, 1, 1, end + 1))
            };
        }
    };
    let length =
        head + terminated(bytes.get(head..).unwrap_or_default(), delimiter).ok_or(error)?;
    Ok((kind, head, delimiter.len(), length))
}

fn find_byte(bytes: &[u8], byte: u8) -> Option<usize> {
    bytes.iter().position(|&b| b == byte)
}

fn terminated(bytes: &[u8], delimiter: &[u8]) -> Option<usize> {
    bytes
        .windows(delimiter.len())
        .position(|part| part == delimiter)
        .map(|at| at + delimiter.len())
}

fn unquoted_end(bytes: &[u8], doctype_head: bool) -> Result<usize, Error> {
    let mut at = 0;
    while let Some(index) = bytes
        .get(at..)
        .unwrap_or_default()
        .iter()
        .position(|&b| matches!(b, b'>' | b'\'' | b'"') || (doctype_head && b == b'['))
    {
        at += index;
        let Some(&byte) = bytes.get(at) else {
            break;
        };
        if matches!(byte, b'>' | b'[') {
            return Ok(at);
        }
        at += 1;
        at += find_byte(bytes.get(at..).unwrap_or_default(), byte).ok_or(Error::Quote(byte))? + 1;
    }
    Err(Error::Tag)
}

fn doctype_end(bytes: &[u8]) -> Option<usize> {
    let mut at = unquoted_end(bytes, true).ok()?;
    if bytes.get(at) == Some(&b'>') {
        return Some(at);
    }
    at += 1;
    loop {
        at += bytes
            .get(at..)?
            .iter()
            .position(|b| matches!(b, b'<' | b']'))?;
        if bytes.get(at) == Some(&b']') {
            return Some(at + 1 + find_byte(bytes.get(at + 1..)?, b'>')?);
        }
        at += dtd_markup_len(bytes.get(at..)?)?;
    }
}

/// Returns the range of the internal subset, from `[` to `]`, of the
/// `<!DOCTYPE` declaration at the start of `bytes`. The keyword matches
/// without case, as in HTML. Returns `None` when the declaration has no
/// internal subset or does not end.
pub fn doctype_subset(bytes: &[u8]) -> Option<std::ops::Range<usize>> {
    const KEYWORD: &[u8] = b"<!DOCTYPE";
    if !bytes.get(..KEYWORD.len())?.eq_ignore_ascii_case(KEYWORD) {
        return None;
    }
    let body = bytes.at(KEYWORD.len()..);
    let open = unquoted_end(body, true).ok()?;
    if body.get(open) != Some(&b'[') {
        return None;
    }
    let end = doctype_end(body)?;
    let close = body.at(..end).iter().rposition(|&b| b == b']')?;
    Some(KEYWORD.len() + open..KEYWORD.len() + close + 1)
}

/// Returns the byte length of a declaration, comment, or instruction in a DTD subset.
pub fn dtd_markup_len(bytes: &[u8]) -> Option<usize> {
    if let Some(body) = bytes.strip_prefix(b"<!--") {
        return terminated(body, b"-->").map(|len| len + 4);
    }
    if let Some(body) = bytes.strip_prefix(b"<?") {
        return terminated(body, b"?>").map(|len| len + 2);
    }
    Some(1 + unquoted_end(bytes.strip_prefix(b"<")?, false).ok()? + 1)
}

/// A character reference that does not give an XML 1.0 character.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BadReference {
    /// `&#x` is not followed by hexadecimal digits only.
    Hex,
    /// `&#` is not followed by decimal digits only.
    Decimal,
    /// The number is not an XML 1.0 `Char`.
    Char,
}

impl BadReference {
    /// The text of the error.
    pub fn message(self) -> &'static str {
        match self {
            Self::Hex => "invalid hex character reference",
            Self::Decimal => "invalid decimal character reference",
            Self::Char => "invalid XML character reference",
        }
    }
}

/// Resolves the name between `&` and `;` when it is one of the five
/// predefined entities or a character reference. Returns `None` for
/// other names, which a document type declaration must declare.
pub fn predefined_or_char_reference(name: &str) -> Option<Result<char, BadReference>> {
    let ch = weavon_ast::match_name! { name,
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let value = match number.strip_prefix('x') {
                Some(hex) if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    u32::from_str_radix(hex, 16).ok()
                }
                Some(_) => return Some(Err(BadReference::Hex)),
                None if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => {
                    number.parse().ok()
                }
                None => return Some(Err(BadReference::Decimal)),
            };
            return Some(
                value
                    .and_then(char::from_u32)
                    .filter(|&ch| is_valid_xml_char(ch))
                    .ok_or(BadReference::Char),
            );
        }
    };
    Some(Ok(ch))
}

/// Tests for the XML 1.0 `Char` production.
pub fn is_valid_xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// Tests for XML 1.0 whitespace.
pub const fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

/// Splits the name from the rest of a tag or processing instruction.
pub fn split_name(raw: &str) -> (&str, &str) {
    let end = raw.bytes().position(is_space).unwrap_or(raw.len());
    raw.split_at(end)
}

/// Removes XML 1.0 whitespace from the end of a closing tag.
pub fn end_name(raw: &str) -> &str {
    raw.trim_end_matches([' ', '\t', '\n', '\r'])
}

/// Changes CR and CRLF in character data to LF.
pub fn normalize_text(text: &str) -> Cow<'_, str> {
    let Some((first, mut rest)) = text.split_once('\r') else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(first);
    loop {
        out.push('\n');
        rest = rest.strip_prefix('\n').unwrap_or(rest);
        match rest.split_once('\r') {
            Some((before, after)) => {
                out.push_str(before);
                rest = after;
            }
            None => {
                out.push_str(rest);
                return Cow::Owned(out);
            }
        }
    }
}

/// Tests for an XML 1.0 name. Callers can apply additional namespace rules.
pub fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(is_name_start)
        && chars.all(|c| {
            matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
                || is_name_start(c)
        })
}

fn is_name_start(c: char) -> bool {
    matches!(
        c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
            | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
            | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
            | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
            | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}'
    )
}

/// An attribute with a raw value. Entity references are still escaped.
pub struct Attribute<'a> {
    /// The byte offset of the name in the tag body.
    pub at: usize,
    /// The attribute name.
    pub name: &'a str,
    /// The value between the quotes.
    pub value: &'a str,
}

/// An attribute syntax error.
pub struct AttributeError {
    /// The byte offset of the attribute name.
    pub at: usize,
    /// Whether the input ended while the scanner expected `=` or a value.
    pub incomplete: bool,
}

/// Reads attributes in order. Callers can apply name and duplicate checks.
pub struct Attributes<'a> {
    raw: &'a str,
    at: usize,
    bounded: bool,
}

impl<'a> Attributes<'a> {
    /// Starts after the name in a tag body that excludes the closing delimiter.
    pub fn new(raw: &'a str, name_end: usize) -> Self {
        Self {
            raw,
            at: name_end,
            bounded: true,
        }
    }

    /// Starts after the name and reads to the tag delimiter or end of input.
    pub fn unclosed(raw: &'a str, name_end: usize) -> Self {
        Self {
            raw,
            at: name_end,
            bounded: false,
        }
    }

    /// Reads the next attribute.
    pub fn read(&mut self) -> Result<Option<Attribute<'a>>, AttributeError> {
        let bytes = self.raw.as_bytes();
        let skip_space = |at: usize| {
            let slice = bytes.get(at..).unwrap_or_default();
            at + slice
                .iter()
                .position(|&b| !is_space(b))
                .unwrap_or(slice.len())
        };
        let at = skip_space(self.at);
        let error = |incomplete| AttributeError { at, incomplete };
        match bytes.get(at) {
            None if self.bounded => return Ok(None),
            None => return Err(error(true)),
            Some(b'>' | b'/') if !self.bounded => return Ok(None),
            Some(_) => {}
        }
        if at == self.at {
            return Err(error(false));
        }
        let name_slice = bytes.get(at..).unwrap_or_default();
        let name_end = at
            + name_slice
                .iter()
                .position(|&b| {
                    is_space(b)
                        || matches!(
                            b,
                            b'/' | b'>' | b'<' | b'=' | b'"' | b'\'' | b'?' | b'!' | b'&' | b';'
                        )
                })
                .unwrap_or(name_slice.len());
        let equals = skip_space(name_end);
        if at == name_end || bytes.get(equals) != Some(&b'=') {
            return Err(error(
                !self.bounded && at != name_end && equals == bytes.len(),
            ));
        }
        let quote_at = skip_space(equals + 1);
        let quote = match bytes.get(quote_at) {
            Some(&quote @ (b'"' | b'\'')) => quote,
            None => return Err(error(!self.bounded)),
            Some(_) => return Err(error(false)),
        };
        let value_start = quote_at + 1;
        let value_end = value_start
            + find_byte(bytes.get(value_start..).unwrap_or_default(), quote)
                .ok_or_else(|| error(false))?;
        self.at = value_end + 1;
        if let Some(&next) = bytes.get(self.at)
            && !(is_space(next) || (!self.bounded && matches!(next, b'>' | b'/')))
        {
            return Err(error(false));
        }
        Ok(Some(Attribute {
            at,
            name: self.raw.get(at..name_end).unwrap_or(""),
            value: self.raw.get(value_start..value_end).unwrap_or(""),
        }))
    }
}

/// Tracks attribute names for a single tag.
pub struct AttributeNames<'a> {
    raw: &'a str,
    small: [(usize, usize); 32],
    count: usize,
    large: Option<HashMap<&'a str, usize>>,
}

impl<'a> AttributeNames<'a> {
    /// Starts with no names. Most tags need no allocation.
    pub fn new(raw: &'a str) -> Self {
        Self {
            raw,
            small: [(0, 0); 32],
            count: 0,
            large: None,
        }
    }

    /// Adds a name and returns the previous offset if the name is duplicated.
    pub fn insert(&mut self, attr: &Attribute<'a>) -> Option<usize> {
        if let Some(large) = &mut self.large {
            return large.insert(attr.name, attr.at);
        }
        for &(start, end) in self.small.get(..self.count).unwrap_or_default() {
            if self.raw.get(start..end) == Some(attr.name) {
                return Some(start);
            }
        }
        if let Some(slot) = self.small.get_mut(self.count) {
            *slot = (attr.at, attr.at + attr.name.len());
            self.count += 1;
        } else {
            let mut large = HashMap::with_capacity(self.small.len() * 2);
            for (start, end) in self.small {
                if let Some(k) = self.raw.get(start..end) {
                    large.insert(k, start);
                }
            }
            large.insert(attr.name, attr.at);
            self.large = Some(large);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{BadReference, predefined_or_char_reference};

    #[test]
    fn resolves_predefined_entities_and_character_references() {
        let cases = [
            ("amp", Some(Ok('&'))),
            ("apos", Some(Ok('\''))),
            ("#65", Some(Ok('A'))),
            ("#x1F600", Some(Ok('\u{1F600}'))),
            ("#xZZ", Some(Err(BadReference::Hex))),
            ("#x", Some(Err(BadReference::Hex))),
            ("#X41", Some(Err(BadReference::Decimal))),
            ("#", Some(Err(BadReference::Decimal))),
            ("#0", Some(Err(BadReference::Char))),
            ("#xD800", Some(Err(BadReference::Char))),
            ("#xFFFE", Some(Err(BadReference::Char))),
            ("#99999999999", Some(Err(BadReference::Char))),
            ("eacute", None),
            ("AMP", None),
        ];
        for (name, expected) in cases {
            assert_eq!(predefined_or_char_reference(name), expected, "&{name};");
        }
    }
}
