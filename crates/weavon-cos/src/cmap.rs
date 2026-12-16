use std::collections::BTreeMap;

use crate::content::{self, Item};
use crate::error::Result;
use crate::limits::CosLimits;
use crate::object::Object;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Codespace {
    len: usize,
    low: u32,
    high: u32,
}

#[derive(Debug, Clone, PartialEq)]
enum Target {
    /// The text of the first code. Each next code adds one to the last
    /// UTF-16 unit.
    First(Vec<u16>),
    Each(Vec<String>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CMap {
    codespaces: Vec<Codespace>,
    chars: BTreeMap<u32, String>,
    ranges: Vec<(u32, u32, Target)>,
}

impl CMap {
    pub(crate) fn parse(bytes: &[u8], limits: &CosLimits) -> Result<CMap> {
        let mut cmap = CMap::default();
        for item in content::parse(bytes, limits)? {
            let Item::Op { operands, operator } = item else {
                continue;
            };
            let codes = || operands.iter().map(code);
            match operator.as_slice() {
                b"endcodespacerange" => {
                    let codes: Vec<Option<(usize, u32)>> = codes().collect();
                    for pair in codes.as_chunks::<2>().0 {
                        if let [Some((len, low)), Some((_, high))] = pair {
                            cmap.codespaces.push(Codespace {
                                len: *len,
                                low: *low,
                                high: *high,
                            });
                        }
                    }
                }
                b"endbfchar" => {
                    for [from, to] in operands.as_chunks::<2>().0 {
                        if let (Some((_, from)), Some(text)) = (code(from), text(to)) {
                            cmap.chars.insert(from, text);
                        }
                    }
                }
                b"endbfrange" => {
                    for [low, high, target] in operands.as_chunks::<3>().0 {
                        let (Some((_, low)), Some((_, high))) = (code(low), code(high)) else {
                            continue;
                        };
                        let target = match target {
                            Object::String(first) => Target::First(utf16(&first.bytes)),
                            Object::Array(items) => Target::Each(
                                items
                                    .iter()
                                    .map(|item| text(item).unwrap_or_default())
                                    .collect(),
                            ),
                            _ => continue,
                        };
                        if low <= high {
                            cmap.ranges.push((low, high, target));
                        }
                    }
                }
                _ => {}
            }
        }
        cmap.ranges.sort_by_key(|range| range.0);
        Ok(cmap)
    }

    pub(crate) fn code_len(&self, bytes: &[u8]) -> Option<usize> {
        self.codespaces.iter().find_map(|space| {
            let code = bytes.get(..space.len)?;
            let value = code
                .iter()
                .fold(0u32, |sum, &byte| sum << 8 | u32::from(byte));
            (space.low..=space.high)
                .contains(&value)
                .then_some(space.len)
        })
    }

    pub(crate) fn has_codespaces(&self) -> bool {
        !self.codespaces.is_empty()
    }

    pub(crate) fn text(&self, code: u32) -> Option<String> {
        if let Some(text) = self.chars.get(&code) {
            return Some(text.clone());
        }
        let after = self.ranges.partition_point(|range| range.0 <= code);
        let (low, _, target) = self.ranges[..after]
            .iter()
            .rev()
            .find(|range| code <= range.1)?;
        let step = code - low;
        match target {
            Target::Each(texts) => texts.get(step as usize).cloned(),
            Target::First(units) => {
                let mut units = units.clone();
                let last = units.last_mut()?;
                *last = last.wrapping_add(u16::try_from(step).ok()?);
                Some(String::from_utf16_lossy(&units))
            }
        }
    }
}

fn code(object: &Object) -> Option<(usize, u32)> {
    let bytes = &object.as_string()?.bytes;
    if bytes.is_empty() || bytes.len() > 4 {
        return None;
    }
    let value = bytes
        .iter()
        .fold(0u32, |sum, &byte| sum << 8 | u32::from(byte));
    Some((bytes.len(), value))
}

fn text(object: &Object) -> Option<String> {
    match object {
        Object::String(string) => Some(String::from_utf16_lossy(&utf16(&string.bytes))),
        Object::Name(name) => {
            crate::encoding::glyph_text(std::str::from_utf8(name.as_bytes()).ok()?)
        }
        _ => None,
    }
}

fn utf16(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks(2)
        .map(|pair| match pair {
            [high, low] => u16::from_be_bytes([*high, *low]),
            [only] => u16::from(*only),
            _ => 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_to_unicode_cmap_maps_chars_and_ranges() {
        let text = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
            1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
            2 beginbfchar <0003> <0020> <0024> <00660069> endbfchar\n\
            2 beginbfrange <0010> <0012> <0041> <0020> <0021> [<0078> <0079>] endbfrange\n\
            endcmap CMapName currentdict /CMap defineresource pop end end";
        let cmap = CMap::parse(text, &CosLimits::default()).unwrap();
        assert_eq!(cmap.text(0x03).as_deref(), Some(" "));
        assert_eq!(cmap.text(0x24).as_deref(), Some("fi"));
        assert_eq!(cmap.text(0x11).as_deref(), Some("B"));
        assert_eq!(cmap.text(0x21).as_deref(), Some("y"));
        assert_eq!(cmap.text(0x13), None);
        assert_eq!(cmap.code_len(&[0, 0x11]), Some(2));
    }
}
