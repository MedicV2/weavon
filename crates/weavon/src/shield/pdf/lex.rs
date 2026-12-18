//! The tokens and objects of PDF syntax (ISO 32000-1, clauses 7.2 and 7.3).

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Object {
    Null,
    Bool(bool),
    Number(f64),
    Name(String),
    String(Vec<u8>),
    Array(Vec<Object>),
    Dict(Dict),
    Ref(u32),
    Stream(Dict, usize, usize),
}

pub(super) type Dict = Vec<(String, Object)>;

impl Object {
    pub(super) fn dict(&self) -> Option<&Dict> {
        match self {
            Object::Dict(dict) | Object::Stream(dict, _, _) => Some(dict),
            _ => None,
        }
    }

    pub(super) fn name(&self) -> Option<&str> {
        match self {
            Object::Name(name) => Some(name),
            _ => None,
        }
    }

    pub(super) fn number(&self) -> Option<f64> {
        match self {
            Object::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub(super) fn array(&self) -> Option<&[Object]> {
        match self {
            Object::Array(items) => Some(items),
            _ => None,
        }
    }
}

pub(super) fn get<'d>(dict: &'d Dict, key: &str) -> Option<&'d Object> {
    dict.iter()
        .rev()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Token {
    Object(Object),
    Keyword(String),
}

/// A comment and the offset of its first byte after `%`.
pub(super) type Comment = (usize, Vec<u8>);

pub(super) struct Lexer<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) at: usize,
    pub(super) max_depth: usize,
    pub(super) comments: Vec<Comment>,
    /// Tells if an array or a dictionary nests deeper than `max_depth`, so
    /// the lexer read it as `null`.
    pub(super) too_deep: bool,
}

pub(super) fn is_white(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

pub(super) fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

impl<'a> Lexer<'a> {
    pub(super) fn new(bytes: &'a [u8], at: usize, max_depth: usize) -> Self {
        Lexer {
            bytes,
            at,
            max_depth,
            comments: Vec::new(),
            too_deep: false,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    pub(super) fn skip_white(&mut self) {
        while let Some(byte) = self.peek() {
            if is_white(byte) {
                self.at += 1;
            } else if byte == b'%' {
                let start = self.at + 1;
                while self
                    .peek()
                    .is_some_and(|byte| byte != b'\n' && byte != b'\r')
                {
                    self.at += 1;
                }
                if let Some(comment) = self.bytes.get(start..self.at) {
                    self.comments.push((start, comment.to_vec()));
                }
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &'a [u8] {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|byte| !is_white(byte) && !is_delimiter(byte))
        {
            self.at += 1;
        }
        self.bytes.get(start..self.at).unwrap_or(&[])
    }

    pub(super) fn token(&mut self) -> Option<Token> {
        self.token_at(0)
    }

    fn token_at(&mut self, depth: usize) -> Option<Token> {
        self.skip_white();
        let byte = self.peek()?;
        let object = match byte {
            b'/' => {
                self.at += 1;
                Object::Name(self.name())
            }
            b'(' => {
                self.at += 1;
                Object::String(self.literal())
            }
            b'<' if self.bytes.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                return Some(Token::Object(self.dict(depth)));
            }
            b'<' => {
                self.at += 1;
                Object::String(self.hex())
            }
            b'[' => {
                self.at += 1;
                return Some(Token::Object(self.array(depth)));
            }
            b']' | b'>' | b')' | b'{' | b'}' => {
                self.at += 1;
                return Some(Token::Keyword(char::from(byte).to_string()));
            }
            _ => {
                let word = self.word();
                if word.is_empty() {
                    self.at += 1;
                    return Some(Token::Keyword(String::new()));
                }
                let text = String::from_utf8_lossy(word);
                weavon_ast::match_name! { text.as_ref(),
                    "true" => Object::Bool(true),
                    "false" => Object::Bool(false),
                    "null" => Object::Null,
                    _ => match text.parse::<f64>() {
                        Ok(value)
                            if text
                                .bytes()
                                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+')) =>
                        {
                            Object::Number(value)
                        }
                        _ => return Some(Token::Keyword(text.into_owned())),
                    },
                }
            }
        };
        Some(Token::Object(object))
    }

    fn name(&mut self) -> String {
        let raw = self.word();
        let mut out = Vec::with_capacity(raw.len());
        let mut index = 0;
        while let Some(&byte) = raw.get(index) {
            let escaped = (byte == b'#')
                .then(|| raw.get(index + 1..index + 3))
                .flatten()
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            match escaped {
                Some(value) => {
                    out.push(value);
                    index += 3;
                }
                None => {
                    out.push(byte);
                    index += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn literal(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut depth = 0usize;
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' if depth == 0 => break,
                b')' => {
                    depth -= 1;
                    out.push(byte);
                }
                b'\\' => self.escape(&mut out),
                _ => out.push(byte),
            }
        }
        out
    }

    fn escape(&mut self, out: &mut Vec<u8>) {
        let Some(byte) = self.peek() else {
            return;
        };
        self.at += 1;
        match byte {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'\r' => {
                if self.peek() == Some(b'\n') {
                    self.at += 1;
                }
            }
            b'\n' => {}
            b'0'..=b'7' => {
                let mut value = u32::from(byte - b'0');
                for _ in 0..2 {
                    match self.peek() {
                        Some(digit @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(digit - b'0');
                            self.at += 1;
                        }
                        _ => break,
                    }
                }
                out.push(u8::try_from(value & 0xFF).unwrap_or(0));
            }
            other => out.push(other),
        }
    }

    fn hex(&mut self) -> Vec<u8> {
        let mut digits = Vec::new();
        while let Some(byte) = self.peek() {
            self.at += 1;
            if byte == b'>' {
                break;
            }
            if let Some(value) = char::from(byte).to_digit(16) {
                digits.push(u8::try_from(value).unwrap_or(0));
            }
        }
        if digits.len() % 2 == 1 {
            digits.push(0);
        }
        digits
            .chunks(2)
            .map(|pair| pair.first().copied().unwrap_or(0) * 16 + pair.get(1).copied().unwrap_or(0))
            .collect()
    }

    fn array(&mut self, depth: usize) -> Object {
        if depth >= self.max_depth {
            self.too_deep = true;
            return Object::Null;
        }
        let mut items = Vec::new();
        loop {
            match self.token_at(depth + 1) {
                None => break,
                Some(Token::Keyword(word)) if word == "]" => break,
                Some(Token::Keyword(word)) if word == "R" => fold_reference(&mut items),
                Some(Token::Keyword(_)) => {}
                Some(Token::Object(object)) => items.push(object),
            }
        }
        Object::Array(items)
    }

    fn dict(&mut self, depth: usize) -> Object {
        if depth >= self.max_depth {
            self.too_deep = true;
            return Object::Null;
        }
        let mut items: Vec<Object> = Vec::new();
        loop {
            self.skip_white();
            if self.bytes.get(self.at..self.at + 2) == Some(b">>") {
                self.at += 2;
                break;
            }
            match self.token_at(depth + 1) {
                None => break,
                Some(Token::Keyword(word)) if word == "R" => fold_reference(&mut items),
                Some(Token::Keyword(_)) => {}
                Some(Token::Object(object)) => items.push(object),
            }
        }
        let mut dict = Dict::new();
        let mut items = items.into_iter();
        while let Some(key) = items.next() {
            if let (Object::Name(key), Some(value)) = (key, items.next()) {
                dict.push((key, value));
            }
        }
        Object::Dict(dict)
    }

    pub(super) fn object(&mut self) -> Option<Object> {
        let Token::Object(first) = self.token()? else {
            return None;
        };
        let before = self.at;
        match first {
            Object::Dict(dict) => match self.token() {
                Some(Token::Keyword(word)) if word == "stream" => Some(self.stream(dict)),
                _ => {
                    self.at = before;
                    Some(Object::Dict(dict))
                }
            },
            Object::Number(number) => {
                let reference = match (self.token(), self.token()) {
                    (Some(Token::Object(Object::Number(_))), Some(Token::Keyword(word)))
                        if word == "R" =>
                    {
                        whole(number).and_then(|number| u32::try_from(number).ok())
                    }
                    _ => None,
                };
                match reference {
                    Some(number) => Some(Object::Ref(number)),
                    None => {
                        self.at = before;
                        Some(Object::Number(number))
                    }
                }
            }
            other => Some(other),
        }
    }

    fn stream(&mut self, dict: Dict) -> Object {
        if self.peek() == Some(b'\r') {
            self.at += 1;
        }
        if self.peek() == Some(b'\n') {
            self.at += 1;
        }
        let start = self.at;
        let declared = get(&dict, "Length")
            .and_then(Object::number)
            .and_then(whole)
            .map(|length| start.saturating_add(length))
            .filter(|end| {
                let mut probe = *end;
                while self.bytes.get(probe).copied().is_some_and(is_white) {
                    probe += 1;
                }
                self.bytes.get(probe..probe + 9) == Some(b"endstream")
            });
        let end = declared.unwrap_or_else(|| {
            let found =
                super::find_from(self.bytes, start, b"endstream").unwrap_or(self.bytes.len());
            let mut end = found;
            if end > start && self.bytes.get(end - 1) == Some(&b'\n') {
                end -= 1;
            }
            if end > start && self.bytes.get(end - 1) == Some(&b'\r') {
                end -= 1;
            }
            end
        });
        self.at = super::find_from(self.bytes, end, b"endstream")
            .map_or(self.bytes.len(), |found| found + 9);
        Object::Stream(dict, start, end)
    }
}

pub(super) fn whole(value: f64) -> Option<usize> {
    (value >= 0.0 && value.fract() == 0.0 && value <= f64::from(u32::MAX)).then_some(value as usize)
}

fn fold_reference(items: &mut Vec<Object>) {
    if items.len() < 2 {
        return;
    }
    let generation = items.pop();
    let number = items.pop();
    if let (Some(Object::Number(number)), Some(Object::Number(_))) = (number, generation)
        && let Some(number) = whole(number).and_then(|number| u32::try_from(number).ok())
    {
        items.push(Object::Ref(number));
    }
}
