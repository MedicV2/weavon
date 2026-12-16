use weavon_core::byte_source::SliceSource;

use crate::cursor::Cursor;
use crate::error::{CosError, Result};
use crate::lexer::{is_number_start, is_regular, is_whitespace, operator, skip_space};
use crate::limits::{CosLimits, Limit};
use crate::object::{Dict, Object};
use crate::parser::Parser;
use crate::serialize::write_object;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Item {
    /// An operator with the operands before it, as in `1 0 0 1 5 5 cm`.
    Op {
        operands: Vec<Object>,
        operator: Vec<u8>,
    },
    /// An inline image, from `BI` to `EI`.
    Image { dict: Dict, data: Vec<u8> },
}

impl Item {
    pub(crate) fn op(operator: &[u8], operands: Vec<Object>) -> Item {
        Item::Op {
            operands,
            operator: operator.to_vec(),
        }
    }
}

pub(crate) fn parse(bytes: &[u8], limits: &CosLimits) -> Result<Vec<Item>> {
    let src = SliceSource(bytes);
    let mut cur = Cursor::new(&src, 0, limits);
    let mut items = Vec::new();
    let mut operands = Vec::new();
    let mut entries = 0usize;
    loop {
        skip_space(&mut cur)?;
        let Some(byte) = cur.peek()? else {
            break;
        };
        entries += 1;
        if entries > limits.max_entries {
            return Err(CosError::Limit(Limit::Entries));
        }
        if !is_regular(byte) || is_number_start(byte) {
            operands.push(Parser::new(&mut cur).object(0)?);
            continue;
        }
        let word = operator(&mut cur)?;
        match word.as_slice() {
            b"true" => operands.push(Object::Bool(true)),
            b"false" => operands.push(Object::Bool(false)),
            b"null" => operands.push(Object::Null),
            b"BI" => {
                operands.clear();
                items.push(inline_image(&mut cur, bytes)?);
            }
            _ => items.push(Item::Op {
                operands: std::mem::take(&mut operands),
                operator: word,
            }),
        }
    }
    Ok(items)
}

fn inline_image(cur: &mut Cursor<'_>, bytes: &[u8]) -> Result<Item> {
    let mut entries = Vec::new();
    loop {
        skip_space(cur)?;
        let start = cur.pos();
        match cur.peek()? {
            None => {
                return Err(CosError::malformed(start, "an inline image has no ID"));
            }
            Some(b'/') => {
                let Object::Name(key) = Parser::new(cur).object(0)? else {
                    return Err(CosError::malformed(
                        start,
                        "an inline image key is not a name",
                    ));
                };
                let value = Parser::new(cur).object(0)?;
                entries.push((key, value));
            }
            Some(_) => {
                if operator(cur)? != b"ID" {
                    return Err(CosError::malformed(
                        start,
                        "an inline image has an operator before ID",
                    ));
                }
                break;
            }
        }
    }
    let dict: Dict = entries.into_iter().collect();
    let after_id = usize::try_from(cur.pos()).unwrap_or(usize::MAX);
    let start = match bytes.get(after_id) {
        Some(&byte) if is_whitespace(byte) => after_id + 1,
        _ => after_id,
    };
    let (end, resume) = match data_len(&dict).and_then(|len| ends_at(bytes, start, len)) {
        Some(found) => found,
        None => find_end(bytes, start).ok_or_else(|| {
            CosError::malformed(start as u64, "an inline image has no EI operator")
        })?,
    };
    cur.seek(resume as u64);
    Ok(Item::Image {
        dict,
        data: bytes[start..end].to_vec(),
    })
}

/// Returns the length of the data of an inline image that has no filter,
/// or the `/L` or `/Length` that PDF 2.0 adds (ISO 32000-2, Table 91).
fn data_len(dict: &Dict) -> Option<usize> {
    let int = |keys: [&[u8]; 2]| keys.iter().find_map(|key| dict.get_int(key));
    if let Some(len) = int([b"L", b"Length"]) {
        return usize::try_from(len).ok();
    }
    if dict.get(b"F").is_some() || dict.get(b"Filter").is_some() {
        return None;
    }
    let mask = [b"IM".as_slice(), b"ImageMask"]
        .iter()
        .any(|key| dict.get(key) == Some(&Object::Bool(true)));
    let (bits, components) = if mask {
        (1, 1)
    } else {
        let space = [b"CS".as_slice(), b"ColorSpace"]
            .iter()
            .find_map(|key| dict.get(key))?;
        (int([b"BPC", b"BitsPerComponent"])?, components(space)?)
    };
    let width = usize::try_from(int([b"W", b"Width"])?).ok()?;
    let height = usize::try_from(int([b"H", b"Height"])?).ok()?;
    let row_bits = width
        .checked_mul(components)?
        .checked_mul(usize::try_from(bits).ok()?)?;
    row_bits.div_ceil(8).checked_mul(height)
}

fn components(space: &Object) -> Option<usize> {
    let name = match space {
        Object::Name(name) => name.as_bytes(),
        Object::Array(items) => items.first()?.as_name()?.as_bytes(),
        _ => return None,
    };
    match name {
        b"G" | b"DeviceGray" | b"I" | b"Indexed" | b"CalGray" => Some(1),
        b"RGB" | b"DeviceRGB" | b"CalRGB" | b"Lab" => Some(3),
        b"CMYK" | b"DeviceCMYK" => Some(4),
        _ => None,
    }
}

fn ends_at(bytes: &[u8], start: usize, len: usize) -> Option<(usize, usize)> {
    let end = start.checked_add(len)?;
    let rest = bytes.get(end..)?;
    let gap = rest.iter().take_while(|&&byte| is_whitespace(byte)).count();
    let after = end + gap + 2;
    (rest[gap..].starts_with(b"EI") && bytes.get(after).is_none_or(|&byte| !is_regular(byte)))
        .then_some((end, after))
}

fn find_end(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut at = start;
    while let Some(found) = bytes.get(at..)?.windows(2).position(|pair| pair == b"EI") {
        let ei = at + found;
        let before = ei.checked_sub(1).and_then(|place| bytes.get(place));
        let after = bytes.get(ei + 2);
        if ei > start
            && before.is_some_and(|&byte| is_whitespace(byte))
            && after.is_none_or(|&byte| !is_regular(byte))
        {
            return Some((ei - 1, ei + 2));
        }
        at = ei + 1;
    }
    None
}

pub(crate) fn write(items: &[Item], out: &mut Vec<u8>) {
    for item in items {
        match item {
            Item::Op { operands, operator } => {
                for operand in operands {
                    write_object(operand, out);
                    out.push(b' ');
                }
                out.extend_from_slice(operator);
            }
            Item::Image { dict, data } => {
                out.extend_from_slice(b"BI");
                for (key, value) in dict.iter() {
                    out.push(b' ');
                    write_object(&Object::Name(key.clone()), out);
                    out.push(b' ');
                    write_object(value, out);
                }
                out.extend_from_slice(b" ID ");
                out.extend_from_slice(data);
                out.extend_from_slice(b"\nEI");
            }
        }
        out.push(b'\n');
    }
}

pub(crate) fn op_bytes(operator: &[u8], operands: &[Object]) -> Vec<u8> {
    let mut out = Vec::new();
    write(&[Item::op(operator, operands.to_vec())], &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::Name;

    fn items(text: &[u8]) -> Vec<Item> {
        parse(text, &CosLimits::default()).unwrap()
    }

    #[test]
    fn a_parse_and_a_write_keep_each_operation() {
        let text =
            b"q 1 0 0 1 72 720 cm BT /F1 12 Tf [(Sec) -250 <7265> ] TJ (x) ' 1 2 (y) \" ET\n\
            /OC /L1 BDC 0 0 m 10 10 l S EMC % comment\nQ";
        let parsed = items(text);
        let mut out = Vec::new();
        write(&parsed, &mut out);
        assert_eq!(items(&out), parsed);
        let operators: Vec<&[u8]> = parsed
            .iter()
            .filter_map(|item| match item {
                Item::Op { operator, .. } => Some(operator.as_slice()),
                Item::Image { .. } => None,
            })
            .collect();
        assert_eq!(
            operators,
            [
                b"q".as_slice(),
                b"cm",
                b"BT",
                b"Tf",
                b"TJ",
                b"'",
                b"\"",
                b"ET",
                b"BDC",
                b"m",
                b"l",
                b"S",
                b"EMC",
                b"Q"
            ]
        );
    }

    #[test]
    fn an_inline_image_keeps_binary_data_with_ei_bytes_in_it() {
        let mut text = b"q BI /W 4 /H 1 /CS /G /BPC 8 ID ".to_vec();
        text.extend_from_slice(b" EI ");
        text.extend_from_slice(b"\nEI Q");
        let parsed = items(&text);
        assert_eq!(
            parsed[1],
            Item::Image {
                dict: [
                    (Name::from("W"), Object::Int(4)),
                    (Name::from("H"), Object::Int(1)),
                    (Name::from("CS"), Object::Name(Name::from("G"))),
                    (Name::from("BPC"), Object::Int(8)),
                ]
                .into_iter()
                .collect(),
                data: b" EI ".to_vec(),
            }
        );
        let mut out = Vec::new();
        write(&parsed, &mut out);
        assert_eq!(items(&out), parsed);
    }

    #[test]
    fn a_filtered_inline_image_ends_at_the_first_ei_after_a_space() {
        let parsed = items(b"BI /W 2 /H 2 /F /AHx ID 00ff00ff> EI Q");
        assert_eq!(
            parsed[0],
            Item::Image {
                dict: [
                    (Name::from("W"), Object::Int(2)),
                    (Name::from("H"), Object::Int(2)),
                    (Name::from("F"), Object::Name(Name::from("AHx"))),
                ]
                .into_iter()
                .collect(),
                data: b"00ff00ff>".to_vec(),
            }
        );
        assert_eq!(parsed.len(), 2);
    }

    #[test]
    fn a_stream_with_more_entries_than_the_limit_stops() {
        let limits = CosLimits {
            max_entries: 3,
            ..CosLimits::default()
        };
        assert!(matches!(
            parse(b"1 2 3 4 re", &limits),
            Err(CosError::Limit(Limit::Entries))
        ));
    }
}
