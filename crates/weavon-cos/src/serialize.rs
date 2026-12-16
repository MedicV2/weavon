use std::convert::Infallible;

use crate::lexer::is_regular;
use crate::object::{Dict, Name, Object, PdfString, StringForm};

const HEX: &[u8; 16] = b"0123456789ABCDEF";

pub(crate) const MAX_NUMBER_LEN: usize = 400;

pub(crate) trait Cap {
    type Exceeded;

    fn check(&self, len: usize) -> Result<(), Self::Exceeded>;
}

struct NoCap;

impl Cap for NoCap {
    type Exceeded = Infallible;

    fn check(&self, _len: usize) -> Result<(), Infallible> {
        Ok(())
    }
}

pub(crate) struct MaxLen(pub(crate) usize);

pub(crate) struct TooLong;

impl Cap for MaxLen {
    type Exceeded = TooLong;

    fn check(&self, len: usize) -> Result<(), TooLong> {
        if len > self.0 { Err(TooLong) } else { Ok(()) }
    }
}

/// Appends the PDF syntax of `object` to `out`.
///
/// The output is the same for equal objects. One space separates the
/// items of an array and the keys and values of a dictionary, as in
/// `<</Type /Page /Kids [4 0 R]>>`. A name escapes each byte that is not a
/// regular printable character as `#XX`. A literal string escapes `(`,
/// `)` and `\`, writes control characters as escapes, and keeps the other
/// bytes. A real number has a decimal point and no exponent. A real number
/// that is not finite has no PDF form, so it is written as `0.0`.
pub fn write_object(object: &Object, out: &mut Vec<u8>) {
    let Ok(()) = write_capped(object, out, &NoCap);
}

pub(crate) fn write_dict(dict: &Dict, out: &mut Vec<u8>) {
    let Ok(()) = write_dict_capped(dict, out, &NoCap);
}

pub(crate) fn write_capped<C: Cap>(
    object: &Object,
    out: &mut Vec<u8>,
    cap: &C,
) -> Result<(), C::Exceeded> {
    match object {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Bool(true) => out.extend_from_slice(b"true"),
        Object::Bool(false) => out.extend_from_slice(b"false"),
        Object::Int(value) => out.extend_from_slice(value.to_string().as_bytes()),
        Object::Real(value) => write_real(*value, out),
        Object::Name(name) => {
            cap.check(out.len().saturating_add(name_len(name)))?;
            write_name(name, out);
        }
        Object::String(string) => {
            cap.check(out.len().saturating_add(string_len(string)))?;
            write_string(string, out);
        }
        Object::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b' ');
                }
                write_capped(item, out, cap)?;
            }
            out.push(b']');
        }
        Object::Dict(dict) => write_dict_capped(dict, out, cap)?,
        Object::Ref(r) => out.extend_from_slice(r.to_string().as_bytes()),
    }
    cap.check(out.len())
}

pub(crate) fn write_dict_capped<C: Cap>(
    dict: &Dict,
    out: &mut Vec<u8>,
    cap: &C,
) -> Result<(), C::Exceeded> {
    out.extend_from_slice(b"<<");
    for (index, (key, value)) in dict.iter().enumerate() {
        cap.check(out.len().saturating_add(name_len(key)).saturating_add(2))?;
        if index > 0 {
            out.push(b' ');
        }
        write_name(key, out);
        out.push(b' ');
        write_capped(value, out, cap)?;
    }
    out.extend_from_slice(b">>");
    cap.check(out.len())
}

fn write_real(value: f64, out: &mut Vec<u8>) {
    if !value.is_finite() {
        out.extend_from_slice(b"0.0");
        return;
    }
    let text = value.to_string();
    out.extend_from_slice(text.as_bytes());
    if !text.contains('.') {
        out.extend_from_slice(b".0");
    }
}

fn is_plain_name_byte(byte: u8) -> bool {
    byte != b'#' && byte.is_ascii_graphic() && is_regular(byte)
}

fn name_len(name: &Name) -> usize {
    let escaped = name
        .as_bytes()
        .iter()
        .map(|&byte| if is_plain_name_byte(byte) { 1 } else { 3 });
    escaped.fold(1, usize::saturating_add)
}

fn string_len(string: &PdfString) -> usize {
    match string.form {
        StringForm::Hex => string.bytes.len().saturating_mul(2).saturating_add(2),
        StringForm::Literal => string
            .bytes
            .iter()
            .map(|&byte| match byte {
                b'(' | b')' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
                0x00..=0x1f | 0x7f => 4,
                _ => 1,
            })
            .fold(2, usize::saturating_add),
    }
}

fn write_name(name: &Name, out: &mut Vec<u8>) {
    out.push(b'/');
    for &byte in name.as_bytes() {
        if is_plain_name_byte(byte) {
            out.push(byte);
        } else {
            out.extend_from_slice(&[
                b'#',
                HEX[usize::from(byte >> 4)],
                HEX[usize::from(byte & 15)],
            ]);
        }
    }
}

fn write_string(string: &PdfString, out: &mut Vec<u8>) {
    match string.form {
        StringForm::Hex => {
            out.push(b'<');
            for &byte in &string.bytes {
                out.extend_from_slice(&[HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]);
            }
            out.push(b'>');
        }
        StringForm::Literal => {
            out.push(b'(');
            for &byte in &string.bytes {
                match byte {
                    b'(' | b')' | b'\\' => out.extend_from_slice(&[b'\\', byte]),
                    b'\n' => out.extend_from_slice(b"\\n"),
                    b'\r' => out.extend_from_slice(b"\\r"),
                    b'\t' => out.extend_from_slice(b"\\t"),
                    0x08 => out.extend_from_slice(b"\\b"),
                    0x0c => out.extend_from_slice(b"\\f"),
                    0x00..=0x1f | 0x7f => {
                        out.extend_from_slice(&[
                            b'\\',
                            b'0' + (byte >> 6),
                            b'0' + ((byte >> 3) & 7),
                            b'0' + (byte & 7),
                        ]);
                    }
                    _ => out.push(byte),
                }
            }
            out.push(b')');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capped_write_stops_before_a_string_or_a_name_that_passes_the_cap() {
        let long = vec![b'('; 4096];
        let objects = [
            Object::String(PdfString::literal(long.clone())),
            Object::String(PdfString::hex(long.clone())),
            Object::Name(Name::new(long)),
        ];
        for object in objects {
            let mut out = b"[".to_vec();
            let cap = MaxLen(100);
            assert!(write_capped(&object, &mut out, &cap).is_err());
            assert_eq!(out, b"[");
        }
    }

    #[test]
    fn a_capped_write_stops_before_a_dictionary_key_that_passes_the_cap() {
        let dict: Dict = [(Name::new(vec![b'k'; 4096]), Object::Null)]
            .into_iter()
            .collect();
        let mut out = b"[".to_vec();
        assert!(write_capped(&Object::Dict(dict), &mut out, &MaxLen(100)).is_err());
        assert!(out.len() <= 100, "{} bytes", out.len());
    }

    #[test]
    fn the_escaped_length_is_the_length_of_the_written_bytes() {
        let bytes: Vec<u8> = (0..=255).collect();
        let objects = [
            Object::String(PdfString::literal(bytes.clone())),
            Object::String(PdfString::hex(bytes.clone())),
            Object::Name(Name::new(bytes)),
        ];
        for object in objects {
            let mut out = Vec::new();
            write_object(&object, &mut out);
            let mut exact = Vec::new();
            assert!(write_capped(&object, &mut exact, &MaxLen(out.len())).is_ok());
            assert_eq!(exact, out);
        }
    }
}
