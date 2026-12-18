//! The PDF output of a conversion. It covers the embedded engine, an
//! external engine and the `--pdf-check` compliance gate.

use super::*;
use weavon::shared::IntoText;

pub(super) fn has_pdf_assembly_options(native: &crate::native::NativeSettings) -> bool {
    !native.pdf_prepend.is_empty()
        || !native.pdf_append.is_empty()
        || native.pdf_watermark.is_some()
        || native.pdf_bates.is_some()
}

#[cold]
#[inline(never)]
pub(super) fn pdf_assembly_requires_embedded_err(mention_pdf_output: bool) -> Error {
    crate::opt_err(if mention_pdf_output {
        "--pdf-prepend, --pdf-append, --pdf-watermark, and --pdf-bates require PDF output with --pdf-engine=embedded."
    } else {
        "--pdf-prepend, --pdf-append, --pdf-watermark, and --pdf-bates require --pdf-engine=embedded."
    })
}

#[cold]
#[inline(never)]
pub(super) fn apply_embedded_pdf_css(
    settings: &Settings,
    writer_options: &mut WriterOptions,
    context: &mut Context,
) -> Result<()> {
    if settings.css.is_empty() {
        return Ok(());
    }
    const MAX_PDF_CSS_BYTES: usize = 1 << 20;
    let mut combined = String::new();
    for css_ref in &settings.css {
        let trimmed = css_ref.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_http_url(trimmed) || trimmed.contains("://") {
            context.emit_diagnostic(weavon::Diagnostic::warning(
                "W_PDF_CSS_UNAVAILABLE",
                weavon_data::concat3(
                    "The embedded PDF engine cannot read remote style sheet ",
                    trimmed,
                    ".",
                ),
            ));
            continue;
        }
        let bytes = context
            .host()
            .read_regular_file(trimmed, Some(MAX_PDF_CSS_BYTES))
            .map_err(|err| {
                crate::native::hints::io_error_for_mode(
                    settings.native.mode,
                    trimmed,
                    "withBinaryFile",
                    &err,
                )
            })?;
        combined.push_str(&String::from_utf8_lossy(&bytes));
        combined.push('\n');
    }
    if let Some(existing) = writer_options.variables.get("pdf-css") {
        let existing_text = match existing {
            weavon_templates::Val::Simple(doc) => doc.render(None),
            weavon_templates::Val::List(items) => items
                .iter()
                .filter_map(|item| match item {
                    weavon_templates::Val::Simple(doc) => Some(doc.render(None)),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        let trimmed = existing_text.trim();
        if !trimmed.is_empty() {
            if !trimmed.contains('{') && trimmed.to_ascii_lowercase().ends_with(".css") {
                match context
                    .host()
                    .read_regular_file(trimmed, Some(MAX_PDF_CSS_BYTES))
                {
                    Ok(bytes) => {
                        combined.push_str(&String::from_utf8_lossy(&bytes));
                        combined.push('\n');
                    }
                    Err(_) => {
                        context.emit_diagnostic(weavon::Diagnostic::warning(
                            "W_PDF_CSS_UNAVAILABLE",
                            weavon_data::concat3(
                                "The embedded PDF engine cannot read the style sheet ",
                                trimmed,
                                ".",
                            ),
                        ));
                    }
                }
            } else {
                combined.push_str(trimmed);
                combined.push('\n');
            }
        }
    }
    if !combined.is_empty() {
        writer_options
            .variables
            .insert("pdf-css", weavon_templates::Val::text(combined));
    }
    Ok(())
}

#[cold]
#[inline(never)]
pub(super) fn write_embedded_pdf_output(
    doc: &Pandoc,
    writer_options: &WriterOptions,
    settings: &Settings,
    word_pdf: Option<&office_fonts::WordPdf>,
    template_messages: &mut Vec<LogMessage>,
    context: &mut Context,
) -> Result<Converted> {
    let max_attach = usize::try_from(context.limits.max_input_size)
        .unwrap_or(weavon_pdf::MAX_ASSEMBLY_BYTES)
        .min(weavon_pdf::MAX_ASSEMBLY_BYTES);
    let mut remaining_bytes = max_attach;
    let mut prepend_pdfs = Vec::with_capacity(settings.native.pdf_prepend.len());
    for path in &settings.native.pdf_prepend {
        let bytes = resources::read_pdf_attachment(path, remaining_bytes)?;
        settings.native.record_read(path);
        remaining_bytes = remaining_bytes.saturating_sub(bytes.len());
        prepend_pdfs.push(bytes);
    }
    let mut append_pdfs = Vec::with_capacity(settings.native.pdf_append.len());
    for path in &settings.native.pdf_append {
        let bytes = resources::read_pdf_attachment(path, remaining_bytes)?;
        settings.native.record_read(path);
        remaining_bytes = remaining_bytes.saturating_sub(bytes.len());
        append_pdfs.push(bytes);
    }
    if let Some(depfile) = &settings.native.depfile {
        depfile.name_fonts(&doc.meta);
    }
    let result = weavon_pdf::write_embedded_pdf_from_writer_options_with_assembly(
        doc,
        writer_options,
        prepend_pdfs,
        append_pdfs,
        context,
    );
    for message in template_messages.drain(..) {
        context.report(message);
    }
    let pdf_bytes = result?;
    if let Some(word_pdf) = word_pdf {
        let whole = settings.native.pdf_prepend.is_empty() && settings.native.pdf_append.is_empty();
        word_pdf.report(&pdf_bytes, whole, context);
    }
    if let Some(standard) = effective_pdf_check_standard(&settings.native) {
        run_pdf_compliance_gate(&pdf_bytes, standard, settings, context)?;
    }
    Ok(Converted::Bytes(pdf_bytes))
}

#[cold]
#[inline(never)]
pub(super) fn write_external_pdf_output(
    plan: &weavon_pdf::PdfPlan,
    doc: &Pandoc,
    writer: &mut OutputWriter,
    writer_options: &WriterOptions,
    settings: &Settings,
    template_messages: &mut Vec<LogMessage>,
    context: &mut Context,
) -> Result<Converted> {
    if has_pdf_assembly_options(&settings.native) {
        return Err(pdf_assembly_requires_embedded_err(false));
    }
    let mut variables = std::collections::BTreeMap::new();
    for (name, value) in &writer_options.variables.0 {
        if let weavon_templates::Val::Simple(text) = value {
            variables.insert(name.as_str().into_text(), text.render(None).into_text());
        }
    }
    let engine_arguments: Vec<weavon::ast::Text> = settings
        .pdf_engine_opts
        .iter()
        .map(|s| s.as_str().into_text())
        .collect();
    let guarded = settings
        .pdf_engine
        .as_deref()
        .is_none_or(|engine| settings.native.guards(engine));
    let mut native = weavon::NativeHost;
    let mut recording = settings
        .native
        .depfile
        .as_ref()
        .map(|depfile| depfile.host(weavon::NativeHost));
    let host: &mut dyn weavon_pdf::PdfHost = match &mut recording {
        Some(recording) => recording,
        None => &mut native,
    };
    let result = crate::native::run_step(guarded, context, |context| {
        weavon_pdf::make_pdf(
            plan,
            doc,
            writer_options,
            context,
            host,
            weavon_pdf::PdfOptions {
                engine_arguments: &engine_arguments,
                variables,
                stderr: Some(&mut crate::stderr::Child),
            },
            |doc, options, context| {
                let output = writer.write(doc, options, context);
                for message in template_messages.drain(..) {
                    context.report(message);
                }
                output
            },
        )
    });
    for message in template_messages.drain(..) {
        context.report(message);
    }
    let pdf_bytes = result?;
    if let Some(standard) = effective_pdf_check_standard(&settings.native) {
        run_pdf_compliance_gate(&pdf_bytes, standard, settings, context)?;
    }
    Ok(Converted::Bytes(pdf_bytes))
}

fn effective_pdf_check_standard(
    native: &crate::native::NativeSettings,
) -> Option<crate::native::PdfCheckTarget> {
    let requested = native.pdf_check?;
    if native.pdf_check_explicit {
        return Some(requested);
    }
    match native.pdf_standard.as_deref() {
        Some(raw) if raw != "none" => crate::native::parse_pdf_check(raw).ok().or(Some(requested)),
        _ => Some(requested),
    }
}

#[cold]
#[inline(never)]
fn emit_pdf_check_failure(
    report: &crate::native::CliComplianceReport,
    context: &mut Context,
) -> Error {
    for check in report.checks.iter().filter(|c| !c.passed) {
        let code = weavon_data::concat2(
            "E_PDF_CHECK_",
            &check.id.replace('.', "_").to_ascii_uppercase(),
        );
        let msg = weavon_data::concat3(&check.id, ": ", &check.message);
        context.emit_diagnostic(weavon::Diagnostic::error(code, msg));
    }
    Error::Pdf(
        weavon_data::concat3("PDF compliance check (", report.standard_label, ") failed.")
            .into_text(),
    )
}

#[cold]
#[inline(never)]
pub(super) fn run_standalone_pdf_check(
    input: &str,
    standard: crate::native::PdfCheckTarget,
    settings: &Settings,
    context: &mut Context,
) -> Result<Converted> {
    let limit = usize::try_from(context.limits.max_input_size)
        .unwrap_or(weavon_pdf::MAX_ASSEMBLY_BYTES)
        .min(weavon_pdf::MAX_ASSEMBLY_BYTES);
    let bytes = resources::read_pdf_file(input, limit, "--pdf-check")?;
    let report = standard.check(&bytes);
    let report_text = if settings.native.diagnostics == Some(weavon::DiagnosticFormat::Json) {
        report.format_json()
    } else {
        report.format_human()
    };
    if !report.passed {
        return Err(emit_pdf_check_failure(&report, context));
    }
    Ok(Converted::Bytes(report_text.into_bytes()))
}

#[cold]
#[inline(never)]
fn run_pdf_compliance_gate(
    pdf_bytes: &[u8],
    standard: crate::native::PdfCheckTarget,
    settings: &Settings,
    context: &mut Context,
) -> Result<()> {
    let report = standard.check(pdf_bytes);
    if !report.passed {
        return Err(emit_pdf_check_failure(&report, context));
    }
    let machine_diagnostics = matches!(
        settings.native.diagnostics,
        Some(weavon::DiagnosticFormat::Json | weavon::DiagnosticFormat::Sarif)
    );
    if !machine_diagnostics && settings.verbosity >= Verbosity::Warning {
        let _ = crate::stderr::text(&report.format_human());
    }
    Ok(())
}
