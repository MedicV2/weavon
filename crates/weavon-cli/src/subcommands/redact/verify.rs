//! The check that a redacted output keeps no sensitive text.

use super::markup::{
    collect_xml_dom_text_and_attrs, decode_html_and_xml_entities, extract_markup_text_and_attrs,
    extract_xml_comments, unescape_markdown_punctuation, unwrap_cdata_markers, walk_xml_elements,
};
use super::*;
use weavon::ast::slicing::SliceExt as _;

/// Structured result of an independent post-write redaction verification pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationReport {
    /// Target format that was verified (e.g. `pdf`, `docx`, `markdown`, `html`).
    pub format: String,
    /// `true` iff zero sensitive tokens or forbidden metadata/revision leaks survived.
    pub passed: bool,
    /// Verification layers executed.
    pub checks: Vec<String>,
    /// Exact leak locations and categories found (never echoes sensitive text).
    pub leaks: Vec<RedactionLeak>,
}

impl VerificationReport {
    /// Formats a human-readable verification summary.
    pub fn format_human(&self) -> String {
        let mut out = String::new();
        let status = if self.passed { "PASS" } else { "FAIL" };
        let _ = writeln!(
            out,
            "Verification: {status} (format: {}, {} leak(s), {} check(s))",
            self.format,
            self.leaks.len(),
            self.checks.len()
        );
        for leak in &self.leaks {
            let _ = writeln!(
                out,
                "  - [{}] {}: {}",
                leak.category, leak.location, leak.detail
            );
        }
        out
    }
}

/// Independently re-reads and verifies written output bytes against the active
/// [`RedactOptions`], redacted literal tokens, stripped metadata values,
/// Word revision/comment/metadata rules, PDF text/stream/ActualText/Alt/Info/XMP/URI
/// surfaces, and embedded image metadata chunks.
pub fn verify_redacted_output(
    written_bytes: &[u8],
    format: &str,
    options: &RedactOptions,
    redacted_tokens: &[String],
    removed_metadata: &[String],
) -> Result<VerificationReport> {
    let mut verifier = RedactionVerifier::new(options, redacted_tokens, removed_metadata)?;
    let mut leaks = Vec::new();
    let mut checks = Vec::new();

    if format == FormatId::Pdf || written_bytes.starts_with(b"%PDF-") {
        verify_pdf(written_bytes, &mut verifier, &mut checks, &mut leaks)?;
    } else if matches!(
        FormatId::from_name(format),
        Some(FormatId::Docx | FormatId::Epub | FormatId::Odt)
    ) || written_bytes.starts_with(b"PK\x03\x04")
    {
        verify_zip_container(
            written_bytes,
            format,
            &mut verifier,
            &mut checks,
            &mut leaks,
        )?;
    } else {
        verify_text_output(
            written_bytes,
            format,
            &mut verifier,
            &mut checks,
            &mut leaks,
        );
    }

    let passed = leaks.is_empty() && !verifier.budget_exceeded();
    Ok(VerificationReport {
        format: format.to_owned(),
        passed,
        checks,
        leaks,
    })
}

fn verify_pdf(
    bytes: &[u8],
    verifier: &mut RedactionVerifier,
    checks: &mut Vec<String>,
    leaks: &mut Vec<RedactionLeak>,
) -> Result<()> {
    checks.push("pdf.reader_ast".to_owned());
    let mut ctx = Context::pure();
    let doc = weavon_pdf::read_pdf(bytes, &ReaderOptions::default(), &mut ctx)?;
    for diag in ctx.diagnostics() {
        if diag.code == weavon_pdf::STREAM_SKIPPED_DIAGNOSTIC_CODE
            || diag.code == weavon_pdf::PAGE_TRUNCATED_DIAGNOSTIC_CODE
        {
            leaks.push(RedactionLeak {
                location: "pdf:reader_ast".to_owned(),
                category: "AUDIT_INCOMPLETE".to_owned(),
                detail: diag.message.clone(),
            });
        }
    }
    let ast_text = weavon::shared::stringify_blocks(&doc.blocks);
    verifier.scan_text("pdf:reader_ast", &ast_text, leaks);

    checks.push("pdf.audit_surface".to_owned());
    let surface = weavon_pdf::extract_pdf_audit_surface(bytes)?;
    for reason in &surface.incomplete_reasons {
        leaks.push(RedactionLeak {
            location: "pdf:audit".to_owned(),
            category: "AUDIT_INCOMPLETE".to_owned(),
            detail: reason.clone(),
        });
    }
    for (page, text) in &surface.page_texts {
        verifier.scan_text(
            &weavon::ast::join_text!("pdf:page-", page, ":text"),
            text,
            leaks,
        );
    }
    for (page, stream) in &surface.raw_stream_texts {
        verifier.scan_text(
            &weavon::ast::join_text!("pdf:page-", page, ":stream"),
            stream,
            leaks,
        );
    }
    for (loc, val) in &surface.actual_texts {
        verifier.scan_text(loc, val, leaks);
    }
    for (loc, val) in &surface.alt_texts {
        verifier.scan_text(loc, val, leaks);
    }
    for (loc, val) in &surface.link_uris {
        verifier.scan_text(loc, val, leaks);
    }
    for (key, val) in &surface.info_entries {
        let loc = weavon_data::concat2("pdf:info:/", key);
        verifier.scan_metadata_text(&loc, val, leaks);
        if verifier.scrubs_metadata()
            && weavon::ast::is_name!(key.as_str(), "Title" | "Author" | "Subject" | "Keywords")
            && !val.trim().is_empty()
        {
            leaks.push(RedactionLeak {
                location: loc,
                category: "PDF_METADATA".to_owned(),
                detail: weavon::ast::join_text!(
                    "PDF /Info /",
                    key,
                    " must be empty when metadata scrubbing is enabled."
                ),
            });
        }
    }
    if let Some(xmp) = &surface.xmp_metadata {
        scan_xmp_metadata("pdf:xmp", xmp, true, verifier, leaks);
    }
    for (loc, xmp) in &surface.extra_xmp {
        scan_xmp_metadata(loc, xmp, false, verifier, leaks);
    }
    checks.push("pdf.embedded_images".to_owned());
    for (loc, img_bytes) in &surface.embedded_jpegs {
        for finding in image_metadata_leaks(img_bytes) {
            leaks.push(RedactionLeak {
                location: loc.clone(),
                category: "IMAGE_METADATA".to_owned(),
                detail: finding,
            });
        }
    }
    Ok(())
}

fn scan_xmp_metadata(
    loc: &str,
    xmp: &str,
    check_creator_scrubbed: bool,
    verifier: &mut RedactionVerifier,
    leaks: &mut Vec<RedactionLeak>,
) {
    let decoded = decode_html_and_xml_entities(&unwrap_cdata_markers(xmp));
    verifier.scan_metadata_text(loc, &decoded, leaks);
    for comment in extract_xml_comments(xmp) {
        verifier.scan_metadata_text(&weavon_data::concat2(loc, ":comment"), &comment, leaks);
    }
    if let Ok(doc) = xml::parse(xmp, &XmlLimits::default(), XmlOptions::default()) {
        let dom_text = collect_xml_dom_text_and_attrs(&doc.root);
        verifier.scan_metadata_text(loc, &dom_text, leaks);
        if check_creator_scrubbed && verifier.scrubs_metadata() {
            for name in ["creator", "title"] {
                let mut present = false;
                walk_xml_elements(&doc.root, |elem| {
                    if is_ns_element(elem, &[DC_NS], Some("dc"), &[name])
                        && !elem.all_text().trim().is_empty()
                    {
                        present = true;
                    }
                });
                if present {
                    leaks.push(RedactionLeak {
                        location: weavon_data::concat3(loc, ":dc:", name),
                        category: "PDF_METADATA".to_owned(),
                        detail: weavon_data::concat3(
                            "XMP <dc:",
                            name,
                            "> survived despite metadata scrubbing.",
                        ),
                    });
                }
            }
        }
    } else {
        leaks.push(RedactionLeak {
            location: loc.to_owned(),
            category: "AUDIT_INCOMPLETE".to_owned(),
            detail: "XMP metadata XML could not be parsed cleanly during verification.".to_owned(),
        });
    }
}

fn verify_zip_container(
    bytes: &[u8],
    format: &str,
    verifier: &mut RedactionVerifier,
    checks: &mut Vec<String>,
    leaks: &mut Vec<RedactionLeak>,
) -> Result<()> {
    checks.push(weavon_data::concat2(format, ".zip_parts"));
    let mut archive = Archive::open(bytes, ArchiveLimits::default()).map_err(|err| {
        crate::app_err_fmt(format_args!(
            "Cannot re-open written {format} archive: {err}"
        ))
    })?;
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let is_docx = format == FormatId::Docx || names.iter().any(|n| n == "word/document.xml");
    if is_docx {
        checks.push("docx.revisions_and_comments".to_owned());
        checks.push("docx.docprops_metadata".to_owned());
    }
    checks.push(weavon_data::concat2(format, ".embedded_images"));

    let xml_limits = XmlLimits::default();
    let xml_options = XmlOptions {
        html_entities: true,
        extra_entities: None,
    };

    for name in names {
        let Some(data) = archive.read(&name).map_err(|err| {
            crate::app_err_fmt(format_args!("Cannot read {format} entry {name}: {err}"))
        })?
        else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let is_image = lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".png")
            || lower.ends_with(".gif")
            || data.starts_with(b"\xff\xd8")
            || data.starts_with(b"\x89PNG\r\n\x1a\n")
            || data.starts_with(b"GIF");
        if is_image {
            for finding in image_metadata_leaks(&data) {
                leaks.push(RedactionLeak {
                    location: weavon_data::concat3(format, ":", &name),
                    category: "IMAGE_METADATA".to_owned(),
                    detail: finding,
                });
            }
            continue;
        }
        let is_xml_part = lower.ends_with(".xml")
            || lower.ends_with(".rels")
            || lower.ends_with(".xhtml")
            || lower.ends_with(".opf")
            || lower.ends_with(".ncx")
            || lower.ends_with(".svg");
        let is_text_part = is_xml_part
            || lower.ends_with(".html")
            || lower.ends_with(".htm")
            || lower.ends_with(".txt")
            || lower.ends_with(".css")
            || lower.ends_with(".json")
            || name == "mimetype";
        if !is_text_part {
            continue;
        }
        let loc = weavon_data::concat3(format, ":", &name);
        let Some(text) = decode_xml_bytes(&data) else {
            leaks.push(RedactionLeak {
                location: loc,
                category: "AUDIT_INCOMPLETE".to_owned(),
                detail: "Archive text/XML entry could not be decoded as UTF-8 or UTF-16."
                    .to_owned(),
            });
            continue;
        };
        let is_meta_part = name.starts_with("docProps/") || name == "meta.xml";
        let scan_surface = |verifier: &mut RedactionVerifier,
                            loc: &str,
                            content: &str,
                            leaks: &mut Vec<RedactionLeak>| {
            if is_meta_part {
                verifier.scan_metadata_text(loc, content, leaks);
            } else {
                verifier.scan_text(loc, content, leaks);
            }
        };

        for comment in extract_xml_comments(&text) {
            let decoded_comment = decode_html_and_xml_entities(&comment);
            scan_surface(
                verifier,
                &weavon_data::concat2(&loc, ":comment"),
                &decoded_comment,
                leaks,
            );
        }

        if is_xml_part {
            match xml::parse(&text, &xml_limits, xml_options) {
                Ok(doc) => {
                    if is_docx {
                        docx_part_leaks(&doc.root, &name, &loc, verifier.scrubs_metadata(), leaks);
                    }
                    let plain = collect_xml_dom_text_and_attrs(&doc.root);
                    scan_surface(verifier, &loc, &plain, leaks);
                }
                Err(err) => {
                    leaks.push(RedactionLeak {
                        location: loc.clone(),
                        category: "AUDIT_INCOMPLETE".to_owned(),
                        detail: weavon::ast::join_text!(
                            "XML part failed bounded parse during verification: ",
                            err
                        ),
                    });
                    let fallback = extract_markup_text_and_attrs(&text);
                    scan_surface(verifier, &loc, &fallback, leaks);
                }
            }
        } else if lower.ends_with(".html") || lower.ends_with(".htm") {
            let plain = extract_markup_text_and_attrs(&text);
            scan_surface(verifier, &loc, &plain, leaks);
        } else {
            scan_surface(verifier, &loc, &text, leaks);
            let decoded = decode_html_and_xml_entities(&unwrap_cdata_markers(&text));
            if decoded != text {
                scan_surface(verifier, &loc, &decoded, leaks);
            }
        }
    }
    Ok(())
}

/// Finds the revisions, the comments and the metadata in a DOCX XML part
/// that the scrub removes. Each element name gives one leak.
fn docx_part_leaks(
    root: &XmlElement,
    name: &str,
    loc: &str,
    scrubs_metadata: bool,
    leaks: &mut Vec<RedactionLeak>,
) {
    let mut seen_rev: HashSet<String> = HashSet::new();
    let mut seen_comment: HashSet<String> = HashSet::new();
    let mut seen_core: HashSet<String> = HashSet::new();
    let mut seen_app: HashSet<String> = HashSet::new();
    walk_xml_elements(root, |elem| {
        if is_wml_element(elem, WML_FORBIDDEN_REVISIONS)
            && seen_rev.insert(elem.name.local.to_string())
        {
            leaks.push(RedactionLeak {
                location: loc.to_owned(),
                category: "DOCX_REVISION".to_owned(),
                detail: weavon::ast::join_text!(
                    "Revision element <",
                    elem.name.local,
                    "> survived in DOCX XML."
                ),
            });
        }
        if is_wml_element(elem, WML_FORBIDDEN_COMMENTS)
            && seen_comment.insert(elem.name.local.to_string())
        {
            leaks.push(RedactionLeak {
                location: loc.to_owned(),
                category: "DOCX_COMMENT".to_owned(),
                detail: weavon::ast::join_text!(
                    "Word comment element <",
                    elem.name.local,
                    "> survived in DOCX XML."
                ),
            });
        }
        if scrubs_metadata && name == "docProps/core.xml" {
            let is_core_meta =
                is_ns_element(
                    elem,
                    &[DC_NS],
                    Some("dc"),
                    &["creator", "subject", "description"],
                ) || is_ns_element(elem, &[CP_NS], Some("cp"), &["lastModifiedBy", "keywords"]);
            if is_core_meta
                && !elem.all_text().trim().is_empty()
                && seen_core.insert(elem.name.local.to_string())
            {
                leaks.push(RedactionLeak {
                    location: weavon_data::concat3(loc, ":", &(elem.name.local)),
                    category: "DOCX_METADATA".to_owned(),
                    detail: weavon::ast::join_text!(
                        "Non-empty <",
                        elem.name.local,
                        "> survived in docProps/core.xml."
                    ),
                });
            }
        }
        if scrubs_metadata
            && name == "docProps/app.xml"
            && is_ns_element(elem, &[EP_NS, EP_STRICT_NS], None, &["Company", "Manager"])
            && !elem.all_text().trim().is_empty()
            && seen_app.insert(elem.name.local.to_string())
        {
            leaks.push(RedactionLeak {
                location: weavon_data::concat3(loc, ":", &(elem.name.local)),
                category: "DOCX_METADATA".to_owned(),
                detail: weavon::ast::join_text!(
                    "Non-empty <",
                    elem.name.local,
                    "> survived in docProps/app.xml."
                ),
            });
        }
    });
}

fn verify_text_output(
    bytes: &[u8],
    format: &str,
    verifier: &mut RedactionVerifier,
    checks: &mut Vec<String>,
    leaks: &mut Vec<RedactionLeak>,
) {
    checks.push(weavon_data::concat2(format, ".text_scan"));
    let text =
        decode_xml_bytes(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned());
    let loc = weavon_data::concat2(format, ":output");
    verifier.scan_text(&loc, &text, leaks);

    let decoded = decode_html_and_xml_entities(&unwrap_cdata_markers(&text));
    if decoded != text {
        verifier.scan_text(&weavon_data::concat2(&loc, ":decoded"), &decoded, leaks);
    }

    let is_markup = matches!(
        FormatId::from_name(format),
        Some(
            FormatId::Html
                | FormatId::Html4
                | FormatId::Html5
                | FormatId::Xml
                | FormatId::Docbook
                | FormatId::Docbook4
                | FormatId::Docbook5
                | FormatId::Jats
                | FormatId::Tei
                | FormatId::Icml
                | FormatId::Opendocument
                | FormatId::Fb2
        )
    ) || format == "xhtml";
    if is_markup {
        let markup_plain = extract_markup_text_and_attrs(&text);
        verifier.scan_text(&weavon_data::concat2(&loc, ":markup"), &markup_plain, leaks);
        for comment in extract_xml_comments(&text) {
            let decoded_comment = decode_html_and_xml_entities(&comment);
            verifier.scan_text(
                &weavon_data::concat2(&loc, ":comment"),
                &decoded_comment,
                leaks,
            );
        }
    } else if matches!(
        FormatId::from_name(format),
        Some(
            FormatId::Markdown
                | FormatId::Commonmark
                | FormatId::CommonmarkX
                | FormatId::Gfm
                | FormatId::LlmMarkdown
        )
    ) {
        let unescaped = unescape_markdown_punctuation(&text);
        if unescaped != text {
            verifier.scan_text(&weavon_data::concat2(&loc, ":unescaped"), &unescaped, leaks);
        }
    }

    checks.push(weavon_data::concat2(format, ".embedded_data_uris"));
    let mut cursor = 0usize;
    let mut uri_idx = 0usize;
    while let Some(rel) = text.at(cursor..).find("data:image/") {
        let start = cursor + rel;
        let tail = text.at(start..);
        let end_rel = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | '<'))
            .unwrap_or(tail.len());
        let uri = tail.at(..end_rel);
        uri_idx += 1;
        if let Some((_, img_bytes)) = decode_data_uri(uri, 32 << 20) {
            for finding in image_metadata_leaks(&img_bytes) {
                leaks.push(RedactionLeak {
                    location: weavon::ast::join_text!(format, ":data-uri-", uri_idx),
                    category: "IMAGE_METADATA".to_owned(),
                    detail: finding,
                });
            }
        }
        cursor = start + end_rel.max(1);
    }
}
