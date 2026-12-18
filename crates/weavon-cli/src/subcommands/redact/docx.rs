//! The deep scrub of a DOCX package and of the XML of its parts.

use super::markup::walk_xml_elements;
use super::*;
use weavon::ast::slicing::EditExt as _;
use weavon::shared::IntoText;

const WML_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

const WML_STRICT_NS: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";

pub(super) const DC_NS: &str = "http://purl.org/dc/elements/1.1/";

pub(super) const CP_NS: &str =
    "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";

pub(super) const EP_NS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties";

pub(super) const EP_STRICT_NS: &str =
    "http://purl.oclc.org/ooxml/officeDocument/extendedProperties";

const WML_STRIP_ELEMENTS: &str = "del delText moveFrom rPrChange pPrChange tblPrChange trPrChange tcPrChange sectPrChange numberingChange commentRangeStart commentRangeEnd commentReference comment";

const WML_UNWRAP_ELEMENTS: &str = "ins moveTo";

pub(super) const WML_FORBIDDEN_REVISIONS: &str = "ins del delText moveFrom moveTo rPrChange pPrChange tblPrChange trPrChange tcPrChange sectPrChange numberingChange";

pub(super) const WML_FORBIDDEN_COMMENTS: &str =
    "comment commentRangeStart commentRangeEnd commentReference";

pub(super) fn is_wml_element(elem: &XmlElement, locals: &str) -> bool {
    if !locals
        .split_ascii_whitespace()
        .any(|n| n == elem.name.local)
    {
        return false;
    }
    match elem.name.ns.as_deref() {
        Some(ns) => ns == WML_NS || ns == WML_STRICT_NS,
        None => elem.name.prefix.as_deref() == Some("w"),
    }
}

pub(super) fn is_ns_element(
    elem: &XmlElement,
    uris: &[&str],
    fallback_prefix: Option<&str>,
    locals: &[&str],
) -> bool {
    if !locals.contains(&elem.name.local.as_str()) {
        return false;
    }
    match elem.name.ns.as_deref() {
        Some(ns) => uris.contains(&ns),
        None => fallback_prefix.is_none() || elem.name.prefix.as_deref() == fallback_prefix,
    }
}

/// Decodes XML/HTML/text bytes supporting UTF-8 (with optional BOM) and
/// UTF-16LE / UTF-16BE (with BOM or standard XML declaration byte patterns).
pub(super) fn decode_xml_bytes(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest).ok().map(str::to_owned);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16_bytes(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16_bytes(rest, false);
    }
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) {
        if bytes.starts_with(b"<\0?\0") || bytes.starts_with(b"<\0") {
            return decode_utf16_bytes(bytes, true);
        }
        if bytes.starts_with(b"\0<\0?") || bytes.starts_with(b"\0<") {
            return decode_utf16_bytes(bytes, false);
        }
    }
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

fn decode_utf16_bytes(bytes: &[u8], little_endian: bool) -> Option<String> {
    let (chunks, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let units = chunks.iter().map(|&pair| {
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    let mut out = String::with_capacity(chunks.len());
    for ch in char::decode_utf16(units) {
        out.push(ch.ok()?);
    }
    Some(out)
}

/// Harvests sensitive deleted text, comments, and author/creator metadata from
/// the raw input archive or PDF so `--verify` can prove none of it survived
/// into the written output.
pub(super) fn harvest_input_sensitive_artifacts(bytes: &[u8]) -> (Vec<String>, Vec<String>) {
    let mut tokens: HashSet<String> = HashSet::new();
    let mut meta_vals: HashSet<String> = HashSet::new();
    if bytes.starts_with(b"PK\x03\x04")
        && let Ok(mut archive) = Archive::open(bytes, ArchiveLimits::default())
    {
        let names: Vec<String> = archive
            .entry_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let limits = XmlLimits::default();
        for name in names {
            let Ok(Some(data)) = archive.read(&name) else {
                continue;
            };
            let Some(xml_text) = decode_xml_bytes(&data) else {
                continue;
            };
            let Ok(doc) = xml::parse(&xml_text, &limits, XmlOptions::default()) else {
                continue;
            };
            if name == "word/document.xml"
                || name.starts_with("word/header")
                || name.starts_with("word/footer")
                || name == "word/footnotes.xml"
                || name == "word/endnotes.xml"
            {
                walk_xml_elements(&doc.root, |elem| {
                    if is_wml_element(elem, "delText") {
                        let text = elem.all_text();
                        let trimmed = text.trim();
                        if trimmed.len() >= 3 {
                            tokens.insert(trimmed.to_owned());
                        }
                    }
                });
            } else if name == "word/comments.xml" {
                walk_xml_elements(&doc.root, |elem| {
                    if is_wml_element(elem, "comment") {
                        let text = elem.all_text();
                        let trimmed = text.trim();
                        if trimmed.len() >= 3 {
                            tokens.insert(trimmed.to_owned());
                        }
                    }
                });
            } else if name == "docProps/core.xml" {
                walk_xml_elements(&doc.root, |elem| {
                    let is_meta = is_ns_element(
                        elem,
                        &[DC_NS],
                        Some("dc"),
                        &["creator", "subject", "description"],
                    ) || is_ns_element(
                        elem,
                        &[CP_NS],
                        Some("cp"),
                        &["lastModifiedBy", "keywords"],
                    );
                    if is_meta {
                        let text = elem.all_text();
                        let trimmed = text.trim();
                        if trimmed.len() >= 3 {
                            meta_vals.insert(trimmed.to_owned());
                        }
                    }
                });
            } else if name == "docProps/app.xml" {
                walk_xml_elements(&doc.root, |elem| {
                    if is_ns_element(elem, &[EP_NS, EP_STRICT_NS], None, &["Company", "Manager"]) {
                        let text = elem.all_text();
                        let trimmed = text.trim();
                        if trimmed.len() >= 3 {
                            meta_vals.insert(trimmed.to_owned());
                        }
                    }
                });
            }
        }
    } else if bytes.starts_with(b"%PDF-")
        && let Ok(surface) = weavon_pdf::extract_pdf_audit_surface(bytes)
    {
        for (key, value) in surface.info_entries {
            if weavon::ast::is_name!(key.as_str(), "Author" | "Subject" | "Keywords")
                && value.trim().len() >= 3
            {
                meta_vals.insert(value.trim().to_owned());
            }
        }
    }
    let mut tokens: Vec<String> = tokens.into_iter().collect();
    tokens.sort_cold();
    let mut meta_vals: Vec<String> = meta_vals.into_iter().collect();
    meta_vals.sort_cold();
    (tokens, meta_vals)
}

/// Deep-scrubs a written DOCX ZIP archive in memory:
/// - strips all WordprocessingML `<del>`, `<delText>`, `<moveFrom>`, `<rPrChange>`, `<pPrChange>`,
///   and comment range/reference elements using bounded namespace-aware XML parsing;
/// - unwraps `<ins>` and `<moveTo>` revision markers;
/// - clears `word/comments.xml` and removes extended comment parts;
/// - scrubs author/creator/lastModifiedBy/company/manager metadata in `docProps/core.xml`,
///   `docProps/app.xml`, and `docProps/custom.xml` when `scrubs_metadata` is enabled;
/// - strips EXIF/XMP/comment metadata from every embedded JPEG/PNG/GIF under `word/media/`.
pub fn deep_scrub_docx(bytes: &[u8], scrubs_metadata: bool) -> Result<Vec<u8>> {
    let mut archive = Archive::open(bytes, ArchiveLimits::default()).map_err(|err| {
        crate::app_err_fmt(format_args!(
            "Cannot open DOCX archive for deep scrub: {err}"
        ))
    })?;
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut writer = ArchiveWriter::new();
    for name in names {
        if weavon::ast::is_name!(
            name.as_str(),
            "word/commentsExtended.xml" | "word/commentsIds.xml" | "word/commentsExtensible.xml"
        ) {
            continue;
        }
        let Some(data) = archive.read(&name).map_err(|err| {
            crate::app_err_fmt(format_args!("Cannot read DOCX entry {name}: {err}"))
        })?
        else {
            continue;
        };
        let out_bytes = if name == "word/comments.xml" {
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" />"#
            )
            .as_bytes()
            .to_vec()
        } else if scrubs_metadata && name == "docProps/core.xml" {
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" "#,
                r#"xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" "#,
                r#"xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">"#,
                r#"<dc:title></dc:title><dc:creator></dc:creator><cp:keywords></cp:keywords></cp:coreProperties>"#
            )
            .as_bytes()
            .to_vec()
        } else if scrubs_metadata && name == "docProps/app.xml" {
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" />"#
            )
            .as_bytes()
            .to_vec()
        } else if scrubs_metadata && name == "docProps/custom.xml" {
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" "#,
                r#"xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes" />"#
            )
            .as_bytes()
            .to_vec()
        } else if name == "word/document.xml"
            || name.starts_with("word/header")
            || name.starts_with("word/footer")
            || name == "word/footnotes.xml"
            || name == "word/endnotes.xml"
        {
            let xml_text = decode_xml_bytes(&data).ok_or_else(|| {
                crate::app_err_fmt(format_args!(
                    "DOCX XML part {name} is not valid UTF-8 or UTF-16."
                ))
            })?;
            scrub_docx_body_xml(&xml_text)?.into_bytes()
        } else if name.starts_with("word/media/") {
            scrub_image_metadata(&data).unwrap_or(data)
        } else {
            data
        };
        writer.write_deflated(&name, &out_bytes).map_err(|err| {
            crate::app_err_fmt(format_args!("Cannot write DOCX entry {name}: {err}"))
        })?;
    }
    writer.finish().map_err(|err| {
        crate::app_err_fmt(format_args!("Cannot finalize scrubbed DOCX archive: {err}"))
    })
}

fn scrub_docx_body_xml(xml_text: &str) -> Result<String> {
    let mut doc =
        xml::parse(xml_text, &XmlLimits::default(), XmlOptions::default()).map_err(|err| {
            crate::app_err_fmt(format_args!("Cannot parse DOCX XML for scrubbing: {err}"))
        })?;
    scrub_wml_element_tree(&mut doc.root);
    let mut out = String::with_capacity(xml_text.len() + 64);
    out.push_str(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#);
    doc.root.write_to(&mut out);
    Ok(out)
}

/// Iteratively strips deleted/comment WML elements and unwraps insertion/moveTo
/// markers without recursion on tree depth.
fn scrub_wml_element_tree(root: &mut XmlElement) {
    struct Frame {
        elem: XmlElement,
        next_child: usize,
        out_children: Vec<XmlNode>,
    }

    let root_taken = std::mem::replace(
        root,
        XmlElement {
            name: root.name.clone(),
            attrs: Vec::new(),
            ns_decls: Vec::new(),
            children: Vec::new(),
        },
    );
    let mut frames = vec![Frame {
        elem: root_taken,
        next_child: 0,
        out_children: Vec::new(),
    }];

    while let Some(frame) = frames.last_mut() {
        if frame.next_child < frame.elem.children.len() {
            let idx = frame.next_child;
            frame.next_child += 1;
            let node =
                std::mem::replace(&mut frame.elem.children[idx], XmlNode::Text("".into_text()));
            match node {
                XmlNode::Text(t) => frame.out_children.push(XmlNode::Text(t)),
                XmlNode::Element(mut child) => {
                    if is_wml_element(&child, WML_STRIP_ELEMENTS) {
                        continue;
                    }
                    if is_wml_element(&child, WML_UNWRAP_ELEMENTS) {
                        // Propagate any xmlns declarations on the unwrapped element onto its
                        // child elements so namespace bindings stay intact.
                        if !child.ns_decls.is_empty() {
                            for grand in &mut child.children {
                                if let XmlNode::Element(gel) = grand {
                                    for decl in &child.ns_decls {
                                        if !gel.ns_decls.iter().any(|(p, _)| *p == decl.0) {
                                            gel.ns_decls.push(decl.clone());
                                        }
                                    }
                                }
                            }
                        }
                        // Splice unwrapped children directly into the current frame's remaining queue.
                        let rest = frame.elem.children.split_from(frame.next_child);
                        frame.elem.children.extend(child.children);
                        frame.elem.children.extend(rest);
                        continue;
                    }
                    frames.push(Frame {
                        elem: child,
                        next_child: 0,
                        out_children: Vec::new(),
                    });
                }
            }
        } else {
            let Some(mut finished) = frames.pop() else {
                break;
            };
            finished.elem.children = finished.out_children;
            if let Some(parent) = frames.last_mut() {
                parent.out_children.push(XmlNode::Element(finished.elem));
            } else {
                *root = finished.elem;
            }
        }
    }
}
