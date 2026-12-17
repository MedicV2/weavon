//! A bounded XML parse of UTF-8 or UTF-16 bytes, and the root element of
//! the first bytes of a document.

use std::borrow::Cow;

use weavon_archive::xml::{self, XmlElement, XmlError, XmlLimits, XmlOptions};
use weavon_plugin_sdk::Failure;

/// The largest XML document, in bytes, that [`parse`] reads.
pub const MAX_XML_BYTES: u64 = 4 << 20;

/// The deepest element nesting that [`parse`] reads.
pub const MAX_DEPTH: usize = 48;

/// The number of first bytes that [`root_name`] reads.
pub const SNIFF_BYTES: u64 = 64 << 10;

const LIMITS: XmlLimits = XmlLimits {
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

/// Decodes UTF-8 bytes, or UTF-16 bytes with a byte order mark.
///
/// # Errors
///
/// [`Failure::Malformed`] for bytes that are not text in one of those
/// encodings.
pub fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, Failure> {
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

/// A parsed XML document. Its drop does not recurse, so a deep document
/// does not use a stack frame for each level.
pub struct Document {
    root: XmlElement,
}

impl Document {
    /// The root element of the document.
    pub fn root(&self) -> &XmlElement {
        &self.root
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        xml::drop_nodes(std::mem::take(&mut self.root.children));
    }
}

/// Parses an XML document of at most [`MAX_XML_BYTES`] bytes. With
/// `html_entities`, the parse knows the named character references of
/// HTML, such as `&nbsp;`.
///
/// # Errors
///
/// [`Failure::Limit`] for a document that passes the depth, entity, or
/// memory cap, and [`Failure::Malformed`] for each other error.
pub fn parse(bytes: &[u8], html_entities: bool) -> Result<Document, Failure> {
    if bytes.len() as u64 > MAX_XML_BYTES {
        return Err(Failure::Limit);
    }
    let text = decode(bytes)?;
    let options = XmlOptions {
        html_entities,
        ..XmlOptions::default()
    };
    let doc = xml::parse(&text, &LIMITS, options).map_err(|error| match error {
        XmlError::Depth(_) | XmlError::EntityBudget | XmlError::DomBudget => Failure::Limit,
        _ => Failure::Malformed,
    })?;
    Ok(Document { root: doc.root })
}

/// The value of the attribute `local` of `element`, with any prefix.
pub fn attr<'e>(element: &'e XmlElement, local: &str) -> Option<&'e str> {
    element.attr_unqualified(local)
}

/// The qualified name of the first element of `head`, the first bytes of a
/// document, after the XML declaration, comments, processing instructions,
/// and the document type declaration.
pub fn root_name(head: &[u8]) -> Option<String> {
    let text = match utf16_unit(head) {
        Some(unit) => {
            let (units, _) = head.get(2..).unwrap_or_default().as_chunks();
            Cow::Owned(
                char::decode_utf16(units.iter().copied().map(unit))
                    .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect(),
            )
        }
        None => String::from_utf8_lossy(head),
    };
    let mut rest = text.trim_start_matches('\u{FEFF}');
    loop {
        rest = rest.get(rest.find('<')?..)?;
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.get(after.find("-->")? + 3..)?;
        } else if let Some(after) = rest.strip_prefix("<?") {
            rest = after.get(after.find("?>")? + 2..)?;
        } else if rest.starts_with("<!") {
            rest = skip_declaration(rest)?;
        } else {
            let name = rest.get(1..)?;
            let end = name
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(name.len());
            return Some(name.get(..end)?.to_owned()).filter(|name| !name.is_empty());
        }
    }
}

fn skip_declaration(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            '>' if depth == 0 => return text.get(at + 1..),
            _ => {}
        }
    }
    None
}

/// The first descendant of `element`, in document order, with the local
/// name `local`.
pub fn find<'e>(element: &'e XmlElement, local: &str) -> Option<&'e XmlElement> {
    element.elements().find_map(|child| {
        if child.name.local == local {
            Some(child)
        } else {
            find(child, local)
        }
    })
}

/// The text of the descendants of `element`, with white space at its ends
/// removed.
pub fn text(element: &XmlElement) -> String {
    element.all_text().trim().to_owned()
}

/// The local part of a qualified name.
pub fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

#[cfg(test)]
mod tests {
    use weavon_plugin_sdk::Failure;

    use super::{MAX_DEPTH, parse, root_name};

    #[test]
    fn root_name_skips_the_prolog() {
        let head = br#"<?xml version="1.0"?><!-- a > b --><!DOCTYPE topic PUBLIC "-//OASIS//DTD DITA Topic//EN" "topic.dtd" [<!ENTITY e "x">]><?pi x?><xbrli:xbrl xmlns:xbrli="u">"#;
        assert_eq!(root_name(head).as_deref(), Some("xbrli:xbrl"));
        assert_eq!(root_name(b"plain text"), None);
    }

    #[test]
    fn deep_nesting_is_a_limit() {
        let deep = "<a>".repeat(MAX_DEPTH + 1);
        assert_eq!(parse(deep.as_bytes(), false).err(), Some(Failure::Limit));
        assert_eq!(parse(b"<a>", false).err(), Some(Failure::Malformed));
    }
}
