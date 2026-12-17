use std::borrow::Cow;

use weavon_archive::xml::{self, XmlDoc, XmlElement, XmlError, XmlLimits, XmlOptions};
use weavon_plugin_sdk::Failure;

use crate::{MAX_DEPTH, MAX_XML_BYTES};

pub(crate) const SNIFF_BYTES: u64 = 64 << 10;

pub(crate) const LIMITS: XmlLimits = XmlLimits {
    max_depth: MAX_DEPTH,
    max_entity_bytes: 1 << 20,
    max_entities: 1_024,
    max_attr_bytes: 1 << 20,
    max_nodes: 1 << 20,
    max_dom_bytes: 2 * MAX_XML_BYTES as usize,
};

fn utf16_unit(bytes: &[u8]) -> Option<fn([u8; 2]) -> u16> {
    match bytes {
        [0xFF, 0xFE, ..] => Some(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => Some(u16::from_be_bytes),
        _ => None,
    }
}

fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, Failure> {
    let Some(unit) = utf16_unit(bytes) else {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        return std::str::from_utf8(bytes)
            .map(Cow::Borrowed)
            .map_err(|_| Failure::Malformed);
    };
    let (units, []) = bytes.get(2..).unwrap_or_default().as_chunks() else {
        return Err(Failure::Malformed);
    };
    char::decode_utf16(units.iter().copied().map(unit))
        .collect::<Result<String, _>>()
        .map(Cow::Owned)
        .map_err(|_| Failure::Malformed)
}

pub(crate) fn parse(bytes: &[u8]) -> Result<XmlDoc, Failure> {
    let text = decode(bytes)?;
    xml::parse(&text, &LIMITS, XmlOptions::default()).map_err(|error| match error {
        XmlError::Depth(_) | XmlError::EntityBudget | XmlError::DomBudget => Failure::Limit,
        _ => Failure::Malformed,
    })
}

pub(crate) fn has_start_tag(head: &[u8], root: &str) -> bool {
    let text = match utf16_unit(head) {
        Some(unit) => {
            let (units, _) = head.get(2..).unwrap_or_default().as_chunks();
            let chars = char::decode_utf16(units.iter().copied().map(unit));
            Cow::Owned(
                chars
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect(),
            )
        }
        None => String::from_utf8_lossy(head),
    };
    text.match_indices('<').any(|(at, _)| {
        let name = text.get(at + 1..).unwrap_or_default();
        name.strip_prefix(root).is_some_and(|rest| {
            rest.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/')
        })
    })
}

pub(crate) fn attr<'e>(element: &'e XmlElement, local: &str) -> Option<&'e str> {
    element.attr_unqualified(local)
}

pub(crate) fn is(element: &XmlElement, namespaces: &[&str], local: &str) -> bool {
    element.name.local == local
        && element
            .name
            .ns
            .as_deref()
            .is_some_and(|ns| namespaces.contains(&ns))
}
