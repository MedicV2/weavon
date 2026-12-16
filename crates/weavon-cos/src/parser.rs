//! Objects from tokens (ISO 32000-1, 7.3).

use weavon_core::byte_source::SliceSource;

use crate::cursor::Cursor;
use crate::error::{CosError, Result, skip_damage};
use crate::lexer::{Keyword, Token, next_token};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Name, ObjRef, Object};

pub(crate) enum Parsed {
    Object(Object),
    Stream { dict: Dict, data_offset: u64 },
}

/// Parses one direct object from `bytes`. Indirect references stay
/// references, and a stream keyword after the object is an error.
///
/// # Errors
///
/// [`CosError::Malformed`] when `bytes` do not start with one object, or
/// [`CosError::Limit`] when the object passes a limit.
pub fn parse_object(bytes: &[u8], limits: &CosLimits) -> Result<Object> {
    let src = SliceSource(bytes);
    let mut cur = Cursor::new(&src, 0, limits);
    let object = Parser::new(&mut cur).object(0)?;
    let end = cur.pos();
    match next_token(&mut cur)? {
        None => Ok(object),
        Some(_) => Err(CosError::malformed(end, "more bytes follow the object")),
    }
}

pub(crate) fn parse_indirect(cur: &mut Cursor<'_>) -> Result<(ObjRef, Parsed)> {
    let start = cur.pos();
    let header = (next_token(cur)?, next_token(cur)?, next_token(cur)?);
    let (Some(Token::Int(num)), Some(Token::Int(generation)), Some(Token::Keyword(Keyword::Obj))) =
        header
    else {
        return Err(CosError::malformed(
            start,
            "an indirect object does not start with N G obj",
        ));
    };
    let r = object_ref(num, generation).ok_or_else(|| {
        CosError::malformed(start, "an object number or a generation is out of range")
    })?;
    let object = Parser::new(cur).object(0)?;
    let after = cur.pos();
    if next_token(cur)? != Some(Token::Keyword(Keyword::Stream)) {
        cur.seek(after);
        return Ok((r, Parsed::Object(object)));
    }
    let Object::Dict(dict) = object else {
        return Err(CosError::malformed(
            after,
            "a stream keyword follows an object that is not a dictionary",
        ));
    };
    let eol = cur.pos();
    if cur.peek()? == Some(b'\r') {
        cur.advance();
    }
    if cur.next()? != Some(b'\n') {
        return Err(CosError::malformed(
            eol,
            "the stream keyword is not followed by CR LF or LF",
        ));
    }
    Ok((
        r,
        Parsed::Stream {
            dict,
            data_offset: cur.pos(),
        },
    ))
}

fn object_ref(num: i64, generation: i64) -> Option<ObjRef> {
    Some(ObjRef::new(
        u32::try_from(num).ok()?,
        u16::try_from(generation).ok()?,
    ))
}

pub(crate) struct Parser<'c, 'a> {
    cur: &'c mut Cursor<'a>,
    limits: &'a CosLimits,
    entries: usize,
}

impl<'c, 'a> Parser<'c, 'a> {
    pub(crate) fn new(cur: &'c mut Cursor<'a>) -> Self {
        let limits = cur.limits();
        Parser {
            cur,
            limits,
            entries: 0,
        }
    }

    pub(crate) fn object(&mut self, depth: usize) -> Result<Object> {
        let start = self.cur.pos();
        match next_token(self.cur)? {
            Some(token) => self.value(token, start, depth),
            None => Err(CosError::malformed(
                start,
                "the input ends before an object",
            )),
        }
    }

    fn value(&mut self, token: Token, start: u64, depth: usize) -> Result<Object> {
        Ok(match token {
            Token::Int(value) => self.int_or_ref(value)?,
            Token::Real(value) => Object::Real(value),
            Token::Name(name) => Object::Name(name),
            Token::String(string) => Object::String(string),
            Token::ArrayOpen => self.array(depth + 1)?,
            Token::DictOpen => Object::Dict(self.dict(depth + 1)?),
            Token::Keyword(Keyword::True) => Object::Bool(true),
            Token::Keyword(Keyword::False) => Object::Bool(false),
            Token::Keyword(Keyword::Null) => Object::Null,
            _ => return Err(CosError::malformed(start, "a token that starts no object")),
        })
    }

    fn int_or_ref(&mut self, num: i64) -> Result<Object> {
        let after = self.cur.pos();
        if let Some(Token::Int(generation)) = self.lookahead()?
            && let Some(Token::Keyword(Keyword::R)) = self.lookahead()?
            && let Some(r) = object_ref(num, generation)
        {
            return Ok(Object::Ref(r));
        }
        self.cur.seek(after);
        Ok(Object::Int(num))
    }

    fn lookahead(&mut self) -> Result<Option<Token>> {
        skip_damage(next_token(self.cur)).map(Option::flatten)
    }

    fn enter(&mut self, depth: usize) -> Result<()> {
        if depth > self.limits.max_depth {
            return Err(CosError::Limit(Limit::Depth));
        }
        Ok(())
    }

    fn count_entry(&mut self) -> Result<()> {
        self.entries += 1;
        if self.entries > self.limits.max_entries {
            return Err(CosError::Limit(Limit::Entries));
        }
        Ok(())
    }

    fn array(&mut self, depth: usize) -> Result<Object> {
        self.enter(depth)?;
        let mut items = Vec::new();
        loop {
            let start = self.cur.pos();
            match next_token(self.cur)? {
                Some(Token::ArrayClose) => return Ok(Object::Array(items)),
                Some(token) => {
                    self.count_entry()?;
                    items.push(self.value(token, start, depth)?);
                }
                None => {
                    return Err(CosError::malformed(
                        start,
                        "an array has no closing bracket",
                    ));
                }
            }
        }
    }

    fn dict(&mut self, depth: usize) -> Result<Dict> {
        self.enter(depth)?;
        let mut entries: Vec<(Name, Object)> = Vec::new();
        loop {
            let start = self.cur.pos();
            match next_token(self.cur)? {
                Some(Token::DictClose) => return Ok(entries.into_iter().collect()),
                Some(Token::Name(key)) => {
                    self.count_entry()?;
                    let value_start = self.cur.pos();
                    let value = match next_token(self.cur)? {
                        Some(Token::DictClose) | None => {
                            return Err(CosError::malformed(
                                value_start,
                                "a dictionary key has no value",
                            ));
                        }
                        Some(token) => self.value(token, value_start, depth)?,
                    };
                    entries.push((key, value));
                }
                Some(_) => {
                    return Err(CosError::malformed(start, "a dictionary key is not a name"));
                }
                None => {
                    return Err(CosError::malformed(
                        start,
                        "a dictionary has no closing brackets",
                    ));
                }
            }
        }
    }
}
