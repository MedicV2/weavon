use super::*;
use crate::PdfResult;
use crate::reader::parser::Lexer;

impl ImportedPage {
    /// Writes an object as PDF syntax. `ids` has the object number of each
    /// local number.
    pub(in super::super) fn serialize(&self, obj: &Obj, ids: &[u32]) -> String {
        let mut out = String::new();
        write_obj(&mut out, obj, ids, &[]);
        out
    }

    /// Writes a stream dictionary with a new `/Length`.
    pub(in super::super) fn serialize_dict(
        &self,
        obj: &Obj,
        ids: &[u32],
        length: Option<usize>,
    ) -> String {
        serialize_dict_with_length(obj, ids, &[], length)
    }
}

pub(super) fn serialize_dict_with_length(
    obj: &Obj,
    ids: &[u32],
    page_ids: &[u32],
    length: Option<usize>,
) -> String {
    let mut out = String::from("<<");
    if let Some(length) = length {
        let _ = write!(out, " /Length {length}");
    }
    if let Obj::Dict(entries) = obj {
        for (key, value) in entries {
            if length.is_some() && key == b"Length" {
                continue;
            }
            out.push(' ');
            write_name(&mut out, key);
            out.push(' ');
            write_obj(&mut out, value, ids, page_ids);
        }
    }
    out.push_str(" >>");
    out
}

pub(super) fn write_name(out: &mut String, name: &[u8]) {
    out.push('/');
    for &byte in name {
        if (0x21..=0x7E).contains(&byte) && !b"()<>[]{}/%#".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "#{byte:02X}");
        }
    }
}

pub(super) fn write_obj(out: &mut String, obj: &Obj, ids: &[u32], page_ids: &[u32]) {
    match obj {
        Obj::Null => out.push_str("null"),
        Obj::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Obj::Num(text) => out.push_str(text),
        Obj::Name(name) => write_name(out, name),
        Obj::Str(bytes) => {
            out.push('<');
            for byte in bytes {
                let _ = write!(out, "{byte:02X}");
            }
            out.push('>');
        }
        Obj::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                write_obj(out, item, ids, page_ids);
            }
            out.push(']');
        }
        Obj::Dict(entries) => {
            out.push_str("<<");
            for (key, value) in entries {
                out.push(' ');
                write_name(out, key);
                out.push(' ');
                write_obj(out, value, ids, page_ids);
            }
            out.push_str(" >>");
        }
        Obj::Ref(local) => match ids.get(*local as usize) {
            Some(id) => {
                let _ = write!(out, "{id} 0 R");
            }
            None => out.push_str("null"),
        },
        Obj::PageRef(page_idx) => match page_ids.get(*page_idx) {
            Some(id) => {
                let _ = write!(out, "{id} 0 R");
            }
            None => out.push_str("null"),
        },
    }
}

/// The parser over the file bytes.
pub(super) struct Parser<'a> {
    pub(super) data: &'a [u8],
    pub(super) pos: usize,
}

impl<'a> Parser<'a> {
    pub(super) fn new(data: &'a [u8], pos: usize) -> Self {
        Parser { data, pos }
    }

    pub(super) fn skip_white(&mut self) {
        while let Some(&byte) = self.data.get(self.pos) {
            if is_white(byte) {
                self.pos += 1;
            } else if byte == b'%' {
                while self
                    .data
                    .get(self.pos)
                    .is_some_and(|b| *b != b'\n' && *b != b'\r')
                {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    pub(super) fn word(&mut self) -> &'a [u8] {
        let start = self.pos;
        while self
            .data
            .get(self.pos)
            .is_some_and(|b| !is_white(*b) && !is_delimiter(*b))
        {
            self.pos += 1;
        }
        self.data.get(start..self.pos).unwrap_or_default()
    }

    /// Reads an unsigned integer at the current position without moving
    /// past anything else.
    pub(super) fn integer_ahead(&self, at: usize) -> Option<(u32, usize)> {
        let mut end = at;
        while self.data.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        let text = std::str::from_utf8(self.data.get(at..end)?).ok()?;
        Some((text.parse().ok()?, end))
    }

    pub(super) fn object(&mut self, depth: usize) -> IResult<Obj> {
        if depth > MAX_DEPTH {
            return Err("the objects nest too deeply".into());
        }
        self.skip_white();
        let Some(&byte) = self.data.get(self.pos) else {
            return Err("the file ends in an object".into());
        };
        match byte {
            b'/' => {
                self.pos += 1;
                let raw = self.word();
                Ok(Obj::Name(unescape_name(raw)))
            }
            b'(' => self.string(Lexer::literal_string),
            b'<' if self.data.get(self.pos + 1) == Some(&b'<') => {
                self.pos += 2;
                let mut entries = Vec::new();
                loop {
                    self.skip_white();
                    match self.data.get(self.pos) {
                        Some(b'>') => {
                            self.pos += 2;
                            return Ok(Obj::Dict(entries));
                        }
                        Some(b'/') => {
                            self.pos += 1;
                            let key = unescape_name(self.word());
                            let value = self.object(depth + 1)?;
                            entries.push((key, value));
                        }
                        _ => return Err("a dictionary key is not a name".into()),
                    }
                }
            }
            b'<' => self.string(Lexer::hex_string),
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_white();
                    match self.data.get(self.pos) {
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(Obj::Array(items));
                        }
                        None => return Err("the file ends in an array".into()),
                        _ => items.push(self.object(depth + 1)?),
                    }
                }
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                let start = self.pos;
                let word = self.word();
                let text = std::str::from_utf8(word).map_err(|_| "a bad number")?;
                if text.parse::<f64>().is_err() {
                    return Err(weavon_ast::join_text!("a bad number at byte ", start).into());
                }
                // An integer pair before `R` is a reference.
                if let Ok(number) = text.parse::<u32>() {
                    let mut ahead = Parser::new(self.data, self.pos);
                    ahead.skip_white();
                    if let Some((_, end)) = ahead.integer_ahead(ahead.pos) {
                        ahead.pos = end;
                        ahead.skip_white();
                        if ahead.data.get(ahead.pos) == Some(&b'R')
                            && ahead
                                .data
                                .get(ahead.pos + 1)
                                .is_none_or(|b| is_white(*b) || is_delimiter(*b))
                        {
                            self.pos = ahead.pos + 1;
                            return Ok(Obj::Ref(number));
                        }
                    }
                }
                Ok(Obj::Num(text.to_owned()))
            }
            _ => match self.word() {
                b"true" => Ok(Obj::Bool(true)),
                b"false" => Ok(Obj::Bool(false)),
                b"null" => Ok(Obj::Null),
                _ => Err(weavon_ast::join_text!("an unexpected token at byte ", self.pos).into()),
            },
        }
    }

    fn string(&mut self, read: fn(&mut Lexer<'a>) -> PdfResult<Vec<u8>>) -> IResult<Obj> {
        let mut lexer = Lexer::new(self.data, self.pos);
        let bytes = read(&mut lexer).map_err(|_| "the file ends in a string")?;
        self.pos = lexer.pos;
        Ok(Obj::Str(bytes))
    }
}

pub(super) fn unescape_name(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        if raw[index] == b'#'
            && let Some(hex) = raw.get(index + 1..index + 3)
            && let Ok(value) = u8::from_str_radix(&String::from_utf8_lossy(hex), 16)
        {
            out.push(value);
            index += 3;
            continue;
        }
        out.push(raw[index]);
        index += 1;
    }
    out
}
