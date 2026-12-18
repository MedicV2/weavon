//! The module `pandoc.text`.
//!
//! A port of `HsLua.Module.Text` of `hslua-module-text` 1.2.0 (MIT), and
//! the functions `subscript` and `superscript` of Pandoc, from the oracle
//! matrix. The case functions map each character alone, as `toUpper` and
//! `toLower` of `Data.Text` do (no rule for a final sigma).

use mlua::Value;

use crate::construct::Call;
use crate::peek::{Cx, Peek, PeekError, mismatch};
use crate::push;
use crate::utils::is_space;

/// Runs the function `name` of `pandoc.text`.
pub(crate) fn call(call: &Call, name: &str) -> Peek<Vec<Value>> {
    let cx = call.cx;
    let lua = cx.lua;
    let text = |value: &str| -> Peek<Vec<Value>> { Ok(vec![push::text(lua, value)?]) };
    let input = |parameter: &str| call.text(0, parameter);
    weavon_ast::match_name! { name,
        "len" => {
            let s = input("s")?;
            crate::runtime::charge_host_work(lua, (s.len() as u64).max(1))?;
            Ok(vec![Value::Integer(s.chars().count() as i64)])
        },
        "lower" => {
            let s = input("s")?;
            crate::runtime::charge_host_work(lua, (s.len() as u64).max(1))?;
            text(&s.chars().flat_map(char::to_lowercase).collect::<String>())
        },
        "upper" => {
            let s = input("s")?;
            crate::runtime::charge_host_work(lua, (s.len() as u64).max(1))?;
            text(&s.chars().flat_map(char::to_uppercase).collect::<String>())
        },
        "reverse" => {
            let s = input("s")?;
            crate::runtime::charge_host_work(lua, (s.len() as u64).max(1))?;
            text(&s.chars().rev().collect::<String>())
        },
        "sub" => {
            let s = input("s")?;
            crate::runtime::charge_host_work(lua, (s.len() as u64).max(1))?;
            let start = call.integral(1, "i")?;
            let end = call.opt_integral(2, "j")?;
            text(&substring(&s, start, end.unwrap_or(-1)))
        },
        "subscript" | "superscript" => {
            let s = input("input")?;
            crate::runtime::charge_host_work(lua, (s.len() as u64).max(1))?;
            let table = if name == "subscript" {
                &SUBSCRIPTS
            } else {
                &SUPERSCRIPTS
            };
            let mapped: Option<String> = s.chars().map(|c| script(table, c)).collect();
            match mapped {
                Some(mapped) => text(&mapped),
                None => Ok(vec![Value::Nil]),
            }
        },
        "fromencoding" => {
            let bytes = call.required(0, "s", |v| string_bytes(cx, v))?;
            crate::runtime::charge_host_work(lua, (bytes.len() as u64).max(1))?;
            let encoding = call.opt_text(1, "encoding")?;
            let decoded = match encoding {
                None => decode_lenient(&bytes),
                Some(name) => Encoding::parse(&name)?.decode(&bytes)?,
            };
            text(&decoded)
        },
        "toencoding" => {
            let s = input("s")?;
            crate::runtime::charge_host_work(lua, (s.len() as u64).max(1))?;
            let encoding = call.opt_text(1, "enc")?;
            let bytes = match encoding {
                None => s.into_string().into_bytes(),
                Some(name) => Encoding::parse(&name)?.encode(&s)?,
            };
            Ok(vec![Value::String(lua.create_string(bytes)?)])
        },
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown function ",
            other
        ))),
    }
}

/// The bytes of a string or a number, as `lua_tolstring` gives them.
fn string_bytes(cx: &Cx, value: &Value) -> Peek<Vec<u8>> {
    match value {
        Value::String(text) => Ok(text.as_bytes().to_vec()),
        Value::Integer(_) | Value::Number(_) => match cx.lua.coerce_string(value.clone())? {
            Some(text) => Ok(text.as_bytes().to_vec()),
            None => Err(mismatch("string", value)),
        },
        _ => Err(mismatch("string", value)),
    }
}

/// A substring with the index rules of `string.sub` of Lua, on characters.
fn substring(s: &str, start: i64, end: i64) -> String {
    let chars: Vec<char> = s.chars().collect();
    let length = chars.len() as i64;
    let from_start = if start >= 0 {
        start.wrapping_sub(1)
    } else {
        length.wrapping_add(start)
    };
    let from_end = if end < 0 {
        end.wrapping_neg().wrapping_sub(1)
    } else {
        length.wrapping_sub(end)
    };
    let first = usize::try_from(from_start.max(0)).unwrap_or(usize::MAX);
    let dropped_end = usize::try_from(from_end.max(0)).unwrap_or(usize::MAX);
    let rest = chars.get(first..).unwrap_or_default();
    let keep = rest.len().saturating_sub(dropped_end);
    rest.iter().take(keep).collect()
}

const SUBSCRIPTS: [(char, char); 16] = [
    ('\u{2212}', '₋'),
    ('(', '₍'),
    (')', '₎'),
    ('+', '₊'),
    ('-', '₋'),
    ('0', '₀'),
    ('1', '₁'),
    ('2', '₂'),
    ('3', '₃'),
    ('4', '₄'),
    ('5', '₅'),
    ('6', '₆'),
    ('7', '₇'),
    ('8', '₈'),
    ('9', '₉'),
    ('=', '₌'),
];

const SUPERSCRIPTS: [(char, char); 16] = [
    ('\u{2212}', '⁻'),
    ('(', '⁽'),
    (')', '⁾'),
    ('+', '⁺'),
    ('-', '⁻'),
    ('0', '⁰'),
    ('1', '¹'),
    ('2', '²'),
    ('3', '³'),
    ('4', '⁴'),
    ('5', '⁵'),
    ('6', '⁶'),
    ('7', '⁷'),
    ('8', '⁸'),
    ('9', '⁹'),
    ('=', '⁼'),
];

/// The script form of a character. White space stays.
fn script(table: &[(char, char)], c: char) -> Option<char> {
    if is_space(c) {
        return Some(c);
    }
    table.iter().find(|(from, _)| *from == c).map(|(_, to)| *to)
}

/// Decodes UTF-8 as the file system encoding of GHC does: each byte that
/// is not part of a valid sequence becomes U+FFFD.
fn decode_lenient(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                text.push_str(valid);
                return text;
            }
            Err(error) => {
                let (valid, after) = rest.split_at(error.valid_up_to());
                text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                let bad = error.error_len().unwrap_or(after.len());
                text.extend(std::iter::repeat_n('\u{FFFD}', bad));
                rest = after.get(bad..).unwrap_or_default();
            }
        }
    }
}

/// The byte order of a UTF-16 or UTF-32 encoding. `Mark` reads an
/// optional byte order mark and has big endian without it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Big,
    Little,
    Mark,
}

/// Supported character encodings: Unicode/ASCII/Latin-1 plus legacy iconv
/// single-byte and CJK encodings.
#[derive(Clone, Copy)]
enum Kind {
    Utf8,
    Utf16(Order),
    Utf32(Order),
    Latin1,
    Ascii,
    Legacy(crate::encodings::LegacyKind),
}

/// An encoding and its error mode (`//IGNORE`, `//TRANSLIT`).
#[derive(Clone, Copy)]
struct Encoding {
    kind: Kind,
    mode: crate::encodings::ErrorMode,
}

fn encode_error(c: char) -> PeekError {
    let shown = if c.is_ascii_graphic() || c == ' ' {
        c.to_string()
    } else {
        weavon_ast::join_text!("\\", u32::from(c))
    };
    PeekError::throw(weavon_ast::join_text!(
        "recoverEncode: invalid argument (cannot encode character '",
        shown,
        "')"
    ))
}

fn decode_error(byte: u8) -> PeekError {
    PeekError::throw(weavon_ast::join_text!(
        "recoverDecode: invalid argument (cannot decode byte sequence starting from ",
        byte,
        ")"
    ))
}

impl Encoding {
    /// Reads an encoding name as `mkTextEncoding` does: the case, `-` and
    /// `_` do not matter, and suffixes such as `//IGNORE` and `//TRANSLIT`
    /// configure error handling.
    fn parse(name: &str) -> Peek<Encoding> {
        let mut parts = name.split("//");
        let base = parts.next().unwrap_or_default();
        let mut mode = crate::encodings::ErrorMode::Strict;
        for suffix in parts {
            if suffix == "IGNORE" {
                mode = crate::encodings::ErrorMode::Ignore;
            } else if suffix == "TRANSLIT" && mode == crate::encodings::ErrorMode::Strict {
                mode = crate::encodings::ErrorMode::Translit;
            }
        }
        let key: String = base
            .chars()
            .filter(|c| *c != '-' && *c != '_')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let kind = weavon_ast::match_name! { key.as_str(),
            "UTF8" => Kind::Utf8,
            "UTF16" => Kind::Utf16(Order::Mark),
            "UTF16BE" => Kind::Utf16(Order::Big),
            "UTF16LE" => Kind::Utf16(Order::Little),
            "UTF32" => Kind::Utf32(Order::Mark),
            "UTF32BE" => Kind::Utf32(Order::Big),
            "UTF32LE" => Kind::Utf32(Order::Little),
            "LATIN1" | "ISO88591" | "L1" => Kind::Latin1,
            "ASCII" | "USASCII" => Kind::Ascii,
            other => match crate::encodings::parse_legacy(other) {
                Some(legacy) => Kind::Legacy(legacy),
                None => {
                    return Err(PeekError::throw(weavon_ast::join_text!(
                        "mkTextEncoding: does not exist (unknown encoding:",
                        name,
                        ")"
                    )));
                }
            },
        };
        Ok(Encoding { kind, mode })
    }

    fn encode(self, text: &str) -> Peek<Vec<u8>> {
        if let Kind::Legacy(legacy) = self.kind {
            return crate::encodings::encode_legacy(legacy, self.mode, text).map_err(encode_error);
        }
        let mut bytes = Vec::new();
        for c in text.chars() {
            match self.kind {
                Kind::Utf8 => bytes.extend(c.encode_utf8(&mut [0; 4]).as_bytes()),
                Kind::Utf16(order) => {
                    for unit in c.encode_utf16(&mut [0; 2]) {
                        bytes.extend(if order == Order::Little {
                            unit.to_le_bytes()
                        } else {
                            unit.to_be_bytes()
                        });
                    }
                }
                Kind::Utf32(order) => {
                    let code = u32::from(c);
                    bytes.extend(if order == Order::Little {
                        code.to_le_bytes()
                    } else {
                        code.to_be_bytes()
                    });
                }
                Kind::Latin1 | Kind::Ascii => {
                    let limit = if matches!(self.kind, Kind::Latin1) {
                        0xFF
                    } else {
                        0x7F
                    };
                    match u8::try_from(u32::from(c)) {
                        Ok(byte) if u32::from(byte) <= limit => bytes.push(byte),
                        _ if self.mode == crate::encodings::ErrorMode::Ignore => {}
                        _ if self.mode == crate::encodings::ErrorMode::Translit => {
                            bytes.push(b'?');
                        }
                        _ => return Err(encode_error(c)),
                    }
                }
                Kind::Legacy(_) => {}
            }
        }
        Ok(bytes)
    }

    /// Decodes bytes. A byte sequence that does not decode gives an error
    /// with its first byte, or is skipped with `//IGNORE`.
    fn decode(self, bytes: &[u8]) -> Peek<String> {
        if let Kind::Legacy(legacy) = self.kind {
            return crate::encodings::decode_legacy(legacy, self.mode, bytes).map_err(decode_error);
        }
        let ignore = self.mode == crate::encodings::ErrorMode::Ignore;
        let mut text = String::new();
        let fail = |byte: u8| {
            if ignore {
                Ok(())
            } else {
                Err(decode_error(byte))
            }
        };
        match self.kind {
            Kind::Utf8 => {
                let mut rest = bytes;
                while let Err(error) = std::str::from_utf8(rest) {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    fail(after.first().copied().unwrap_or(0))?;
                    let bad = error.error_len().unwrap_or(after.len());
                    rest = after.get(bad..).unwrap_or_default();
                }
                text.push_str(std::str::from_utf8(rest).unwrap_or_default());
            }
            Kind::Utf16(order) => {
                let (little, bytes) = match (order, bytes) {
                    (Order::Mark, [0xFF, 0xFE, rest @ ..]) => (true, rest),
                    (Order::Mark, [0xFE, 0xFF, rest @ ..]) => (false, rest),
                    _ => (order == Order::Little, bytes),
                };
                // A byte that starts no valid unit is skipped alone, so
                // that the next unit can start one byte later.
                let unit = |index: usize| {
                    let pair = <[u8; 2]>::try_from(bytes.get(index..index + 2)?).ok()?;
                    Some(if little {
                        u16::from_le_bytes(pair)
                    } else {
                        u16::from_be_bytes(pair)
                    })
                };
                let mut index = 0;
                while let Some(&first) = bytes.get(index) {
                    let (decoded, width) = match unit(index) {
                        Some(high @ 0xD800..=0xDBFF) => match unit(index + 2) {
                            Some(low @ 0xDC00..=0xDFFF) => (
                                char::decode_utf16([high, low]).next().and_then(Result::ok),
                                4,
                            ),
                            _ => (None, 1),
                        },
                        Some(code) => (char::from_u32(u32::from(code)), 2),
                        None => (None, 1),
                    };
                    match decoded {
                        Some(c) => text.push(c),
                        None => fail(first)?,
                    }
                    index += if decoded.is_some() { width } else { 1 };
                }
            }
            Kind::Utf32(order) => {
                let (little, bytes) = match (order, bytes) {
                    (Order::Mark, [0xFF, 0xFE, 0, 0, rest @ ..]) => (true, rest),
                    (Order::Mark, [0, 0, 0xFE, 0xFF, rest @ ..]) => (false, rest),
                    _ => (order == Order::Little, bytes),
                };
                let mut index = 0;
                while let Some(&first) = bytes.get(index) {
                    let decoded = bytes
                        .get(index..index + 4)
                        .and_then(|quad| <[u8; 4]>::try_from(quad).ok())
                        .and_then(|quad| {
                            char::from_u32(if little {
                                u32::from_le_bytes(quad)
                            } else {
                                u32::from_be_bytes(quad)
                            })
                        });
                    match decoded {
                        Some(c) => {
                            text.push(c);
                            index += 4;
                        }
                        None => {
                            fail(first)?;
                            index += 1;
                        }
                    }
                }
            }
            Kind::Latin1 => text.extend(bytes.iter().map(|byte| char::from(*byte))),
            Kind::Ascii => {
                for byte in bytes {
                    if byte.is_ascii() {
                        text.push(char::from(*byte));
                    } else {
                        fail(*byte)?;
                    }
                }
            }
            Kind::Legacy(_) => {}
        }
        Ok(text)
    }
}
