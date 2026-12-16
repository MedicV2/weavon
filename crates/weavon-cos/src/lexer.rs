//! The tokens of the PDF syntax (ISO 32000-1, 7.2 and 7.3).

use crate::cursor::Cursor;
use crate::error::{CosError, Result};
use crate::limits::{CosLimits, Limit};
use crate::object::{Name, PdfString};
use crate::serialize::MAX_NUMBER_LEN;

const MAX_KEYWORD_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token {
    Int(i64),
    Real(f64),
    Name(Name),
    String(PdfString),
    ArrayOpen,
    ArrayClose,
    DictOpen,
    DictClose,
    Keyword(Keyword),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keyword {
    True,
    False,
    Null,
    R,
    Obj,
    EndObj,
    Stream,
    EndStream,
    Xref,
    Trailer,
    StartXref,
    InUse,
    Free,
    Other,
}

pub(crate) fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b'\0' | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

pub(crate) fn is_regular(byte: u8) -> bool {
    !is_whitespace(byte) && !is_delimiter(byte)
}

pub(crate) fn skip_space(cur: &mut Cursor<'_>) -> Result<()> {
    while let Some(byte) = cur.peek()? {
        if is_whitespace(byte) {
            cur.advance();
        } else if byte == b'%' {
            while let Some(byte) = cur.peek()? {
                if byte == b'\r' || byte == b'\n' {
                    break;
                }
                cur.advance();
            }
        } else {
            break;
        }
    }
    Ok(())
}

pub(crate) fn next_token(cur: &mut Cursor<'_>) -> Result<Option<Token>> {
    let limits = cur.limits();
    skip_space(cur)?;
    let start = cur.pos();
    let Some(byte) = cur.next()? else {
        return Ok(None);
    };
    let token = match byte {
        b'/' => Token::Name(name(cur, limits)?),
        b'(' => Token::String(literal_string(cur, limits, start)?),
        b'<' if cur.peek()? == Some(b'<') => {
            cur.advance();
            Token::DictOpen
        }
        b'<' => Token::String(hex_string(cur, limits, start)?),
        b'>' if cur.peek()? == Some(b'>') => {
            cur.advance();
            Token::DictClose
        }
        b'[' => Token::ArrayOpen,
        b']' => Token::ArrayClose,
        _ if is_number_start(byte) => number(cur, byte, start)?,
        _ if is_regular(byte) => Token::Keyword(keyword(cur, byte, start)?),
        _ => {
            return Err(CosError::malformed(
                start,
                "a delimiter that starts no token",
            ));
        }
    };
    Ok(Some(token))
}

pub(crate) fn is_number_start(byte: u8) -> bool {
    matches!(byte, b'+' | b'-' | b'.' | b'0'..=b'9')
}

pub(crate) fn operator(cur: &mut Cursor<'_>) -> Result<Vec<u8>> {
    let start = cur.pos();
    match cur.next()? {
        Some(first) if is_regular(first) => regular_run(cur, first, MAX_KEYWORD_LEN, start),
        _ => Err(CosError::malformed(
            start,
            "a content stream has no operator here",
        )),
    }
}

fn regular_run(cur: &mut Cursor<'_>, first: u8, max: usize, start: u64) -> Result<Vec<u8>> {
    let mut run = vec![first];
    while let Some(byte) = cur.peek()? {
        if !is_regular(byte) {
            break;
        }
        if run.len() == max {
            return Err(CosError::malformed(start, "a token is too long"));
        }
        run.push(byte);
        cur.advance();
    }
    Ok(run)
}

fn number(cur: &mut Cursor<'_>, first: u8, start: u64) -> Result<Token> {
    let run = regular_run(cur, first, MAX_NUMBER_LEN, start)?;
    let digits = run
        .strip_prefix(b"+")
        .or_else(|| run.strip_prefix(b"-"))
        .unwrap_or(&run);
    let dots = digits.iter().filter(|&&byte| byte == b'.').count();
    let valid = digits
        .iter()
        .all(|&byte| byte == b'.' || byte.is_ascii_digit())
        && digits.iter().any(u8::is_ascii_digit)
        && dots <= 1;
    let text = std::str::from_utf8(&run).ok().filter(|_| valid);
    let Some(text) = text else {
        return Err(CosError::malformed(
            start,
            "a number has bytes other than a sign, digits and one point",
        ));
    };
    if dots == 0
        && let Ok(value) = text.parse::<i64>()
    {
        return Ok(Token::Int(value));
    }
    match text.parse::<f64>() {
        Ok(value) if value.is_finite() => Ok(Token::Real(value)),
        _ => Err(CosError::malformed(start, "a number is out of range")),
    }
}

fn keyword(cur: &mut Cursor<'_>, first: u8, start: u64) -> Result<Keyword> {
    let run = regular_run(cur, first, MAX_KEYWORD_LEN, start)?;
    Ok(match run.as_slice() {
        b"true" => Keyword::True,
        b"false" => Keyword::False,
        b"null" => Keyword::Null,
        b"R" => Keyword::R,
        b"obj" => Keyword::Obj,
        b"endobj" => Keyword::EndObj,
        b"stream" => Keyword::Stream,
        b"endstream" => Keyword::EndStream,
        b"xref" => Keyword::Xref,
        b"trailer" => Keyword::Trailer,
        b"startxref" => Keyword::StartXref,
        b"n" => Keyword::InUse,
        b"f" => Keyword::Free,
        _ => Keyword::Other,
    })
}

pub(crate) fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn name(cur: &mut Cursor<'_>, limits: &CosLimits) -> Result<Name> {
    let mut bytes = Vec::new();
    while let Some(byte) = cur.peek()? {
        if !is_regular(byte) {
            break;
        }
        cur.advance();
        let mut value = byte;
        if byte == b'#' {
            let at = cur.pos();
            let high = cur.next()?.and_then(hex_digit);
            let low = cur.next()?.and_then(hex_digit);
            match high.zip(low) {
                Some((high, low)) => value = high << 4 | low,
                None => cur.seek(at),
            }
        }
        if bytes.len() == limits.max_name_len {
            return Err(CosError::Limit(Limit::NameLen));
        }
        bytes.push(value);
    }
    Ok(Name::new(bytes))
}

fn push_limited(bytes: &mut Vec<u8>, byte: u8, limits: &CosLimits) -> Result<()> {
    if bytes.len() == limits.max_string_len {
        return Err(CosError::Limit(Limit::StringLen));
    }
    bytes.push(byte);
    Ok(())
}

fn literal_string(cur: &mut Cursor<'_>, limits: &CosLimits, start: u64) -> Result<PdfString> {
    let mut bytes = Vec::new();
    let mut depth = 1usize;
    loop {
        let Some(byte) = cur.next()? else {
            return Err(CosError::malformed(
                start,
                "a literal string has no closing parenthesis",
            ));
        };
        let value = match byte {
            b'\\' => match escape(cur, start)? {
                Some(value) => value,
                None => continue,
            },
            b'(' => {
                depth += 1;
                byte
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(PdfString::literal(bytes));
                }
                byte
            }
            b'\r' => {
                if cur.peek()? == Some(b'\n') {
                    cur.advance();
                }
                b'\n'
            }
            _ => byte,
        };
        push_limited(&mut bytes, value, limits)?;
    }
}

fn escape(cur: &mut Cursor<'_>, start: u64) -> Result<Option<u8>> {
    let Some(byte) = cur.next()? else {
        return Err(CosError::malformed(
            start,
            "a literal string ends in a backslash",
        ));
    };
    Ok(Some(match byte {
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'b' => 0x08,
        b'f' => 0x0c,
        b'0'..=b'7' => {
            let mut value = u32::from(byte - b'0');
            for _ in 0..2 {
                match cur.peek()? {
                    Some(digit @ b'0'..=b'7') => {
                        value = value * 8 + u32::from(digit - b'0');
                        cur.advance();
                    }
                    _ => break,
                }
            }
            (value & 0xff) as u8
        }
        b'\r' => {
            if cur.peek()? == Some(b'\n') {
                cur.advance();
            }
            return Ok(None);
        }
        b'\n' => return Ok(None),
        _ => byte,
    }))
}

fn hex_string(cur: &mut Cursor<'_>, limits: &CosLimits, start: u64) -> Result<PdfString> {
    let mut bytes = Vec::new();
    let mut high: Option<u8> = None;
    loop {
        let Some(byte) = cur.next()? else {
            return Err(CosError::malformed(
                start,
                "a hexadecimal string has no closing bracket",
            ));
        };
        if byte == b'>' {
            break;
        }
        if is_whitespace(byte) {
            continue;
        }
        let Some(digit) = hex_digit(byte) else {
            return Err(CosError::malformed(
                start,
                "a hexadecimal string has a byte that is not a hex digit",
            ));
        };
        match high.take() {
            Some(first) => push_limited(&mut bytes, first << 4 | digit, limits)?,
            None => high = Some(digit),
        }
    }
    if let Some(first) = high {
        push_limited(&mut bytes, first << 4, limits)?;
    }
    Ok(PdfString::hex(bytes))
}
