use super::*;
use weavon_ast::slicing::SliceExt as _;

pub(super) fn extract_xmp(doc: &mut Document<'_>, catalog: &Dict) -> Option<String> {
    let Ok(Object::Stream(stream)) = doc.lookup(catalog, "Metadata") else {
        return None;
    };
    let decoded = match doc.decode_stream(&stream) {
        Ok(Ok(bytes)) => bytes,
        _ => doc.encoded_stream_bytes(&stream).ok()??.into_owned(),
    };
    String::from_utf8(decoded).ok()
}

pub(super) fn tag_has_attribute(tag: &str, prop: &str, expected: &str) -> bool {
    let inner = tag
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .map(str::trim)
        .unwrap_or("");
    if inner.is_empty()
        || inner.starts_with('/')
        || inner.starts_with('!')
        || inner.starts_with('?')
    {
        return false;
    }
    let inner = inner.strip_suffix('/').unwrap_or(inner).trim_end();
    let Some(after_name_idx) = inner.find(|c: char| c.is_ascii_whitespace()) else {
        return false;
    };
    let mut rest = inner.at(after_name_idx..).trim_start();
    while !rest.is_empty() {
        let name_end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let name = rest.at(..name_end);
        if name.is_empty() {
            break;
        }
        rest = rest.at(name_end..).trim_start();
        let Some(after_eq) = rest.strip_prefix('=') else {
            break;
        };
        rest = after_eq.trim_start();
        let (quote, after_quote) = if let Some(s) = rest.strip_prefix('"') {
            ('"', s)
        } else if let Some(s) = rest.strip_prefix('\'') {
            ('\'', s)
        } else {
            break;
        };
        let Some(val_end) = after_quote.find(quote) else {
            break;
        };
        let val = after_quote.at(..val_end);
        if name == prop
            && decode_xml_entities(val)
                .trim()
                .eq_ignore_ascii_case(expected)
        {
            return true;
        }
        rest = after_quote.at(val_end + quote.len_utf8()..).trim_start();
    }
    false
}

pub(super) fn xmp_has_attribute(xml: &str, prop: &str, expected: &str) -> bool {
    let mut rest = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("<!--") {
            match after.find("-->") {
                Some(end) => rest = after.at(end + 3..),
                None => break,
            }
        } else if let Some(after) = rest.strip_prefix("<![CDATA[") {
            match after.find("]]>") {
                Some(end) => rest = after.at(end + 3..),
                None => break,
            }
        } else if let Some(after) = rest.strip_prefix("<?") {
            match after.find("?>") {
                Some(end) => rest = after.at(end + 2..),
                None => break,
            }
        } else if rest.starts_with('<') {
            let Some(tag) = scan_xml_tag(rest) else {
                break;
            };
            if tag_has_attribute(tag, prop, expected) {
                return true;
            }
            rest = rest.at(tag.len()..);
        } else {
            let step = rest.chars().next().map_or(0, char::len_utf8);
            match rest.at(step..).find('<') {
                Some(next_lt) => rest = rest.at(step + next_lt..),
                None => break,
            }
        }
    }
    false
}

pub(super) fn xmp_property_equals(xml: &str, prop: &str, expected: &str) -> bool {
    if let Some(inner) = extract_xmp_element_text(xml, prop)
        && inner.trim().eq_ignore_ascii_case(expected)
    {
        return true;
    }
    xmp_has_attribute(xml, prop, expected)
}

pub(super) fn check_pdfa_xmp(xmp: Option<&str>, level: char) -> (bool, String) {
    let Some(xml) = xmp else {
        return (
            false,
            "Catalog is missing readable /Metadata XMP stream.".to_owned(),
        );
    };
    let has_part = xmp_property_equals(xml, "pdfaid:part", "2");
    let expected = if level == 'B' { "B" } else { "U" };
    let has_conf = if level == 'B' {
        xmp_property_equals(xml, "pdfaid:conformance", "B")
            || xmp_property_equals(xml, "pdfaid:conformance", "U")
            || xmp_property_equals(xml, "pdfaid:conformance", "A")
    } else {
        xmp_property_equals(xml, "pdfaid:conformance", "U")
            || xmp_property_equals(xml, "pdfaid:conformance", "A")
    };
    match (has_part, has_conf) {
        (true, true) => (
            true,
            weavon_ast::join_text!(
                "XMP metadata declares pdfaid:part=2 and pdfaid:conformance satisfying ",
                expected,
                "."
            ),
        ),
        (false, _) => (false, "XMP metadata is missing pdfaid:part=2.".to_owned()),
        (true, false) => (
            false,
            weavon_ast::join_text!("XMP metadata is missing pdfaid:conformance=", expected, "."),
        ),
    }
}

pub(super) fn check_pdfua_xmp(xmp: Option<&str>) -> (bool, String) {
    let Some(xml) = xmp else {
        return (
            false,
            "Catalog is missing readable /Metadata XMP stream.".to_owned(),
        );
    };
    if xmp_property_equals(xml, "pdfuaid:part", "1") {
        (true, "XMP metadata declares pdfuaid:part=1.".to_owned())
    } else {
        (false, "XMP metadata is missing pdfuaid:part=1.".to_owned())
    }
}

pub(super) fn check_xmp_title(xmp: Option<&str>) -> (bool, String) {
    let Some(xml) = xmp else {
        return (
            false,
            "XMP metadata stream is missing; cannot verify dc:title.".to_owned(),
        );
    };
    let Some(title) = extract_xmp_element_text(xml, "dc:title") else {
        return (false, "XMP metadata is missing <dc:title>.".to_owned());
    };
    if title.trim().is_empty() {
        (false, "XMP <dc:title> is empty.".to_owned())
    } else {
        (
            true,
            weavon_ast::join_text!(
                "XMP metadata contains non-empty dc:title (",
                title.trim(),
                ")."
            ),
        )
    }
}

pub(super) fn decode_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.at(..amp));
        rest = rest.at(amp + 1..);
        let Some(semi) = rest.find(';') else {
            out.push('&');
            break;
        };
        let entity = rest.at(..semi);
        rest = rest.at(semi + 1..);
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with('#') => {
                let code = if let Some(hex) = entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    entity.at(1..).parse::<u32>().ok()
                };
                if let Some(ch) = code.and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            _ => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
    }
    out.push_str(rest);
    out
}

/// Scans an XML tag starting at `<` (returns bytes consumed past `>`),
/// respecting single- and double-quoted attribute values.
pub(super) fn scan_xml_tag(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut i = 1usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(s.at(..=i)),
            None => {}
        }
        i += 1;
    }
    None
}

/// Extracts decoded text inside the first well-formed `<target>...</target>`
/// element in `xml`, ignoring XML comments (`<!-- ... -->`), processing
/// instructions (`<?...?>`), and CDATA outside the element.
pub(super) fn extract_xmp_element_text(xml: &str, target: &str) -> Option<String> {
    let mut rest = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let mut target_depth = 0usize;
    let mut collected = String::new();
    let mut first_empty = false;

    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("<!--") {
            let end = after.find("-->")?;
            rest = after.at(end + 3..);
            continue;
        }
        if let Some(after) = rest.strip_prefix("<?") {
            let end = after.find("?>")?;
            rest = after.at(end + 2..);
            continue;
        }
        if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after.find("]]>")?;
            if target_depth > 0 {
                collected.push_str(after.at(..end));
            }
            rest = after.at(end + 3..);
            continue;
        }
        if rest.starts_with('<') {
            let tag = scan_xml_tag(rest)?;
            rest = rest.at(tag.len()..);
            let inner = tag.at(1..tag.len() - 1).trim();
            if let Some(close_name) = inner.strip_prefix('/') {
                let name = close_name.trim();
                if target_depth > 0 && name == target {
                    target_depth -= 1;
                    if target_depth == 0 {
                        let decoded = decode_xml_entities(&collected);
                        if !decoded.trim().is_empty() {
                            return Some(decoded);
                        }
                        first_empty = true;
                        collected.clear();
                    }
                }
            } else {
                let self_closing = inner.ends_with('/');
                let name = inner
                    .trim_end_matches('/')
                    .split(|c: char| c.is_ascii_whitespace())
                    .next()
                    .unwrap_or("");
                if name == target {
                    if self_closing {
                        first_empty = true;
                    } else {
                        target_depth += 1;
                    }
                }
            }
            continue;
        }
        let next_lt = rest.find('<').unwrap_or(rest.len());
        if target_depth > 0 {
            collected.push_str(rest.at(..next_lt));
        }
        rest = rest.at(next_lt..);
    }

    first_empty.then(String::new)
}

pub(super) fn extract_stream_xmp(
    doc: &mut Document<'_>,
    dict: &Dict,
    loc: &str,
    surface: &mut PdfAuditSurface,
) {
    let meta_obj = match doc.lookup(dict, "Metadata") {
        Ok(Object::Null) => return,
        Ok(obj) => obj,
        Err(err) => {
            surface.incomplete_reasons.push(weavon_ast::join_text!(
                loc,
                ": could not resolve /Metadata: ",
                err
            ));
            return;
        }
    };
    let Object::Stream(stream) = meta_obj else {
        return;
    };
    let decoded = match doc.decode_stream(&stream) {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(msg)) => {
            surface.incomplete_reasons.push(weavon_ast::join_text!(
                loc,
                ": /Metadata stream decode failed: ",
                msg
            ));
            return;
        }
        Err(err) => {
            surface.incomplete_reasons.push(weavon_ast::join_text!(
                loc,
                ": /Metadata stream budget error: ",
                err
            ));
            return;
        }
    };
    match decode_xmp_text(&decoded) {
        Some(xml) if !xml.is_empty() => surface.extra_xmp.push((loc.to_owned(), xml)),
        Some(_) => {}
        None => surface.incomplete_reasons.push(weavon_ast::join_text!(
            loc,
            ": /Metadata stream is not valid UTF-8 or UTF-16"
        )),
    }
}

pub(super) fn decode_xmp_text(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if rest.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_be_bytes(c))
            .collect();
        return String::from_utf16(&units).ok();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if rest.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        return String::from_utf16(&units).ok();
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    std::str::from_utf8(body).ok().map(str::to_owned)
}
