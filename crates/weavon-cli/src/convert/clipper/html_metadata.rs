//! The metadata of a clipped HTML page. It reads the `<meta>` tags and the
//! JSON-LD scripts of the page and merges them into the document.

use super::*;
use weavon::shared::IntoText;

/// Maximum JSON nesting depth when parsing `<script type="application/ld+json">`.
const MAX_JSON_LD_DEPTH: usize = 64;

/// Metadata extracted from OpenGraph `<meta>` tags, standard `<meta name=...>`
/// tags, and `<script type="application/ld+json">` blocks before readability
/// strips `<head>` and scripts.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ExtractedMetadata {
    pub(super) og_title: Option<String>,
    pub(super) og_description: Option<String>,
    pub(super) og_authors: Vec<String>,
    pub(super) og_date: Option<String>,
    pub(super) ld_title: Option<String>,
    pub(super) ld_description: Option<String>,
    pub(super) ld_authors: Vec<String>,
    pub(super) ld_date: Option<String>,
    pub(super) meta_description: Option<String>,
    pub(super) meta_authors: Vec<String>,
    pub(super) meta_date: Option<String>,
}

pub(super) fn merge_metadata(doc: &mut Pandoc, extracted: ExtractedMetadata) {
    if let Some(title) = extracted.og_title.or(extracted.ld_title) {
        doc.meta
            .insert("title", MetaValue::MetaString(title.into_text()));
    }
    if doc.meta.get("description").is_none()
        && let Some(description) = extracted
            .og_description
            .or(extracted.ld_description)
            .or(extracted.meta_description)
    {
        doc.meta.insert(
            "description",
            MetaValue::MetaString(description.into_text()),
        );
    }
    if doc.meta.get("author").is_none() {
        let authors = if !extracted.og_authors.is_empty() {
            extracted.og_authors
        } else if !extracted.ld_authors.is_empty() {
            extracted.ld_authors
        } else {
            extracted.meta_authors
        };
        if !authors.is_empty() {
            let value = MetaValue::MetaList(
                authors
                    .into_iter()
                    .map(|author| MetaValue::MetaString(author.into_text()))
                    .collect(),
            );
            doc.meta.insert("author", value);
        }
    }
    if doc.meta.get("date").is_none()
        && let Some(date) = extracted
            .og_date
            .or(extracted.ld_date)
            .or(extracted.meta_date)
    {
        doc.meta
            .insert("date", MetaValue::MetaString(date.into_text()));
    }
}

fn push_unique(list: &mut Vec<String>, value: String) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return;
    }
    if !list.iter().any(|existing| existing == trimmed) {
        list.push(trimmed.to_owned());
    }
}

fn set_if_empty(slot: &mut Option<String>, value: String) {
    let trimmed = value.trim();
    if slot.is_none() && !trimmed.is_empty() {
        *slot = Some(trimmed.to_owned());
    }
}

/// Scans `<meta>` tags and `<script type="application/ld+json">` elements in
/// raw HTML without allocating a full DOM tree.
pub(super) fn extract_html_metadata(html: &str) -> ExtractedMetadata {
    let mut out = ExtractedMetadata::default();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = html.at(i..).find('<') else {
            break;
        };
        let start = i + rel;
        if html.at(start..).starts_with("<!--") {
            i = match html.at(start + 4..).find("-->") {
                Some(end) => start + 4 + end + 3,
                None => bytes.len(),
            };
            continue;
        }
        let after_lt = start + 1;
        let name_end = scan_tag_name(bytes, after_lt);
        let tag_name = html.at(after_lt..name_end);
        let Some(tag_close) = find_tag_end(bytes, name_end) else {
            break;
        };
        let attrs_text = html.at(name_end..tag_close);
        if tag_name.eq_ignore_ascii_case("meta") {
            parse_meta_tag(attrs_text, &mut out);
            i = tag_close + 1;
        } else if tag_name.eq_ignore_ascii_case("script") {
            let content_start = tag_close + 1;
            let content_end = find_close_script(html, content_start).unwrap_or(bytes.len());
            if is_json_ld_script(attrs_text) {
                parse_json_ld(html.at(content_start..content_end), &mut out);
            }
            i = content_end;
        } else {
            i = tag_close + 1;
        }
    }
    out
}

fn scan_tag_name(bytes: &[u8], start: usize) -> usize {
    let mut pos = start;
    while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'-') {
        pos += 1;
    }
    pos
}

fn find_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    let mut quote: Option<u8> = None;
    while pos < bytes.len() {
        let b = bytes[pos];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(pos),
            None => {}
        }
        pos += 1;
    }
    None
}

fn find_close_script(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut pos = start;
    while pos < bytes.len() {
        let rel = html.at(pos..).find("</")?;
        let candidate = pos + rel;
        let tail = bytes.get(candidate + 2..)?;
        if tail
            .get(..6)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"script"))
            && tail
                .get(6)
                .is_none_or(|b| matches!(b, b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/'))
        {
            return Some(candidate);
        }
        pos = candidate + 2;
    }
    None
}

fn parse_attributes(text: &str) -> Vec<(String, String)> {
    let bytes = text.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == name_start {
            break;
        }
        let name = text.at(name_start..i).to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            attrs.push((name, String::new()));
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let raw_value = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let quote = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let val = text.at(val_start..i);
            if i < bytes.len() {
                i += 1;
            }
            val
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            text.at(val_start..i)
        };
        attrs.push((name, decode_html_entities(raw_value)));
    }
    attrs
}

fn parse_meta_tag(attrs_text: &str, out: &mut ExtractedMetadata) {
    let attrs = parse_attributes(attrs_text);
    let content = attrs
        .iter()
        .find(|(k, _)| k == "content")
        .map(|(_, v)| v.trim().to_owned());
    let Some(content) = content.filter(|v| !v.is_empty()) else {
        return;
    };
    let property = attrs
        .iter()
        .find(|(k, _)| k == "property")
        .map(|(_, v)| v.trim().to_ascii_lowercase());
    let name = attrs
        .iter()
        .find(|(k, _)| k == "name")
        .map(|(_, v)| v.trim().to_ascii_lowercase());
    match property.as_deref() {
        Some("og:title") => set_if_empty(&mut out.og_title, content),
        Some("og:description") => set_if_empty(&mut out.og_description, content),
        Some("article:author" | "og:article:author") => push_unique(&mut out.og_authors, content),
        Some("article:published_time" | "og:article:published_time") => {
            set_if_empty(&mut out.og_date, content)
        }
        _ => match name.as_deref() {
            Some("description") => set_if_empty(&mut out.meta_description, content),
            Some("author") => push_unique(&mut out.meta_authors, content),
            Some("date" | "pubdate" | "article:published_time" | "dcterms.issued") => {
                set_if_empty(&mut out.meta_date, content)
            }
            _ => {}
        },
    }
}

fn is_json_ld_script(attrs_text: &str) -> bool {
    parse_attributes(attrs_text)
        .iter()
        .find(|(k, _)| k == "type")
        .is_some_and(|(_, v)| parse_media_type(v) == "application/ld+json")
}

fn parse_json_ld(script_body: &str, out: &mut ExtractedMetadata) {
    let trimmed = script_body.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(tape) = weavon::ast::json::parse_value(trimmed, MAX_JSON_LD_DEPTH) else {
        return;
    };
    extract_json_ld_value(tape.root(), out, 0);
}

fn extract_json_ld_value(
    value: weavon::ast::json::JsonValue<'_>,
    out: &mut ExtractedMetadata,
    depth: usize,
) {
    use weavon::ast::json::JsonKind;
    if depth >= 16 {
        return;
    }
    match value.kind() {
        JsonKind::Array => {
            for item in value.items() {
                extract_json_ld_value(item, out, depth + 1);
            }
        }
        JsonKind::Object => {
            let mut headline = None;
            let mut name = None;
            for (key, item) in value.entries() {
                weavon::ast::match_name! { key,
                    "@graph" => extract_json_ld_value(item, out, depth + 1),
                    "headline" => {
                        if let Some(text) = item.as_str() {
                            set_if_empty(&mut headline, text.to_owned());
                        }
                    },
                    "name" => {
                        if let Some(text) = item.as_str() {
                            set_if_empty(&mut name, text.to_owned());
                        }
                    },
                    "description" => {
                        if let Some(text) = item.as_str() {
                            set_if_empty(&mut out.ld_description, text.to_owned());
                        }
                    },
                    "datePublished" => {
                        if let Some(text) = item.as_str() {
                            set_if_empty(&mut out.ld_date, text.to_owned());
                        }
                    },
                    "author" => extract_json_ld_authors(item, &mut out.ld_authors, 0),
                    _ => {}
                }
            }
            if let Some(title) = headline.or(name) {
                set_if_empty(&mut out.ld_title, title);
            }
        }
        _ => {}
    }
}

fn extract_json_ld_authors(
    value: weavon::ast::json::JsonValue<'_>,
    authors: &mut Vec<String>,
    depth: usize,
) {
    use weavon::ast::json::JsonKind;
    if depth >= 8 {
        return;
    }
    match value.kind() {
        JsonKind::String(text) => push_unique(authors, text.to_owned()),
        JsonKind::Array => {
            for item in value.items() {
                extract_json_ld_authors(item, authors, depth + 1);
            }
        }
        JsonKind::Object => {
            for (key, item) in value.entries() {
                if key == "name"
                    && let Some(text) = item.as_str()
                {
                    push_unique(authors, text.to_owned());
                }
            }
        }
        _ => {}
    }
}

fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.at(..amp));
        let after_amp = rest.at(amp + 1..);
        let Some(semi) = after_amp.find(';').filter(|&idx| idx <= 12) else {
            out.push('&');
            rest = after_amp;
            continue;
        };
        let entity = after_amp.at(..semi);
        let decoded = weavon::ast::match_name! { entity,
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{00A0}'),
            _ => entity.strip_prefix('#').and_then(|num| {
                let code =
                    if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()?
                    } else {
                        num.parse::<u32>().ok()?
                    };
                char::from_u32(code)
            }),
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = after_amp.at(semi + 1..);
        } else {
            out.push('&');
            rest = after_amp;
        }
    }
    out.push_str(rest);
    out
}
