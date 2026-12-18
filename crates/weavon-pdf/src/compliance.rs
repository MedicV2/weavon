//! Built-in structural compliance validation for PDF/A-2u (ISO 19005-2) and
//! PDF/UA-1 (ISO 14289-1), plus PDF redaction audit extraction.
//!
//! All parsing reuses the bounded [`crate::reader`] parser and stream decoder
//! so hostile or malformed PDFs cannot cause unbounded memory or CPU use.

use std::collections::HashSet;
use std::fmt::Write as _;

use weavon_ast::json::JsonWriter;
use weavon_core::{Context, Password, Result};

use crate::reader::budget::{Budget, Steps};
use crate::reader::cmap;
use crate::reader::content::{self, ResourceCache, TextRun};
use crate::reader::document::{Document, Page};
use crate::reader::parser::{Dict, Lexer, Object, Parser, Token, is_delimiter, is_white};
use crate::reader::text::text_string;

mod audit;
mod catalog;
mod color;
mod figures;
mod fonts;
mod structure;
mod xmp;

pub use audit::{PdfAuditSurface, extract_pdf_audit_surface, pdf_page_count};
use catalog::{
    check_catalog_lang, check_link_annotations, check_mark_info, check_no_forbidden_actions,
    check_page_tabs, check_viewer_preferences,
};
use color::check_output_intents;
use figures::{check_figure_alt, has_non_empty_pdf_string};
use fonts::check_fonts;
use structure::{
    check_balanced_marked_content, check_heading_hierarchy, check_struct_tree_root, load_role_map,
    page_content_bytes, resolve_role, skip_inline_image_data,
};
use xmp::{check_pdfa_xmp, check_pdfua_xmp, check_xmp_title, extract_stream_xmp, extract_xmp};

/// Maximum number of structure-tree nodes traversed during compliance checks.
const MAX_STRUCT_NODES: usize = 100_000;

/// Maximum number of action/outline nodes visited when checking forbidden actions.
const MAX_ACTION_NODES: usize = 50_000;

/// Maximum number of resource/XObject dictionaries traversed for font or audit inspection.
const MAX_RESOURCE_NODES: usize = 10_000;

/// Maximum nesting depth of Form XObject recursion during compliance and audit walks.
const MAX_XOBJECT_DEPTH: usize = 16;

/// Target PDF compliance standard(s) for [`check_pdf_compliance`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComplianceStandard {
    /// PDF/A-2b (ISO 19005-2, Level B).
    PdfA2b,
    /// PDF/A-2u (ISO 19005-2, Level U).
    PdfA2u,
    /// PDF/UA-1 (ISO 14289-1).
    PdfUa1,
    /// Both PDF/A-2u and PDF/UA-1.
    All,
}

impl ComplianceStandard {
    /// Parses a compliance standard selector: `pdfa-2b`, `a-2b`, `pdfa-2u`, `a-2u`,
    /// `pdfa`, `pdfua-1`, `ua-1`, `pdfua`, or `all`.
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_ascii_lowercase();
        let compact: String = lower
            .chars()
            .filter(|c| !matches!(c, '-' | '_' | '/' | ' '))
            .collect();
        weavon_ast::match_name! { compact.as_str(),
            "pdfa2b" | "a2b" => Some(Self::PdfA2b),
            "pdfa2u" | "a2u" | "pdfa" => Some(Self::PdfA2u),
            "pdfua1" | "ua1" | "pdfua" => Some(Self::PdfUa1),
            "all" | "both" => Some(Self::All),
            _ => None,
        }
    }

    /// Returns the canonical CLI name (`pdfa-2b`, `pdfa-2u`, `pdfua-1`, or `all`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PdfA2b => "pdfa-2b",
            Self::PdfA2u => "pdfa-2u",
            Self::PdfUa1 => "pdfua-1",
            Self::All => "all",
        }
    }
}

/// Result of one individual structural compliance check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComplianceCheck {
    /// Stable check identifier (for example `pdfa.output_intents` or `pdfua.lang`).
    pub id: String,
    /// Standard the check belongs to (`pdfa-2u` or `pdfua-1`).
    pub standard: &'static str,
    /// `true` when the PDF satisfies this requirement.
    pub passed: bool,
    /// Human-readable summary of what passed or failed.
    pub message: String,
}

/// Structured result of [`check_pdf_compliance`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComplianceReport {
    /// Standard(s) checked.
    pub standard: ComplianceStandard,
    /// `true` iff every check in [`Self::checks`] passed.
    pub passed: bool,
    /// Individual check outcomes in deterministic order.
    pub checks: Vec<ComplianceCheck>,
}

impl ComplianceReport {
    /// Formats the report as human-readable text.
    pub fn format_human(&self) -> String {
        let mut out = String::new();
        let status = if self.passed { "PASS" } else { "FAIL" };
        let passed_count = self.checks.iter().filter(|c| c.passed).count();
        let _ = writeln!(
            out,
            "PDF compliance check ({}): {status} ({passed_count}/{} checks passed)",
            self.standard.as_str(),
            self.checks.len()
        );
        for check in &self.checks {
            let mark = if check.passed { "PASS" } else { "FAIL" };
            let _ = writeln!(
                out,
                "  [{mark}] {} ({}): {}",
                check.id, check.standard, check.message
            );
        }
        out
    }

    /// Formats the report as a JSON object string.
    pub fn format_json(&self) -> String {
        let mut out = JsonWriter::pretty(2);
        out.object(|w| {
            w.field_str("standard", self.standard.as_str());
            w.field_bool("passed", self.passed);
            w.field("checks", |w| {
                w.array(|w| {
                    for check in &self.checks {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_str("id", &check.id);
                                w.field_str("standard", check.standard);
                                w.field_bool("passed", check.passed);
                                w.field_str("message", &check.message);
                            });
                        });
                    }
                });
            });
        });
        let mut text = out.into_string();
        text.push('\n');
        text
    }
}

#[inline(never)]
fn push_check(
    checks: &mut Vec<ComplianceCheck>,
    id: &str,
    standard: &'static str,
    passed: bool,
    message: String,
) {
    checks.push(ComplianceCheck {
        id: id.to_owned(),
        standard,
        passed,
        message,
    });
}

#[inline(never)]
fn push_check_str(
    checks: &mut Vec<ComplianceCheck>,
    id: &str,
    standard: &'static str,
    passed: bool,
    message: &str,
) {
    push_check(checks, id, standard, passed, message.to_owned());
}

/// Validates PDF bytes against PDF/A-2u, PDF/UA-1, or both.
///
/// Never panics on malformed, truncated, or encrypted input; parse failures
/// are recorded as failed checks in the returned [`ComplianceReport`].
pub fn check_pdf_compliance(bytes: &[u8], standard: ComplianceStandard) -> ComplianceReport {
    run_checks(bytes, standard, &Context::pure())
}

pub(crate) fn check_pdf_compliance_in(
    bytes: &[u8],
    standard: ComplianceStandard,
    context: &Context,
) -> Result<ComplianceReport> {
    let report = run_checks(bytes, standard, context);
    context.check_deadline().map(|()| report)
}

fn run_checks(bytes: &[u8], standard: ComplianceStandard, context: &Context) -> ComplianceReport {
    let run_pdfa = matches!(
        standard,
        ComplianceStandard::PdfA2b | ComplianceStandard::PdfA2u | ComplianceStandard::All
    );
    let pdfa_level = if standard == ComplianceStandard::PdfA2b {
        'B'
    } else {
        'U'
    };
    let pdfa_label = if standard == ComplianceStandard::PdfA2b {
        "pdfa-2b"
    } else {
        "pdfa-2u"
    };
    let run_ua1 = matches!(
        standard,
        ComplianceStandard::PdfUa1 | ComplianceStandard::All
    );
    let mut checks = Vec::new();

    if run_pdfa {
        let (ok, msg) = check_header_and_binary_comment(bytes);
        push_check(&mut checks, "pdfa.header", pdfa_label, ok, msg);
    }

    let mut doc = match Document::open_raw(bytes, context) {
        Ok(doc) => doc,
        Err(err) => {
            let std_label = if run_pdfa { pdfa_label } else { "pdfua-1" };
            push_check(
                &mut checks,
                "pdf.parse",
                std_label,
                false,
                weavon_ast::join_text!("PDF structure could not be parsed: ", err),
            );
            return ComplianceReport {
                standard,
                passed: false,
                checks,
            };
        }
    };

    let encrypted = doc.is_encrypted();
    if run_pdfa {
        push_check_str(
            &mut checks,
            "pdfa.no_encryption",
            pdfa_label,
            !encrypted,
            if encrypted {
                "Trailer contains /Encrypt; PDF/A-2 forbids encryption."
            } else {
                "No /Encrypt dictionary present."
            },
        );
        let (id_ok, id_msg) = check_trailer_id(&mut doc);
        push_check(&mut checks, "pdfa.trailer_id", pdfa_label, id_ok, id_msg);
    }

    if encrypted {
        return encrypted_report(standard, checks, run_pdfa, run_ua1, pdfa_level, pdfa_label);
    }

    let catalog = match doc.catalog() {
        Ok(cat) => cat,
        Err(err) => {
            let std_label = if run_pdfa { pdfa_label } else { "pdfua-1" };
            push_check(
                &mut checks,
                "pdf.catalog",
                std_label,
                false,
                weavon_ast::join_text!("Document catalog is invalid: ", err),
            );
            return ComplianceReport {
                standard,
                passed: false,
                checks,
            };
        }
    };

    let pages = match doc.pages() {
        Ok(pages) => pages,
        Err(err) => {
            let std_label = if run_pdfa { pdfa_label } else { "pdfua-1" };
            push_check(
                &mut checks,
                "pdf.pages",
                std_label,
                false,
                weavon_ast::join_text!("Page tree is invalid: ", err),
            );
            return ComplianceReport {
                standard,
                passed: false,
                checks,
            };
        }
    };

    let xmp_xml = extract_xmp(&mut doc, &catalog);
    let font_check = (run_pdfa || run_ua1).then(|| check_fonts(&mut doc, &pages));

    if run_pdfa {
        let (xmp_ok, xmp_msg) = check_pdfa_xmp(xmp_xml.as_deref(), pdfa_level);
        push_check(
            &mut checks,
            "pdfa.xmp_metadata",
            pdfa_label,
            xmp_ok,
            xmp_msg,
        );

        let (oi_ok, oi_msg) = check_output_intents(&mut doc, &catalog, &pages);
        push_check(
            &mut checks,
            "pdfa.output_intents",
            pdfa_label,
            oi_ok,
            oi_msg,
        );

        if let Some((embed_ok, ref embed_msg, tounicode_ok, ref tounicode_msg)) = font_check {
            push_check(
                &mut checks,
                "pdfa.fonts_embedded",
                pdfa_label,
                embed_ok,
                embed_msg.clone(),
            );
            if pdfa_level == 'U' {
                push_check(
                    &mut checks,
                    "pdfa.fonts_to_unicode",
                    pdfa_label,
                    tounicode_ok,
                    tounicode_msg.clone(),
                );
            }
        }

        let (act_ok, act_msg) = check_no_forbidden_actions(&mut doc, &catalog, &pages);
        push_check(
            &mut checks,
            "pdfa.no_forbidden_actions",
            pdfa_label,
            act_ok,
            act_msg,
        );
    }

    if run_ua1 {
        run_pdfua_checks(
            &mut checks,
            &mut doc,
            &catalog,
            &pages,
            xmp_xml.as_deref(),
            font_check,
        );
    }

    let passed = checks.iter().all(|c| c.passed);
    ComplianceReport {
        standard,
        passed,
        checks,
    }
}

fn encrypted_report(
    standard: ComplianceStandard,
    mut checks: Vec<ComplianceCheck>,
    run_pdfa: bool,
    run_ua1: bool,
    pdfa_level: char,
    pdfa_label: &'static str,
) -> ComplianceReport {
    if run_pdfa {
        for id in [
            "pdfa.xmp_metadata",
            "pdfa.output_intents",
            "pdfa.fonts_embedded",
            "pdfa.fonts_to_unicode",
            "pdfa.no_forbidden_actions",
        ] {
            if id == "pdfa.fonts_to_unicode" && pdfa_level == 'B' {
                continue;
            }
            push_check_str(
                &mut checks,
                id,
                pdfa_label,
                false,
                "Skipped because the PDF is encrypted.",
            );
        }
    }
    if run_ua1 {
        push_check_str(
            &mut checks,
            "pdfua.no_encryption",
            "pdfua-1",
            false,
            "PDF is encrypted and cannot be validated for PDF/UA-1.",
        );
    }
    ComplianceReport {
        standard,
        passed: false,
        checks,
    }
}

fn run_pdfua_checks(
    checks: &mut Vec<ComplianceCheck>,
    doc: &mut Document<'_>,
    catalog: &Dict,
    pages: &[Page],
    xmp_xml: Option<&str>,
    font_check: Option<(bool, String, bool, String)>,
) {
    let (ua_xmp_ok, ua_xmp_msg) = check_pdfua_xmp(xmp_xml);
    push_check(
        checks,
        "pdfua.xmp_metadata",
        "pdfua-1",
        ua_xmp_ok,
        ua_xmp_msg,
    );

    let (mark_ok, mark_msg) = check_mark_info(doc, catalog);
    push_check(checks, "pdfua.mark_info", "pdfua-1", mark_ok, mark_msg);

    let (vp_ok, vp_msg) = check_viewer_preferences(doc, catalog);
    push_check(checks, "pdfua.viewer_preferences", "pdfua-1", vp_ok, vp_msg);

    let (lang_ok, lang_msg) = check_catalog_lang(doc, catalog);
    push_check(checks, "pdfua.lang", "pdfua-1", lang_ok, lang_msg);

    let (title_ok, title_msg) = check_xmp_title(xmp_xml);
    push_check(checks, "pdfua.xmp_title", "pdfua-1", title_ok, title_msg);

    if let Some((embed_ok, embed_msg, tounicode_ok, tounicode_msg)) = font_check {
        push_check(
            checks,
            "pdfua.fonts_embedded",
            "pdfua-1",
            embed_ok,
            embed_msg,
        );
        push_check(
            checks,
            "pdfua.fonts_to_unicode",
            "pdfua-1",
            tounicode_ok,
            tounicode_msg,
        );
    }

    let (tree_ok, tree_msg) = check_struct_tree_root(doc, catalog);
    push_check(
        checks,
        "pdfua.struct_tree_root",
        "pdfua-1",
        tree_ok,
        tree_msg,
    );

    let (head_ok, head_msg) = check_heading_hierarchy(doc, catalog);
    push_check(
        checks,
        "pdfua.heading_hierarchy",
        "pdfua-1",
        head_ok,
        head_msg,
    );

    let (fig_ok, fig_msg) = check_figure_alt(doc, catalog, pages);
    push_check(checks, "pdfua.figure_alt", "pdfua-1", fig_ok, fig_msg);

    let (link_ok, link_msg) = check_link_annotations(doc, pages);
    push_check(
        checks,
        "pdfua.link_annotations",
        "pdfua-1",
        link_ok,
        link_msg,
    );

    let (tabs_ok, tabs_msg) = check_page_tabs(doc, pages);
    push_check(checks, "pdfua.page_tabs", "pdfua-1", tabs_ok, tabs_msg);

    let (mc_ok, mc_msg) = check_balanced_marked_content(doc, pages);
    push_check(
        checks,
        "pdfua.balanced_marked_content",
        "pdfua-1",
        mc_ok,
        mc_msg,
    );
}

fn check_header_and_binary_comment(bytes: &[u8]) -> (bool, String) {
    let valid_version = bytes.len() >= 8
        && bytes.starts_with(b"%PDF-1.")
        && matches!(bytes[7], b'4'..=b'7')
        && bytes.get(8).is_some_and(|&b| b == b'\n' || b == b'\r');
    if !valid_version {
        let preview = std::str::from_utf8(&bytes[..bytes.len().min(12)]).unwrap_or("<binary>");
        return (
            false,
            weavon_ast::join_text!(
                "Expected %PDF-1.4 through %PDF-1.7 header at byte 0, found '",
                preview,
                "'."
            ),
        );
    }
    let version = std::str::from_utf8(&bytes[..8]).unwrap_or("%PDF-1.x");
    let Some(nl) = bytes[..bytes.len().min(64)]
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
    else {
        return (
            false,
            weavon_ast::join_text!("Missing newline after ", version, " header."),
        );
    };
    let mut pos = nl;
    while matches!(bytes.get(pos), Some(b'\n' | b'\r')) {
        pos += 1;
    }
    if bytes.get(pos) != Some(&b'%') {
        return (
            false,
            weavon_ast::join_text!(
                "Missing binary comment line (%...) immediately after ",
                version,
                " header."
            ),
        );
    }
    let line_end = bytes[pos..bytes.len().min(pos + 64)]
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .map_or(bytes.len().min(pos + 64), |rel| pos + rel);
    let high_bytes = bytes
        .get(pos + 1..line_end)
        .unwrap_or_default()
        .iter()
        .filter(|&&b| b >= 0x80)
        .count();
    if high_bytes < 4 {
        return (
            false,
            weavon_ast::join_text!(
                "Binary comment line has only ",
                high_bytes,
                " high-bit byte(s); PDF/A-2u requires at least 4 bytes >= 0x80."
            ),
        );
    }
    (
        true,
        weavon_ast::join_text!(
            "Header is ",
            version,
            " followed by a 4-byte binary comment."
        ),
    )
}

fn check_trailer_id(doc: &mut Document<'_>) -> (bool, String) {
    let Some(id_obj) = doc.trailer.get("ID").cloned() else {
        return (false, "Trailer is missing required /ID array.".to_owned());
    };
    let resolved = match doc.resolve(&id_obj) {
        Ok(obj) => obj,
        Err(err) => {
            return (
                false,
                weavon_ast::join_text!("Trailer /ID could not be resolved: ", err),
            );
        }
    };
    let Some(items) = resolved.as_array() else {
        return (false, "Trailer /ID is not an array.".to_owned());
    };
    if items.len() != 2 {
        return (
            false,
            weavon_ast::join_text!("Trailer /ID has ", items.len(), " element(s); expected 2."),
        );
    }
    for (idx, item) in items.iter().enumerate() {
        let Ok(val) = doc.resolve(item) else {
            return (
                false,
                weavon_ast::join_text!("Trailer /ID[", idx, "] could not be resolved."),
            );
        };
        if val.as_bytes().is_none_or(|b| b.is_empty()) {
            return (
                false,
                weavon_ast::join_text!("Trailer /ID[", idx, "] is not a non-empty byte string."),
            );
        }
    }
    (
        true,
        "Trailer contains a valid 2-element /ID array.".to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use weavon_ast::{Attr, Block, Inline, Meta, MetaValue, Pandoc, Target};
    use weavon_core::Context;

    use crate::{EmbeddedPdfOptions, PdfStandard, write_embedded_pdf};

    fn sample_doc() -> Pandoc {
        let mut meta = Meta::default();
        meta.0.insert(
            "title".into(),
            MetaValue::MetaString("Compliance Test Document".into()),
        );
        meta.0
            .insert("lang".into(), MetaValue::MetaString("en-US".into()));
        Pandoc {
            meta,
            blocks: vec![
                Block::header(1, Attr::default(), vec![Inline::Str("Introduction".into())]),
                Block::Para(vec![
                    Inline::Str("Visit ".into()),
                    Inline::link(
                        Attr::default(),
                        vec![Inline::Str("Weavon".into())],
                        Target::new("https://weavon.org", ""),
                    ),
                    Inline::Str(" for details.".into()),
                ]),
            ],
        }
    }

    fn build_minimal_pdf(objects: &[&str], trailer_extra: &str, binary_comment: bool) -> Vec<u8> {
        let mut pdf = b"%PDF-1.7\n".to_vec();
        if binary_comment {
            pdf.extend_from_slice(b"%\xE2\xE3\xCF\xD3\n");
        }
        let mut offsets = Vec::new();
        for (idx, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", idx + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R{trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn weavon_default_pdf_passes_both_pdfa_2u_and_pdfua_1() {
        let doc = sample_doc();
        let mut ctx = Context::pure();
        let pdf = write_embedded_pdf(&doc, &EmbeddedPdfOptions::default(), &mut ctx).unwrap();

        let report = check_pdf_compliance(&pdf, ComplianceStandard::All);
        assert!(
            report.passed,
            "Expected Weavon default PDF to pass All:\n{}",
            report.format_human()
        );
        assert!(report.format_json().contains("\"passed\": true"));
    }

    #[test]
    fn weavon_pdfa_only_and_pdfua_only_pass_their_standards() {
        let doc = sample_doc();

        let mut ctx_a = Context::pure();
        let opts_a = EmbeddedPdfOptions {
            standards: Some(vec![PdfStandard::A2u]),
            ..EmbeddedPdfOptions::default()
        };
        let pdf_a = write_embedded_pdf(&doc, &opts_a, &mut ctx_a).unwrap();
        let rep_a = check_pdf_compliance(&pdf_a, ComplianceStandard::PdfA2u);
        assert!(rep_a.passed, "{}", rep_a.format_human());
        let rep_a_ua = check_pdf_compliance(&pdf_a, ComplianceStandard::PdfUa1);
        assert!(
            !rep_a_ua.passed,
            "PDF/A-only PDF should fail pdfua.xmp_metadata"
        );
        assert!(
            rep_a_ua
                .checks
                .iter()
                .any(|c| c.id == "pdfua.xmp_metadata" && !c.passed)
        );

        let mut ctx_u = Context::pure();
        let opts_u = EmbeddedPdfOptions {
            standards: Some(vec![PdfStandard::Ua1]),
            ..EmbeddedPdfOptions::default()
        };
        let pdf_u = write_embedded_pdf(&doc, &opts_u, &mut ctx_u).unwrap();
        let rep_u = check_pdf_compliance(&pdf_u, ComplianceStandard::PdfUa1);
        assert!(rep_u.passed, "{}", rep_u.format_human());
        let rep_u_a = check_pdf_compliance(&pdf_u, ComplianceStandard::PdfA2u);
        assert!(
            !rep_u_a.passed,
            "PDF/UA-only PDF should fail PDF/A-2u OutputIntents and XMP"
        );
        assert!(
            rep_u_a
                .checks
                .iter()
                .any(|c| c.id == "pdfa.output_intents" && !c.passed)
        );
    }

    #[test]
    fn synthetic_non_compliant_pdfs_fail_specific_checks() {
        // 1. Missing /Lang, missing /OutputIntents, unembedded Helvetica font, missing /ToUnicode,
        //    missing /MarkInfo, missing /ViewerPreferences, unbalanced BDC, Figure without /Alt,
        //    Link without /Contents & /StructParent, JavaScript OpenAction!
        let content = "/P <</MCID 0>> BDC BT /F1 12 Tf (Hello) Tj ET"; // unclosed BDC!
        let content_obj = format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        );
        let pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /OpenAction << /S /JavaScript /JS (app.alert(1)) >> /StructTreeRoot 7 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R /Annots [6 0 R] >>",
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
                &content_obj,
                "<< /Type /Annot /Subtype /Link /Rect [0 0 50 20] /A << /S /URI /URI (https://example.com) >> >>",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [8 0 R] >>",
                "<< /Type /StructElem /S /Figure /P 7 0 R >>",
            ],
            "",
            false,
        );

        let report = check_pdf_compliance(&pdf, ComplianceStandard::All);
        assert!(!report.passed);
        let failed: HashSet<&str> = report
            .checks
            .iter()
            .filter(|c| !c.passed)
            .map(|c| c.id.as_str())
            .collect();
        for expected_fail in [
            "pdfa.header",
            "pdfa.trailer_id",
            "pdfa.xmp_metadata",
            "pdfa.output_intents",
            "pdfa.fonts_embedded",
            "pdfa.fonts_to_unicode",
            "pdfa.no_forbidden_actions",
            "pdfua.xmp_metadata",
            "pdfua.mark_info",
            "pdfua.viewer_preferences",
            "pdfua.lang",
            "pdfua.xmp_title",
            "pdfua.figure_alt",
            "pdfua.link_annotations",
            "pdfua.balanced_marked_content",
        ] {
            assert!(
                failed.contains(expected_fail),
                "Expected check {expected_fail} to fail. Failed set: {failed:?}\n{}",
                report.format_human()
            );
        }

        // 2. Encrypted PDF fails pdfa.no_encryption cleanly.
        let encrypted = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [] /Count 0 >>",
            ],
            " /Encrypt << /Filter /Standard /V 2 /R 3 >> /ID [<01> <01>]",
            true,
        );
        let enc_report = check_pdf_compliance(&encrypted, ComplianceStandard::PdfA2u);
        assert!(!enc_report.passed);
        assert!(
            enc_report
                .checks
                .iter()
                .any(|c| c.id == "pdfa.no_encryption" && !c.passed)
        );
    }

    #[test]
    fn stamped_pdf_stays_pdfa_2u_and_pdfua_1_compliant() {
        let doc = sample_doc();
        let mut ctx = Context::pure();
        let opts = EmbeddedPdfOptions {
            watermark: Some("CONFIDENTIAL".into()),
            bates: Some("CASE-000001".into()),
            ..EmbeddedPdfOptions::default()
        };
        let pdf = write_embedded_pdf(&doc, &opts, &mut ctx).unwrap();
        let report = check_pdf_compliance(&pdf, ComplianceStandard::All);
        assert!(
            report.passed,
            "Stamped PDF with watermark + Bates must pass PDF/A-2u and PDF/UA-1:\n{}",
            report.format_human()
        );
    }

    #[test]
    fn pdfa_accepts_1_4_and_standard_encoding_and_rejects_bad_icc_cmyk_actions_and_bogus_tounicode()
    {
        // 1. %PDF-1.4 with binary comment passes pdfa.header, simple font with WinAnsiEncoding passes pdfa.fonts_to_unicode,
        //    non-ICC OutputIntent fails pdfa.output_intents, /ResetForm fails pdfa.no_forbidden_actions.
        let mut pdf = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let bogus_icc = "not an icc profile";
        let bogus_icc_obj = format!(
            "<< /Length {} /N 3 >>\nstream\n{bogus_icc}\nendstream",
            bogus_icc.len()
        );
        let bogus_tu = "this is not a cmap";
        let bogus_tu_obj = format!(
            "<< /Length {} >>\nstream\n{bogus_tu}\nendstream",
            bogus_tu.len()
        );
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile 5 0 R >>] /OpenAction << /S /ResetForm >> >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R /F2 6 0 R >> >> >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /SimpleWinAnsi /Encoding /WinAnsiEncoding >>",
            &bogus_icc_obj,
            "<< /Type /Font /Subtype /Type0 /BaseFont /BogusCMap /ToUnicode 7 0 R >>",
            &bogus_tu_obj,
        ];
        let mut offsets = Vec::new();
        for (idx, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", idx + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R /ID [<01> <01>] >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );

        let report = check_pdf_compliance(&pdf, ComplianceStandard::PdfA2u);
        let by_id: HashMap<&str, &ComplianceCheck> =
            report.checks.iter().map(|c| (c.id.as_str(), c)).collect();
        assert!(
            by_id["pdfa.header"].passed,
            "PDF 1.4 with binary comment must pass pdfa.header: {}",
            by_id["pdfa.header"].message
        );
        assert!(
            !by_id["pdfa.output_intents"].passed,
            "bogus ICC bytes must fail pdfa.output_intents"
        );
        assert!(
            !by_id["pdfa.no_forbidden_actions"].passed,
            "/ResetForm must fail pdfa.no_forbidden_actions"
        );
        assert!(
            !by_id["pdfa.fonts_to_unicode"].passed
                && by_id["pdfa.fonts_to_unicode"].message.contains("BogusCMap")
                && !by_id["pdfa.fonts_to_unicode"]
                    .message
                    .contains("SimpleWinAnsi"),
            "SimpleWinAnsi should be permitted while BogusCMap fails: {}",
            by_id["pdfa.fonts_to_unicode"].message
        );

        // 2. Valid sRGB ICC profile + DeviceCMYK operator fails pdfa.output_intents.
        let icc = weavon_data::fonts::srgb_v2_icc();
        let mut cmyk_pdf = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offs = Vec::new();
        let cmyk_stream = b"0 0 0 1 k 10 10 20 20 re f";
        let add_obj = |buf: &mut Vec<u8>, offs: &mut Vec<usize>, id: usize, body: &[u8]| {
            offs.push(buf.len());
            buf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            buf.extend_from_slice(body);
            buf.extend_from_slice(b"\nendobj\n");
        };
        add_obj(
            &mut cmyk_pdf,
            &mut offs,
            1,
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile 5 0 R >>] >>",
        );
        add_obj(
            &mut cmyk_pdf,
            &mut offs,
            2,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        );
        add_obj(
            &mut cmyk_pdf,
            &mut offs,
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
        );
        let mut s4 = format!("<< /Length {} >>\nstream\n", cmyk_stream.len()).into_bytes();
        s4.extend_from_slice(cmyk_stream);
        s4.extend_from_slice(b"\nendstream");
        add_obj(&mut cmyk_pdf, &mut offs, 4, &s4);
        let mut s5 = format!("<< /Length {} /N 3 >>\nstream\n", icc.len()).into_bytes();
        s5.extend_from_slice(icc);
        s5.extend_from_slice(b"\nendstream");
        add_obj(&mut cmyk_pdf, &mut offs, 5, &s5);
        let xref = cmyk_pdf.len();
        cmyk_pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for off in offs {
            cmyk_pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        cmyk_pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size 6 /Root 1 0 R /ID [<01> <01>] >>\nstartxref\n{xref}\n%%EOF\n"
            )
            .as_bytes(),
        );
        let cmyk_rep = check_pdf_compliance(&cmyk_pdf, ComplianceStandard::PdfA2u);
        assert!(
            cmyk_rep.checks.iter().any(|c| c.id == "pdfa.output_intents"
                && !c.passed
                && c.message.contains("DeviceCMYK")),
            "DeviceCMYK with sRGB OutputIntent must fail: {}",
            cmyk_rep.format_human()
        );
    }

    #[test]
    fn pdfua_requires_tabs_s_and_tagged_painting_operators() {
        // Balanced BDC/EMC, PLUS untagged `BT (leak) Tj ET`, PLUS `/Annots` without `/Tabs /S`.
        let content = "/P <</MCID 0>> BDC EMC BT /F1 12 Tf (Untagged) Tj ET";
        let content_obj = format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        );
        let pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Annots [5 0 R] >>",
                &content_obj,
                "<< /Type /Annot /Subtype /Link /Rect [0 0 50 20] /Contents (Link) /StructParent 1 >>",
            ],
            "",
            true,
        );
        let report = check_pdf_compliance(&pdf, ComplianceStandard::PdfUa1);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.id == "pdfua.page_tabs" && !c.passed),
            "annotated page without /Tabs /S must fail pdfua.page_tabs: {}",
            report.format_human()
        );
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.id == "pdfua.balanced_marked_content"
                    && !c.passed
                    && c.message.contains("untagged")),
            "untagged Tj outside BDC/EMC must fail pdfua.balanced_marked_content: {}",
            report.format_human()
        );
    }

    #[test]
    fn audit_surface_walks_properties_form_xobjects_nested_jpegs_joins_split_runs_and_ignores_operators()
     {
        let page_stream = "/Span /MC0 BDC BT /F1 12 Tf [(Split) -5 (Secret77)] TJ ET EMC /Fm1 Do";
        let page_obj = format!(
            "<< /Length {} >>\nstream\n{page_stream}\nendstream",
            page_stream.len()
        );
        let form_stream = "BT /F1 12 Tf (FormSecret88) Tj ET /Im1 Do";
        let form_obj = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /Im1 7 0 R >> >> /Length {} >>\nstream\n{form_stream}\nendstream",
            form_stream.len()
        );
        let jpeg_stub = "\u{00FF}\u{00D8}\u{00FF}\u{00D9}";
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut offs = Vec::new();
        let add = |buf: &mut Vec<u8>, offs: &mut Vec<usize>, id: usize, body: &[u8]| {
            offs.push(buf.len());
            buf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            buf.extend_from_slice(body);
            buf.extend_from_slice(b"\nendobj\n");
        };
        add(&mut pdf, &mut offs, 1, b"<< /Type /Catalog /Pages 2 0 R >>");
        add(
            &mut pdf,
            &mut offs,
            2,
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        );
        add(
            &mut pdf,
            &mut offs,
            3,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Properties << /MC0 5 0 R >> /XObject << /Fm1 6 0 R >> >> /Contents 4 0 R >>",
        );
        add(&mut pdf, &mut offs, 4, page_obj.as_bytes());
        add(&mut pdf, &mut offs, 5, b"<< /ActualText (PropSecret99) >>");
        add(&mut pdf, &mut offs, 6, form_obj.as_bytes());
        let mut img = b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /DCTDecode /Length 4 >>\nstream\n".to_vec();
        img.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xD9]);
        img.extend_from_slice(b"\nendstream");
        let _ = jpeg_stub;
        add(&mut pdf, &mut offs, 7, &img);
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 8\n0000000000 65535 f \n");
        for off in offs {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 8 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );

        let surface = extract_pdf_audit_surface(&pdf).unwrap();
        assert!(
            surface.incomplete_reasons.is_empty(),
            "{:?}",
            surface.incomplete_reasons
        );
        assert!(
            surface
                .actual_texts
                .iter()
                .any(|(_, v)| v == "PropSecret99"),
            "expected /Properties /ActualText: {:?}",
            surface.actual_texts
        );
        assert!(
            surface
                .raw_stream_texts
                .iter()
                .any(|(_, s)| s.contains("SplitSecret77")),
            "expected joined TJ token SplitSecret77: {:?}",
            surface.raw_stream_texts
        );
        assert!(
            surface
                .raw_stream_texts
                .iter()
                .any(|(_, s)| s.contains("FormSecret88")),
            "expected Form XObject text FormSecret88: {:?}",
            surface.raw_stream_texts
        );
        assert!(
            surface
                .raw_stream_texts
                .iter()
                .all(|(_, s)| !s.contains("BT") && !s.contains("Tf")),
            "raw PDF operator names must not pollute raw_stream_texts: {:?}",
            surface.raw_stream_texts
        );
        assert_eq!(
            surface.embedded_jpegs.len(),
            1,
            "nested JPEG inside Form XObject must be discovered"
        );

        // Undecodable content stream must populate incomplete_reasons (fail closed).
        let bad_stream = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
                "<< /Filter /FlateDecode /Length 4 >>\nstream\nXXXX\nendstream",
            ],
            "",
            true,
        );
        let bad_surface = extract_pdf_audit_surface(&bad_stream).unwrap();
        assert!(
            !bad_surface.incomplete_reasons.is_empty(),
            "undecodable content stream must record incomplete_reasons"
        );
    }

    #[test]
    fn pdfua_rejects_skipped_headings_and_untagged_or_altless_images_and_supports_a2b_and_a2u_title()
     {
        // 1. Standard parser accepts both short and long forms.
        for (raw, expected) in [
            ("a-2u", ComplianceStandard::PdfA2u),
            ("pdfa-2u", ComplianceStandard::PdfA2u),
            ("a-2b", ComplianceStandard::PdfA2b),
            ("pdfa-2b", ComplianceStandard::PdfA2b),
            ("ua-1", ComplianceStandard::PdfUa1),
            ("pdfua-1", ComplianceStandard::PdfUa1),
        ] {
            assert_eq!(ComplianceStandard::parse(raw), Some(expected), "{raw}");
        }

        // 2. Skipped heading levels (H1 -> H3 and H1 -> H4) fail pdfua.heading_hierarchy.
        let skipped_doc = Pandoc {
            meta: sample_doc().meta,
            blocks: vec![
                Block::header(1, Attr::default(), vec![Inline::Str("Top".into())]),
                Block::header(3, Attr::default(), vec![Inline::Str("Skipped H3".into())]),
                Block::header(1, Attr::default(), vec![Inline::Str("Again".into())]),
                Block::header(4, Attr::default(), vec![Inline::Str("Skipped H4".into())]),
            ],
        };
        let mut ctx = Context::pure();
        let skipped_pdf =
            write_embedded_pdf(&skipped_doc, &EmbeddedPdfOptions::default(), &mut ctx).unwrap();
        let ua_rep = check_pdf_compliance(&skipped_pdf, ComplianceStandard::PdfUa1);
        assert!(!ua_rep.passed, "{}", ua_rep.format_human());
        assert!(
            ua_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.heading_hierarchy"
                    && !c.passed
                    && c.message.contains("H1 -> H3")),
            "{}",
            ua_rep.format_human()
        );
        let all_rep = check_pdf_compliance(&skipped_pdf, ComplianceStandard::All);
        assert!(!all_rep.passed);

        // 3. Visible content image without /Alt fails pdfua.figure_alt (cannot bypass as /Artifact).
        let tiny_jpeg = include_bytes!("../tests/fixtures/rgb.jpg");
        let img_doc = Pandoc {
            meta: sample_doc().meta,
            blocks: vec![Block::Para(vec![Inline::image(
                Attr::default(),
                Vec::new(),
                Target::new("pic.jpg", ""),
            )])],
        };
        let mut img_ctx = Context::pure();
        img_ctx.media.insert(
            "pic.jpg",
            weavon_core::MediaItem {
                mime_type: "image/jpeg".into(),
                contents: tiny_jpeg.to_vec(),
            },
        );
        let img_pdf =
            write_embedded_pdf(&img_doc, &EmbeddedPdfOptions::default(), &mut img_ctx).unwrap();
        let fig_rep = check_pdf_compliance(&img_pdf, ComplianceStandard::PdfUa1);
        assert!(!fig_rep.passed, "{}", fig_rep.format_human());
        assert!(
            fig_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.figure_alt" && !c.passed),
            "image without alt must fail pdfua.figure_alt:\n{}",
            fig_rep.format_human()
        );

        // 4. Synthetic PDF drawing /Subtype /Image inside /P (outside /Figure) also fails pdfua.figure_alt.
        let untagged_img_stream = "/P <</MCID 0>> BDC q 50 0 0 50 10 10 cm /Im1 Do Q EMC";
        let untagged_img_obj = format!(
            "<< /Length {} >>\nstream\n{untagged_img_stream}\nendstream",
            untagged_img_stream.len()
        );
        let synth_untagged = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>",
                &untagged_img_obj,
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [7 0 R] >>",
                "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K [0] >>",
            ],
            "",
            true,
        );
        let synth_rep = check_pdf_compliance(&synth_untagged, ComplianceStandard::PdfUa1);
        assert!(
            synth_rep.checks.iter().any(|c| c.id == "pdfua.figure_alt"
                && !c.passed
                && c.message.contains("lack a /Figure")),
            "{}",
            synth_rep.format_human()
        );

        // 5. --pdf-standard=a-2u preserves <dc:title> even without explicit YAML title.
        let no_meta_doc = Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::header(
                1,
                Attr::default(),
                vec![Inline::Str("Heading Title".into())],
            )],
        };
        let mut a2u_ctx = Context::pure();
        let a2u_pdf = write_embedded_pdf(
            &no_meta_doc,
            &EmbeddedPdfOptions {
                standards: Some(vec![PdfStandard::A2u]),
                ..EmbeddedPdfOptions::default()
            },
            &mut a2u_ctx,
        )
        .unwrap();
        let a2u_ua = check_pdf_compliance(&a2u_pdf, ComplianceStandard::PdfUa1);
        assert!(
            a2u_ua
                .checks
                .iter()
                .any(|c| c.id == "pdfua.xmp_title" && c.passed),
            "a-2u must preserve dc:title:\n{}",
            a2u_ua.format_human()
        );

        // 6. --pdf-standard=a-2b passes PdfA2b and fails PdfA2u.
        let mut a2b_ctx = Context::pure();
        let a2b_pdf = write_embedded_pdf(
            &sample_doc(),
            &EmbeddedPdfOptions {
                standards: Some(vec![PdfStandard::A2b]),
                ..EmbeddedPdfOptions::default()
            },
            &mut a2b_ctx,
        )
        .unwrap();
        let rep_2b = check_pdf_compliance(&a2b_pdf, ComplianceStandard::PdfA2b);
        assert!(rep_2b.passed, "{}", rep_2b.format_human());
        let rep_2u = check_pdf_compliance(&a2b_pdf, ComplianceStandard::PdfA2u);
        assert!(!rep_2u.passed, "a-2b PDF must fail PdfA2u check");
    }

    #[test]
    fn pdfua1_hardening_rejects_unembedded_fonts_h2_first_form_reuse_unreferenced_figure_and_commented_xmp()
     {
        // 1. PDF/UA-1 must check embedded fonts and /ToUnicode even without PdfA2u.
        let unembedded_font_pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /MarkInfo << /Marked true >> /ViewerPreferences << /DisplayDocTitle true >> /Lang (en) /Metadata 5 0 R /StructTreeRoot 6 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Tabs /S /Resources << /Font << /F1 7 0 R >> >> /Contents 4 0 R >>",
                "<< /Length 34 >>\nstream\n/P <</MCID 0>> BDC BT /F1 11 Tf (Hi) Tj ET EMC\nendstream",
                "<< /Type /Metadata /Subtype /XML /Length 137 >>\nstream\n<x:xmpmeta><rdf:RDF><rdf:Description><pdfuaid:part>1</pdfuaid:part><dc:title><rdf:Alt><rdf:li>T</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>\nendstream",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [8 0 R] >>",
                "<< /Type /Font /Subtype /Type1 /BaseFont /CustomUnembedded >>",
                "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K [0] >>",
            ],
            "",
            true,
        );
        let ua_font_rep = check_pdf_compliance(&unembedded_font_pdf, ComplianceStandard::PdfUa1);
        assert!(!ua_font_rep.passed, "{}", ua_font_rep.format_human());
        assert!(
            ua_font_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.fonts_embedded" && !c.passed),
            "unembedded font must fail pdfua.fonts_embedded:\n{}",
            ua_font_rep.format_human()
        );
        assert!(
            ua_font_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.fonts_to_unicode" && !c.passed),
            "missing /ToUnicode must fail pdfua.fonts_to_unicode:\n{}",
            ua_font_rep.format_human()
        );

        // Paired positive: default Weavon PDF passes both pdfua.fonts_embedded & pdfua.fonts_to_unicode.
        let mut ok_ctx = Context::pure();
        let ok_pdf =
            write_embedded_pdf(&sample_doc(), &EmbeddedPdfOptions::default(), &mut ok_ctx).unwrap();
        let ok_ua = check_pdf_compliance(&ok_pdf, ComplianceStandard::PdfUa1);
        assert!(
            ok_ua
                .checks
                .iter()
                .any(|c| c.id == "pdfua.fonts_embedded" && c.passed)
                && ok_ua
                    .checks
                    .iter()
                    .any(|c| c.id == "pdfua.fonts_to_unicode" && c.passed),
            "{}",
            ok_ua.format_human()
        );

        // 2. First heading H2 (or deeper, Matterhorn 14-002) must fail pdfua.heading_hierarchy.
        let h2_first_doc = Pandoc {
            meta: sample_doc().meta,
            blocks: vec![
                Block::header(2, Attr::default(), vec![Inline::Str("Starts at H2".into())]),
                Block::Para(vec![Inline::Str("Body.".into())]),
            ],
        };
        let mut h2_ctx = Context::pure();
        let h2_pdf =
            write_embedded_pdf(&h2_first_doc, &EmbeddedPdfOptions::default(), &mut h2_ctx).unwrap();
        let h2_rep = check_pdf_compliance(&h2_pdf, ComplianceStandard::PdfUa1);
        assert!(
            h2_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.heading_hierarchy" && !c.passed),
            "first heading H2 must fail pdfua.heading_hierarchy:\n{}",
            h2_rep.format_human()
        );

        // Paired positive: H1 -> H2 passes.
        let h1_h2_doc = Pandoc {
            meta: sample_doc().meta,
            blocks: vec![
                Block::header(1, Attr::default(), vec![Inline::Str("Starts at H1".into())]),
                Block::header(2, Attr::default(), vec![Inline::Str("Subheading".into())]),
            ],
        };
        let mut h1_ctx = Context::pure();
        let h1_pdf =
            write_embedded_pdf(&h1_h2_doc, &EmbeddedPdfOptions::default(), &mut h1_ctx).unwrap();
        let h1_rep = check_pdf_compliance(&h1_pdf, ComplianceStandard::PdfUa1);
        assert!(
            h1_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.heading_hierarchy" && c.passed),
            "{}",
            h1_rep.format_human()
        );

        // 3. Form XObject reuse: tagged/artifact first, untagged second must still fail pdfua.figure_alt!
        let form_reuse_stream = "/Artifact BMC /Fm1 Do EMC /Fm1 Do";
        let form_reuse_obj = format!(
            "<< /Length {} >>\nstream\n{form_reuse_stream}\nendstream",
            form_reuse_stream.len()
        );
        let form_reuse_pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Fm1 5 0 R >> >> /Contents 4 0 R >>",
                &form_reuse_obj,
                "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /Im1 6 0 R >> >> /Length 7 >>\nstream\n/Im1 Do\nendstream",
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [] >>",
            ],
            "",
            true,
        );
        let reuse_rep = check_pdf_compliance(&form_reuse_pdf, ComplianceStandard::PdfUa1);
        assert!(
            reuse_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.figure_alt" && !c.passed),
            "untagged reuse of Form XObject after artifact use must fail pdfua.figure_alt:\n{}",
            reuse_rep.format_human()
        );

        // Paired positive: both uses inside /Artifact pass pdfua.figure_alt.
        let both_art_stream = "/Artifact BMC /Fm1 Do EMC /Artifact BMC /Fm1 Do EMC";
        let both_art_obj = format!(
            "<< /Length {} >>\nstream\n{both_art_stream}\nendstream",
            both_art_stream.len()
        );
        let both_art_pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Fm1 5 0 R >> >> /Contents 4 0 R >>",
                &both_art_obj,
                "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /Im1 6 0 R >> >> /Length 7 >>\nstream\n/Im1 Do\nendstream",
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [] >>",
            ],
            "",
            true,
        );
        let both_art_rep = check_pdf_compliance(&both_art_pdf, ComplianceStandard::PdfUa1);
        assert!(
            both_art_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.figure_alt" && c.passed),
            "{}",
            both_art_rep.format_human()
        );

        // 4. Unreferenced /Figure BMC and /Figure <</MCID 99>> BDC must fail pdfua.figure_alt.
        for fake_stream in [
            "/Figure BMC /Im1 Do EMC",
            "/Figure << /MCID 99 >> BDC /Im1 Do EMC",
        ] {
            let obj = format!(
                "<< /Length {} >>\nstream\n{fake_stream}\nendstream",
                fake_stream.len()
            );
            let pdf = build_minimal_pdf(
                &[
                    "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>",
                    &obj,
                    "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream",
                    "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [7 0 R] >>",
                    "<< /Type /StructElem /S /Figure /Alt (Real) /P 6 0 R /Pg 3 0 R /K [0] >>",
                ],
                "",
                true,
            );
            let rep = check_pdf_compliance(&pdf, ComplianceStandard::PdfUa1);
            assert!(
                rep.checks
                    .iter()
                    .any(|c| c.id == "pdfua.figure_alt" && !c.passed),
                "fake figure stream `{fake_stream}` must fail pdfua.figure_alt:\n{}",
                rep.format_human()
            );
        }

        // Paired positive: /Figure << /MCID 0 >> BDC referenced from /StructTreeRoot with /Alt passes.
        let good_fig_stream = "/Figure << /MCID 0 >> BDC /Im1 Do EMC";
        let good_fig_obj = format!(
            "<< /Length {} >>\nstream\n{good_fig_stream}\nendstream",
            good_fig_stream.len()
        );
        let good_fig_pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 6 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>",
                &good_fig_obj,
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [7 0 R] >>",
                "<< /Type /StructElem /S /Figure /Alt (Real) /P 6 0 R /Pg 3 0 R /K [0] >>",
            ],
            "",
            true,
        );
        let good_fig_rep = check_pdf_compliance(&good_fig_pdf, ComplianceStandard::PdfUa1);
        assert!(
            good_fig_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.figure_alt" && c.passed),
            "{}",
            good_fig_rep.format_human()
        );

        // 5. XML comments in XMP must not spoof <dc:title> or <pdfuaid:part>.
        for bogus_xmp in [
            "<x:xmpmeta><!-- <dc:title>Fake</dc:title> --><pdfuaid:part>1</pdfuaid:part></x:xmpmeta>",
            "<x:xmpmeta><dc:title><!-- Fake --></dc:title><pdfuaid:part>1</pdfuaid:part></x:xmpmeta>",
            "<x:xmpmeta><dc:title/><pdfuaid:part>1</pdfuaid:part></x:xmpmeta>",
        ] {
            let (ok, msg) = check_xmp_title(Some(bogus_xmp));
            assert!(
                !ok,
                "commented/empty XMP title must fail: {bogus_xmp} -> {msg}"
            );
        }
        let (comment_ua_ok, _) = check_pdfua_xmp(Some(
            "<x:xmpmeta><!-- <pdfuaid:part>1</pdfuaid:part> --></x:xmpmeta>",
        ));
        assert!(!comment_ua_ok, "commented pdfuaid:part must fail");

        // Paired positive: XML comment before real <dc:title> still passes.
        let (real_ok, _) = check_xmp_title(Some(
            "<x:xmpmeta><!-- <dc:title>Fake</dc:title> --><dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Real &amp; Valid</rdf:li></rdf:Alt></dc:title></x:xmpmeta>",
        ));
        assert!(real_ok, "real dc:title after XML comment must pass");
    }

    #[test]
    fn xmp_scanner_handles_utf8_bom_and_rejects_plain_text_false_positives() {
        // UTF-8 BOM prefix must not panic and must recognize real attributes and elements.
        let bom_pdfa = "\u{feff}<x:xmpmeta><rdf:RDF><rdf:Description pdfaid:part=\"2\" pdfaid:conformance=\"B\"/></rdf:RDF></x:xmpmeta>";
        let (pdfa_ok, pdfa_msg) = check_pdfa_xmp(Some(bom_pdfa), 'B');
        assert!(pdfa_ok, "BOM-prefixed PDF/A XMP must pass: {pdfa_msg}");

        let bom_pdfua = "\u{feff}<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta><rdf:RDF><rdf:Description pdfuaid:part='1'/></rdf:RDF></x:xmpmeta>";
        let (pdfua_ok, pdfua_msg) = check_pdfua_xmp(Some(bom_pdfua));
        assert!(pdfua_ok, "BOM-prefixed PDF/UA XMP must pass: {pdfua_msg}");

        // Non-ASCII text between tags must advance by UTF-8 char length without panicking.
        let non_ascii_xmp = "\u{feff}caf\u{00e9}<x:xmpmeta><rdf:RDF><rdf:Description pdfuaid:part=\"1\"/></rdf:RDF></x:xmpmeta>";
        let (non_ascii_ok, _) = check_pdfua_xmp(Some(non_ascii_xmp));
        assert!(non_ascii_ok);

        // Plain body text mentioning identification substrings outside XML attributes must fail.
        let text_only_pdfa = "<x:xmpmeta><rdf:RDF><rdf:Description><dc:description>Example pdfaid:part=\"2\" pdfaid:conformance=\"B\" text</dc:description></rdf:Description></rdf:RDF></x:xmpmeta>";
        let (text_pdfa_ok, _) = check_pdfa_xmp(Some(text_only_pdfa), 'B');
        assert!(
            !text_pdfa_ok,
            "plain text mentioning pdfaid attributes must not satisfy PDF/A check"
        );

        let text_only_pdfua = "<x:xmpmeta><rdf:RDF><rdf:Description dc:title=\"pdfuaid:part='1'\"><dc:description>pdfuaid:part=\"1\"</dc:description></rdf:Description></rdf:RDF></x:xmpmeta>";
        let (text_pdfua_ok, _) = check_pdfua_xmp(Some(text_only_pdfua));
        assert!(
            !text_pdfua_ok,
            "plain text or another attribute value mentioning pdfuaid:part must not satisfy PDF/UA check"
        );
    }

    #[test]
    fn pdfua_figure_alt_requires_form_xobject_stm_match_and_fails_closed_on_deep_forms() {
        // 1. Page struct element references page MCID 0 (no /Stm), while image sits inside Form
        // XObject 5 0 R under /Figure << /MCID 0 >> BDC. Page MCID 0 must not satisfy Form MCID 0.
        let form_stream = "/Figure << /MCID 0 >> BDC /Im1 Do EMC";
        let form_obj = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /Im1 6 0 R >> >> /Length {} >>\nstream\n{form_stream}\nendstream",
            form_stream.len()
        );
        let mismatched_pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Fm1 5 0 R >> >> /Contents 4 0 R >>",
                "<< /Length 7 >>\nstream\n/Fm1 Do\nendstream",
                &form_obj,
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [8 0 R] >>",
                "<< /Type /StructElem /S /Figure /Alt (Page only) /P 7 0 R /Pg 3 0 R /K [0] >>",
            ],
            "",
            true,
        );
        let mismatched_rep = check_pdf_compliance(&mismatched_pdf, ComplianceStandard::PdfUa1);
        assert!(
            mismatched_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.figure_alt" && !c.passed),
            "page-stream MCID 0 must not satisfy Form XObject MCID 0:\n{}",
            mismatched_rep.format_human()
        );

        // 2. Paired positive where /MCR explicitly binds /Stm 5 0 R passes pdfua.figure_alt.
        let matched_pdf = build_minimal_pdf(
            &[
                "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Fm1 5 0 R >> >> /Contents 4 0 R >>",
                "<< /Length 7 >>\nstream\n/Fm1 Do\nendstream",
                &form_obj,
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream",
                "<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [8 0 R] >>",
                "<< /Type /StructElem /S /Figure /Alt (Form figure) /P 7 0 R /K [<< /Type /MCR /Pg 3 0 R /Stm 5 0 R /MCID 0 >>] >>",
            ],
            "",
            true,
        );
        let matched_rep = check_pdf_compliance(&matched_pdf, ComplianceStandard::PdfUa1);
        assert!(
            matched_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.figure_alt" && c.passed),
            "Form XObject /Figure MCID with matching /Stm must pass:\n{}",
            matched_rep.format_human()
        );

        // 3. Nested Form XObjects exceeding MAX_XOBJECT_DEPTH must fail closed.
        let depth_chain = MAX_XOBJECT_DEPTH + 2;
        let struct_root_id = 5 + depth_chain + 1;
        let mut objs: Vec<String> = Vec::new();
        objs.push(format!(
            "<< /Type /Catalog /Pages 2 0 R /StructTreeRoot {struct_root_id} 0 R >>"
        ));
        objs.push("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned());
        objs.push(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Fm0 5 0 R >> >> /Contents 4 0 R >>".to_owned(),
        );
        objs.push("<< /Length 7 >>\nstream\n/Fm0 Do\nendstream".to_owned());
        for level in 0..depth_chain {
            let next_id = 5 + level + 1;
            if level + 1 < depth_chain {
                let next_name = format!("Fm{}", level + 1);
                let body = format!("/{next_name} Do");
                objs.push(format!(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /{next_name} {next_id} 0 R >> >> /Length {} >>\nstream\n{body}\nendstream",
                    body.len()
                ));
            } else {
                objs.push(format!(
                    "<< /Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /XObject << /Im1 {next_id} 0 R >> >> /Length 7 >>\nstream\n/Im1 Do\nendstream"
                ));
            }
        }
        objs.push(
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Length 1 >>\nstream\n\x00\nendstream".to_owned(),
        );
        objs.push("<< /Type /StructTreeRoot /ParentTree << /Nums [] >> /K [] >>".to_owned());
        let obj_refs: Vec<&str> = objs.iter().map(String::as_str).collect();
        let deep_pdf = build_minimal_pdf(&obj_refs, "", true);
        let deep_rep = check_pdf_compliance(&deep_pdf, ComplianceStandard::PdfUa1);
        assert!(
            deep_rep
                .checks
                .iter()
                .any(|c| c.id == "pdfua.figure_alt" && !c.passed),
            "Form XObject nesting past MAX_XOBJECT_DEPTH must fail closed:\n{}",
            deep_rep.format_human()
        );
    }
}
