//! The PDF object syntax: the lexer and the object parser.
//!
//! The lexer turns bytes into tokens. The parser turns tokens into
//! [`Object`] values. The parser limits the nesting depth of arrays and
//! dictionaries, so hostile input cannot overflow the stack.

use std::ops::Range;
use std::rc::Rc;

use weavon_core::Error;

use crate::{BoxError, PdfResult as Result};

/// A PDF dictionary. The keys are names without the leading slash, kept sorted.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Dict(Vec<(String, Object)>);

impl Dict {
    pub(crate) fn new() -> Self {
        Self(Vec::new())
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Object> {
        let idx = self.0.binary_search_by(|(k, _)| k.as_str().cmp(key)).ok()?;
        self.0.get(idx).map(|(_, v)| v)
    }

    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.0
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .is_ok()
    }

    pub(crate) fn insert(&mut self, key: String, value: Object) -> Option<Object> {
        match self.0.binary_search_by(|(k, _)| k.as_str().cmp(&key)) {
            Ok(idx) => Some(std::mem::replace(&mut self.0[idx].1, value)),
            Err(idx) => {
                self.0.insert(idx, (key, value));
                None
            }
        }
    }

    pub(crate) fn insert_if_absent(&mut self, key: String, value: Object) {
        if !self.contains_key(&key) {
            self.insert(key, value);
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &Object)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut Object)> {
        self.0.iter_mut().map(|(key, value)| (key.as_str(), value))
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &Object> {
        self.0.iter().map(|(_, v)| v)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl IntoIterator for Dict {
    type Item = (String, Object);
    type IntoIter = std::vec::IntoIter<(String, Object)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl Extend<(String, Object)> for Dict {
    fn extend<T: IntoIterator<Item = (String, Object)>>(&mut self, iter: T) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

#[cfg(test)]
impl std::ops::Index<&str> for Dict {
    type Output = Object;

    fn index(&self, key: &str) -> &Self::Output {
        let idx = self
            .0
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .unwrap_or_else(|_| panic!("missing key {key}"));
        &self.0[idx].1
    }
}

impl<'a> IntoIterator for &'a Dict {
    type Item = (&'a String, &'a Object);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'a, (String, Object)>,
        fn(&'a (String, Object)) -> (&'a String, &'a Object),
    >;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

/// A stream: its dictionary and the byte range of its raw data in the file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stream {
    pub(crate) dict: Rc<Dict>,
    pub(crate) data: Range<usize>,
    /// The object number and the generation of a stream in an encrypted
    /// file. They give the key of its data.
    pub(crate) crypt: Option<(u32, u16)>,
}

/// One PDF object.
///
/// Names, strings, arrays, dictionaries and streams share their data
/// through [`Rc`], so a copy of an object is a pointer copy. The object cache, the
/// inherited page attributes and each lookup of a resource dictionary
/// copy objects often, and a copy must not grow with the object size.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Object {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Name(Rc<str>),
    Str(Rc<[u8]>),
    Array(Rc<[Object]>),
    Dict(Rc<Dict>),
    /// An indirect reference: the object number and the generation.
    Ref(u32, u16),
    Stream(Rc<Stream>),
}

impl Object {
    pub(crate) fn as_i64(&self) -> Option<i64> {
        match self {
            Object::Int(value) => Some(*value),
            Object::Real(value) if value.is_finite() => Some(*value as i64),
            _ => None,
        }
    }

    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Object::Int(value) => Some(*value as f64),
            Object::Real(value) if value.is_finite() => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn as_name(&self) -> Option<&str> {
        match self {
            Object::Name(name) => Some(name),
            _ => None,
        }
    }

    pub(crate) fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Object::Str(bytes) => Some(bytes),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[Object]> {
        match self {
            Object::Array(items) => Some(items),
            _ => None,
        }
    }

    /// Returns the dictionary of a dictionary or of a stream.
    pub(crate) fn as_dict(&self) -> Option<&Dict> {
        self.shared_dict().map(|dict| &**dict)
    }

    /// Returns the shared dictionary of a dictionary or of a stream.
    pub(crate) fn shared_dict(&self) -> Option<&Rc<Dict>> {
        match self {
            Object::Dict(dict) => Some(dict),
            Object::Stream(stream) => Some(&stream.dict),
            _ => None,
        }
    }

    /// Returns the object number of an indirect reference.
    pub(crate) fn ref_id(&self) -> Option<u32> {
        match self {
            Object::Ref(id, _) => Some(*id),
            _ => None,
        }
    }

    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Object::Null)
    }
}

/// Returns a parse error with a message.
pub(crate) fn parse_error(message: impl Into<String>) -> BoxError {
    parse_error_str(&message.into())
}

#[cold]
#[inline(never)]
fn parse_error_str(message: &str) -> BoxError {
    BoxError(Box::new(Error::Parse(
        weavon_ast::join_text!("PDF: ", message).into(),
    )))
}

/// One token of PDF syntax.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token<'a> {
    Int(i64),
    Real(f64),
    Name(String),
    Str(Vec<u8>),
    ArrayOpen,
    ArrayClose,
    DictOpen,
    DictClose,
    /// A bare word, such as `obj`, `R`, `true` or a content operator.
    Keyword(&'a [u8]),
}

pub(crate) fn is_white(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

pub(crate) fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn is_regular(byte: u8) -> bool {
    !is_white(byte) && !is_delimiter(byte)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The lexer. Each call to [`Lexer::next`] moves `pos` forward by at least
/// one byte or returns `None` at the end.
pub(crate) struct Lexer<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) pos: usize,
    /// The number of tokens that the lexer returned, the tokens inside
    /// arrays and dictionaries included.
    pub(crate) tokens: usize,
    /// The largest value of `tokens`. After it, [`Lexer::next`] returns an
    /// error, also inside an array.
    pub(crate) max_tokens: usize,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(data: &'a [u8], pos: usize) -> Self {
        Lexer {
            data,
            pos,
            tokens: 0,
            max_tokens: usize::MAX,
        }
    }

    /// Returns `true` when the lexer stopped at `max_tokens`.
    pub(crate) fn at_token_limit(&self) -> bool {
        self.tokens >= self.max_tokens
    }

    /// Skips white space and comments.
    pub(crate) fn skip_white(&mut self) {
        while let Some(&byte) = self.data.get(self.pos) {
            if is_white(byte) {
                self.pos += 1;
            } else if byte == b'%' {
                while let Some(&byte) = self.data.get(self.pos) {
                    if byte == b'\n' || byte == b'\r' {
                        break;
                    }
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    /// Returns the next token, or `None` at the end of the data.
    pub(crate) fn next(&mut self) -> Result<Option<Token<'a>>> {
        if self.at_token_limit() {
            return Err(parse_error("the data has more tokens than the limit"));
        }
        self.skip_white();
        let Some(&byte) = self.data.get(self.pos) else {
            return Ok(None);
        };
        let next = self.data.get(self.pos + 1).copied();
        let token = match byte {
            b'[' => {
                self.pos += 1;
                Token::ArrayOpen
            }
            b']' => {
                self.pos += 1;
                Token::ArrayClose
            }
            b'<' if next == Some(b'<') => {
                self.pos += 2;
                Token::DictOpen
            }
            b'>' if next == Some(b'>') => {
                self.pos += 2;
                Token::DictClose
            }
            b'<' => Token::Str(self.hex_string()?),
            b'(' => Token::Str(self.literal_string()?),
            b'/' => Token::Name(self.name()),
            b'+' | b'-' | b'.' | b'0'..=b'9' => self.number(),
            _ if is_regular(byte) => {
                let start = self.pos;
                while self.data.get(self.pos).is_some_and(|&b| is_regular(b)) {
                    self.pos += 1;
                }
                Token::Keyword(self.data.get(start..self.pos).unwrap_or_default())
            }
            _ => {
                // A stray delimiter such as `)`, `>`, `{` or `}`.
                self.pos += 1;
                Token::Keyword(self.data.get(self.pos - 1..self.pos).unwrap_or_default())
            }
        };
        self.tokens += 1;
        Ok(Some(token))
    }

    fn number(&mut self) -> Token<'a> {
        let start = self.pos;
        if matches!(self.data.get(self.pos), Some(b'+' | b'-')) {
            self.pos += 1;
        }
        let mut real = false;
        while let Some(&byte) = self.data.get(self.pos) {
            match byte {
                b'0'..=b'9' => self.pos += 1,
                b'.' if !real => {
                    real = true;
                    self.pos += 1;
                }
                _ => break,
            }
        }
        let text = self
            .data
            .get(start..self.pos)
            .and_then(|b| std::str::from_utf8(b).ok())
            .unwrap_or("0");
        if !real && let Ok(value) = text.parse::<i64>() {
            return Token::Int(value);
        }
        let value = weavon_ast::match_name! { text,
            "" | "+" | "-" | "." | "+." | "-." => 0.0,
            _ => text.parse::<f64>().unwrap_or(0.0),
        };
        // An integer that does not fit in `i64` stays a real number.
        if real || text.chars().any(|c| c.is_ascii_digit()) {
            Token::Real(value)
        } else {
            Token::Int(0)
        }
    }

    fn name(&mut self) -> String {
        self.pos += 1;
        let mut out = Vec::new();
        while let Some(&byte) = self.data.get(self.pos) {
            if !is_regular(byte) {
                break;
            }
            if byte == b'#'
                && let (Some(high), Some(low)) = (
                    self.data.get(self.pos + 1).copied().and_then(hex_value),
                    self.data.get(self.pos + 2).copied().and_then(hex_value),
                )
            {
                out.push(high << 4 | low);
                self.pos += 3;
                continue;
            }
            out.push(byte);
            self.pos += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    pub(crate) fn hex_string(&mut self) -> Result<Vec<u8>> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut high: Option<u8> = None;
        loop {
            let Some(&byte) = self.data.get(self.pos) else {
                return Err(parse_error("unterminated hexadecimal string"));
            };
            self.pos += 1;
            if byte == b'>' {
                break;
            }
            let Some(value) = hex_value(byte) else {
                continue;
            };
            match high.take() {
                Some(first) => out.push(first << 4 | value),
                None => high = Some(value),
            }
        }
        if let Some(first) = high {
            out.push(first << 4);
        }
        Ok(out)
    }

    pub(crate) fn literal_string(&mut self) -> Result<Vec<u8>> {
        self.pos += 1;
        let mut out = Vec::new();
        let mut depth = 1usize;
        loop {
            let Some(&byte) = self.data.get(self.pos) else {
                return Err(parse_error("unterminated literal string"));
            };
            self.pos += 1;
            match byte {
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(byte);
                }
                b'\\' => self.escape(&mut out),
                b'\r' => {
                    if self.data.get(self.pos) == Some(&b'\n') {
                        self.pos += 1;
                    }
                    out.push(b'\n');
                }
                _ => out.push(byte),
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u8>) {
        let Some(&byte) = self.data.get(self.pos) else {
            return;
        };
        self.pos += 1;
        match byte {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'0'..=b'7' => {
                let mut value = u32::from(byte - b'0');
                for _ in 0..2 {
                    match self.data.get(self.pos) {
                        Some(&digit @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(digit - b'0');
                            self.pos += 1;
                        }
                        _ => break,
                    }
                }
                out.push((value & 0xFF) as u8);
            }
            b'\r' => {
                if self.data.get(self.pos) == Some(&b'\n') {
                    self.pos += 1;
                }
            }
            b'\n' => {}
            other => out.push(other),
        }
    }
}

/// The object parser.
pub(crate) struct Parser<'a> {
    pub(crate) lexer: Lexer<'a>,
    max_depth: usize,
}

impl<'a> Parser<'a> {
    pub(crate) fn new(data: &'a [u8], pos: usize, max_depth: usize) -> Self {
        Parser {
            lexer: Lexer::new(data, pos),
            max_depth,
        }
    }

    /// Parses the next object. The end of the data is an error.
    pub(crate) fn object(&mut self) -> Result<Object> {
        match self.lexer.next()? {
            Some(token) => self.object_from(token, 0),
            None => Err(parse_error("unexpected end of data")),
        }
    }

    /// Parses an object that starts with `token`.
    pub(crate) fn object_from(&mut self, token: Token<'a>, depth: usize) -> Result<Object> {
        Ok(match token {
            Token::Int(value) => self.maybe_reference(value),
            Token::Real(value) => Object::Real(value),
            Token::Name(name) => Object::Name(name.into()),
            Token::Str(bytes) => Object::Str(bytes.into()),
            Token::ArrayOpen => {
                self.check_depth(depth)?;
                let mut items = Vec::new();
                loop {
                    match self.lexer.next()? {
                        None => return Err(parse_error("unterminated array")),
                        Some(Token::ArrayClose) => break,
                        Some(token) => items.push(self.object_from(token, depth + 1)?),
                    }
                }
                Object::Array(items.into())
            }
            Token::DictOpen => {
                self.check_depth(depth)?;
                Object::Dict(Rc::new(self.dict_body(depth)?))
            }
            Token::Keyword(b"true") => Object::Bool(true),
            Token::Keyword(b"false") => Object::Bool(false),
            Token::Keyword(b"null") => Object::Null,
            Token::Keyword(word) => {
                return Err(parse_error(weavon_ast::join_text!(
                    "unexpected keyword `",
                    String::from_utf8_lossy(&word[..word.len().min(32)]),
                    "`"
                )));
            }
            Token::ArrayClose | Token::DictClose => {
                return Err(parse_error("unexpected closing delimiter"));
            }
        })
    }

    fn check_depth(&self, depth: usize) -> Result<()> {
        if depth >= self.max_depth {
            return Err(parse_error(weavon_ast::join_text!(
                "objects nest deeper than ",
                self.max_depth,
                " levels"
            )));
        }
        Ok(())
    }

    fn dict_body(&mut self, depth: usize) -> Result<Dict> {
        let mut dict = Dict::new();
        loop {
            let key = match self.lexer.next()? {
                None => return Err(parse_error("unterminated dictionary")),
                Some(Token::DictClose) => break,
                Some(Token::Name(key)) => key,
                // A key that is not a name: skip it.
                Some(_) => continue,
            };
            match self.lexer.next()? {
                None => return Err(parse_error("unterminated dictionary")),
                Some(Token::DictClose) => break,
                Some(token) => {
                    let value = self.object_from(token, depth + 1)?;
                    dict.insert(key, value);
                }
            }
        }
        Ok(dict)
    }

    /// Reads `n g R` as a reference. Any other input after the first
    /// integer stays unread.
    fn maybe_reference(&mut self, value: i64) -> Object {
        let save = self.lexer.pos;
        if let Ok(id) = u32::try_from(value)
            && let Ok(Some(Token::Int(generation))) = self.lexer.next()
            && let Ok(generation) = u16::try_from(generation)
            && let Ok(Some(Token::Keyword(b"R"))) = self.lexer.next()
        {
            return Object::Ref(id, generation);
        }
        self.lexer.pos = save;
        Object::Int(value)
    }
}

/// Returns the first position of `needle` in `haystack` at or after `from`.
pub(crate) fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|index| index + from)
}

/// Returns the last position of `needle` in `haystack`.
pub(crate) fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &[u8]) -> Result<Object> {
        Parser::new(text, 0, 16).object()
    }

    #[test]
    fn parses_each_object_kind() {
        let object = parse(
            b"<< /A 1 /B -2.5 /C (a\\(b\\)\\101\\n) /D <48 6 > /E [true false null] /F 3 0 R /G#20H /x >>",
        )
        .unwrap();
        let dict = object.as_dict().unwrap();
        assert_eq!(dict["A"], Object::Int(1));
        assert_eq!(dict["B"], Object::Real(-2.5));
        assert_eq!(dict["C"], Object::Str(b"a(b)A\n".as_slice().into()));
        assert_eq!(dict["D"], Object::Str([0x48, 0x60].as_slice().into()));
        assert_eq!(
            dict["E"],
            Object::Array(vec![Object::Bool(true), Object::Bool(false), Object::Null].into())
        );
        assert_eq!(dict["F"], Object::Ref(3, 0));
        assert_eq!(dict["G H"], Object::Name("x".into()));
    }

    #[test]
    fn balanced_parentheses_stay_in_literal_strings() {
        assert_eq!(
            parse(b"(a (b) c)").unwrap(),
            Object::Str(b"a (b) c".as_slice().into())
        );
    }

    #[test]
    fn rejects_deep_nesting_and_unterminated_input() {
        let deep = "[".repeat(100) + &"]".repeat(100);
        assert!(parse(deep.as_bytes()).is_err());
        assert!(parse(b"(abc").is_err());
        assert!(parse(b"<< /A [1 2").is_err());
    }

    #[test]
    fn integers_without_r_stay_integers() {
        let object = parse(b"[1 0 2 0 R 5]").unwrap();
        assert_eq!(
            object,
            Object::Array(
                vec![
                    Object::Int(1),
                    Object::Int(0),
                    Object::Ref(2, 0),
                    Object::Int(5)
                ]
                .into()
            )
        );
    }
}
