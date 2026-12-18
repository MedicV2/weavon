//! The text and the attributes of XML, HTML and Markdown markup.

use super::*;
use weavon::ast::slicing::SliceExt as _;

/// Visits every element in an [`XmlElement`] tree iteratively without recursion.
#[inline(never)]
fn walk_xml_elements_dyn(root: &XmlElement, visit: &mut dyn FnMut(&XmlElement)) {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        visit(elem);
        for child in elem.children.iter().rev() {
            if let XmlNode::Element(el) = child {
                stack.push(el);
            }
        }
    }
}

pub(super) fn walk_xml_elements(root: &XmlElement, mut visit: impl FnMut(&XmlElement)) {
    walk_xml_elements_dyn(root, &mut visit);
}

/// Extracts all text nodes (including CDATA decoded by the XML parser) and
/// attribute values from a parsed XML DOM, inserting newlines at block boundaries
/// while joining inline text runs seamlessly.
pub(super) fn collect_xml_dom_text_and_attrs(root: &XmlElement) -> String {
    enum Step<'a> {
        Enter(&'a XmlElement),
        Text(&'a str),
        Break,
    }
    let is_block = |local: &str| {
        weavon::ast::is_name!(
            local,
            "p" | "tr"
                | "tc"
                | "br"
                | "cr"
                | "div"
                | "li"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        )
    };
    let mut out = String::new();
    let mut attrs_out = String::new();
    let mut stack = vec![Step::Enter(root)];
    while let Some(step) = stack.pop() {
        match step {
            Step::Text(t) => out.push_str(t),
            Step::Break => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Step::Enter(elem) => {
                for (_, val) in &elem.attrs {
                    if !val.is_empty() {
                        attrs_out.push('\n');
                        attrs_out.push_str(val);
                    }
                }
                if is_block(elem.name.local.as_str()) {
                    stack.push(Step::Break);
                }
                for child in elem.children.iter().rev() {
                    match child {
                        XmlNode::Element(el) => stack.push(Step::Enter(el)),
                        XmlNode::Text(t) => stack.push(Step::Text(t.as_str())),
                    }
                }
            }
        }
    }
    out.push_str(&attrs_out);
    out
}

/// Extracts raw bodies of all `<!-- ... -->` XML/HTML comments in `text`.
pub(super) fn extract_xml_comments(text: &str) -> Vec<String> {
    let mut comments = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        let after = rest.at(start + 4..);
        if let Some(end) = after.find("-->") {
            let body = after.at(..end).trim();
            if !body.is_empty() {
                comments.push(body.to_owned());
            }
            rest = after.at(end + 3..);
        } else {
            let body = after.trim();
            if !body.is_empty() {
                comments.push(body.to_owned());
            }
            break;
        }
    }
    comments
}

/// Strips `<![CDATA[` and `]]>` delimiters while keeping all CDATA payload text.
pub(super) fn unwrap_cdata_markers(text: &str) -> String {
    if !text.contains("<![CDATA[") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<![CDATA[") {
        out.push_str(rest.at(..start));
        let after = rest.at(start + 9..);
        if let Some(end) = after.find("]]>") {
            out.push_str(after.at(..end));
            rest = after.at(end + 3..);
        } else {
            out.push_str(after);
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Quote-aware, CDATA-aware HTML/XML text + attribute extractor with full
/// XML & HTML5 character entity decoding.
pub(super) fn extract_markup_text_and_attrs(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut text_out = String::with_capacity(src.len());
    let mut attrs_out = String::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if src.at(pos..).starts_with("<![CDATA[") {
            let start = pos + 9;
            if let Some(end_rel) = src.at(start..).find("]]>") {
                text_out.push_str(src.at(start..start + end_rel));
                pos = start + end_rel + 3;
            } else {
                text_out.push_str(src.at(start..));
                break;
            }
            continue;
        }
        if src.at(pos..).starts_with("<!--") {
            let start = pos + 4;
            if let Some(end_rel) = src.at(start..).find("-->") {
                pos = start + end_rel + 3;
            } else {
                break;
            }
            continue;
        }
        if bytes[pos] == b'<' {
            // The redactor reads the text on each side of an image, a code
            // span or a line break as different runs, so the text here gets
            // a line break too. Thus `secret: <img src="u">.` does not give
            // the assignment `secret: .`.
            let name: String = src
                .at(pos + 1..)
                .trim_start_matches('/')
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .map(|ch| ch.to_ascii_lowercase())
                .collect();
            if weavon::ast::is_name!(
                name.as_str(),
                "img" | "br" | "hr" | "input" | "code" | "math" | "svg" | "video" | "audio"
            ) {
                text_out.push('\n');
            }
            pos += 1;
            let mut quote: Option<u8> = None;
            let mut attr_start = 0usize;
            while pos < bytes.len() {
                let b = bytes[pos];
                match quote {
                    Some(q) if b == q => {
                        let raw_attr = src.at(attr_start..pos);
                        if !raw_attr.is_empty() {
                            attrs_out.push('\n');
                            attrs_out.push_str(&decode_html_and_xml_entities(raw_attr));
                        }
                        quote = None;
                        pos += 1;
                    }
                    Some(_) => pos += 1,
                    None if b == b'"' || b == b'\'' => {
                        quote = Some(b);
                        pos += 1;
                        attr_start = pos;
                    }
                    None if b == b'>' => {
                        pos += 1;
                        break;
                    }
                    None => pos += 1,
                }
            }
            continue;
        }
        let next_lt = src.at(pos..).find('<').map_or(bytes.len(), |r| pos + r);
        text_out.push_str(&decode_html_and_xml_entities(src.at(pos..next_lt)));
        pos = next_lt;
    }
    text_out.push_str(&attrs_out);
    text_out
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Decodes XML predefined entities, decimal/hex numeric character references
/// (`&#...;`, `&#x...;`), and HTML5 named character references (`&commat;`, etc.).
pub(super) fn decode_html_and_xml_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.at(..amp));
        let after_amp = rest.at(amp + 1..);
        let search_end = floor_char_boundary(after_amp, 36);
        let semi = after_amp.at(..search_end).find(';');
        let Some(semi) = semi else {
            out.push('&');
            rest = after_amp;
            continue;
        };
        let entity = after_amp.at(..semi);
        let decoded: Option<std::borrow::Cow<'static, str>> = match entity {
            "amp" => Some(std::borrow::Cow::Borrowed("&")),
            "lt" => Some(std::borrow::Cow::Borrowed("<")),
            "gt" => Some(std::borrow::Cow::Borrowed(">")),
            "quot" => Some(std::borrow::Cow::Borrowed("\"")),
            "apos" => Some(std::borrow::Cow::Borrowed("'")),
            _ if entity.starts_with('#') => {
                let body = entity.at(1..);
                let (digits, is_hex) = match body.strip_prefix(['x', 'X']) {
                    Some(hex) => (hex, true),
                    None => (body, false),
                };
                weavon::shared::numeric_entity(digits, is_hex)
                    .map(|ch| std::borrow::Cow::Owned(ch.to_string()))
            }
            _ if !entity.is_empty() && entity.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                weavon::shared::named_entity(&weavon_data::concat2(entity, ";"))
                    .map(std::borrow::Cow::Borrowed)
            }
            _ => None,
        };
        if let Some(val) = decoded {
            out.push_str(&val);
            rest = after_amp.at(semi + 1..);
        } else {
            out.push('&');
            rest = after_amp;
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn unescape_markdown_punctuation(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&next) = chars.peek()
            && next.is_ascii_punctuation()
        {
            out.push(next);
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}
