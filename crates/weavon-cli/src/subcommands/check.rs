//! The rules of this command are in ADR 0001 rule 17 (docs/adr/0001-commands.md).

use crate::CliResult;
use weavon::audit::{LossReport, LossSeverity};
use weavon::lint::render_lint_sarif;
use weavon::shared::IntoText;
use weavon::shield::{
    ScanStages, ShieldFinding, ShieldInput, ShieldOptions, ShieldSeverity, scan_with_stages,
};
use weavon::{
    ByteSpan, CompatMode, Diagnostic, DiagnosticFormat, Error, FileId, FormatId, Result, Severity,
    SourceMap, Verbosity, WEAVON_VERSION, render_human, render_json,
};

use super::args::{Arg, Args};
use super::document::{is_stdin, native_context, read_bytes, write_output};
use super::lint::{self, Lint};
use crate::convert::RunHooks;
use crate::settings::{Settings, VarValue};

const KNOWN: &str =
    "from to checks format diagnostics fail-on sandbox data-dir variable metadata help";

const LINT: u8 = 1;
const AUDIT: u8 = 2;
const FONTS: u8 = 4;
const PDF: u8 = 8;
const INJECTION: u8 = 16;
const CHECKS: [(&str, u8); 5] = [
    ("lint", LINT),
    ("audit", AUDIT),
    ("fonts", FONTS),
    ("pdf", PDF),
    ("injection", INJECTION),
];

const ERROR: u8 = 1;
const WARNING: u8 = 2;
const NOTE: u8 = 4;
const DROPPED: u8 = 8;
const DEGRADED: u8 = 16;
const FLATTENED: u8 = 32;

const FAIL_ON: [(&str, u8); 6] = [
    ("error", ERROR),
    ("warning", ERROR | WARNING),
    ("dropped", DROPPED),
    ("degraded", DROPPED | DEGRADED),
    ("any", u8::MAX),
    ("never", 0),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FailOn(u8);

impl FailOn {
    pub(super) const ERROR: FailOn = FailOn(ERROR);
    pub(super) const WARNING: FailOn = FailOn(ERROR | WARNING);
    pub(super) const DROPPED: FailOn = FailOn(DROPPED);

    pub(super) fn parse(command: &str, value: &str) -> CliResult<FailOn> {
        let never_alone = value == "never" || value.split(',').all(|item| item != "never");
        bits(&FAIL_ON, value)
            .filter(|_| never_alone)
            .map(FailOn)
            .ok_or_else(|| {
                crate::opt_err_fmt(format_args!(
                    "weavon {command}: unknown --fail-on value '{value}'. Give a comma list of error, warning, dropped, degraded and any, or never alone."
                ))
            }).map_err(Into::into)
    }

    fn fails(self, report: &Report) -> bool {
        let diagnostics = report
            .diagnostics
            .iter()
            .flat_map(|(diagnostics, _)| diagnostics)
            .map(|diagnostic| match diagnostic.severity {
                Severity::Error => ERROR,
                Severity::Warning => WARNING,
                Severity::Info | Severity::Hint => NOTE,
            });
        let events = report
            .loss
            .iter()
            .flat_map(|loss| &loss.events)
            .map(|event| match event.severity {
                LossSeverity::Dropped => DROPPED,
                LossSeverity::Degraded => DEGRADED,
                LossSeverity::Flattened => FLATTENED,
            });
        diagnostics.chain(events).any(|kind| self.0 & kind != 0)
    }
}

pub(crate) struct Report {
    pub(super) diagnostics: Option<(Vec<Diagnostic>, SourceMap)>,
    pub(super) loss: Option<LossReport>,
}

impl Report {
    pub(super) fn write(&self, format: DiagnosticFormat, fail_on: FailOn) -> Result<i32> {
        let mut text = match &self.diagnostics {
            Some((diagnostics, sources)) => match format {
                DiagnosticFormat::Human => render_human(
                    diagnostics,
                    sources,
                    crate::terminal::stdout_surface().styled(),
                ),
                DiagnosticFormat::Json => render_json(diagnostics, sources),
                DiagnosticFormat::Sarif => render_lint_sarif(diagnostics, sources, WEAVON_VERSION),
            },
            None => String::new(),
        };
        if let Some(loss) = &self.loss {
            if format == DiagnosticFormat::Human && !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&loss.render(format, false, WEAVON_VERSION));
        }
        write_output(None, text.as_bytes())?;
        Ok(i32::from(fail_on.fails(self)))
    }
}

fn option_error(text: String) -> Error {
    Error::Option(text.into_text())
}

fn bits(table: &[(&str, u8)], value: &str) -> Option<u8> {
    value.split(',').try_fold(0, |bits, item| {
        table
            .iter()
            .find(|(name, _)| *name == item)
            .map(|(_, more)| bits | more)
    })
}

fn parse_checks(value: &str) -> CliResult<u8> {
    bits(&CHECKS, value)
        .ok_or_else(|| {
            option_error(weavon::ast::join_text!(
                "weavon check: unknown --checks value '",
                value,
                "'. Give a comma list of lint, audit, fonts, pdf and injection."
            ))
        })
        .map_err(Into::into)
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("check", KNOWN, arguments);
    let mut settings = Settings::default();
    let mut format = DiagnosticFormat::Human;
    let mut fail_on = FailOn::ERROR;
    let mut checks = None;
    let mut input = None;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "-f" | "--from" => settings.from = Some(args.value(&name, value)?),
                "-t" | "--to" => settings.to = Some(args.value(&name, value)?),
                "--checks" => checks = Some(parse_checks(&args.value(&name, value)?)?),
                "--format" | "--diagnostics" => {
                    let value = args.value(&name, value)?;
                    format = DiagnosticFormat::parse(&value).ok_or_else(|| {
                        option_error(weavon::ast::join_text!(
                            "weavon check: unknown ", name, " value '", value,
                            "'. The values are human, json and sarif."
                        ))
                    })?;
                },
                "--fail-on" => fail_on = FailOn::parse("check", &args.value(&name, value)?)?,
                "--sandbox" => {
                    args.flag(&name, value)?;
                    settings.sandbox = true;
                },
                "--data-dir" => {
                    settings.data_dir = Some(args.value(&name, value)?);
                },
                "-V" | "--variable" => {
                    let raw = args.value(&name, value)?;
                    let (k, v) = raw
                        .split_once('=')
                        .or_else(|| raw.split_once(':'))
                        .map_or((raw.as_str(), "true"), |(k, v)| (k, v));
                    settings
                        .variables
                        .push((k.to_owned(), VarValue::Text(v.to_owned())));
                },
                "-M" | "--metadata" => {
                    let raw = args.value(&name, value)?;
                    let (k, v) = raw
                        .split_once('=')
                        .or_else(|| raw.split_once(':'))
                        .map_or((raw.as_str(), "true"), |(k, v)| (k, v));
                    settings.metadata.push((
                        k.to_owned(),
                        weavon::ast::MetaValue::MetaString(v.into_text()),
                    ));
                },
                _ => return Err(args.unknown(&name)),
            },
            Arg::Positional(path) => {
                if input.is_some() {
                    return Err(args.extra(&path));
                }
                input = Some(path);
            }
        }
    }

    let input = input.unwrap_or_else(|| "-".to_owned());
    let stdin = is_stdin(Some(&input));
    let pdf_input = !stdin
        && input
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf"));
    let checks = checks.unwrap_or(if pdf_input { PDF } else { FONTS });
    let to_pdf = *settings.to.get_or_insert_with(|| "pdf".to_owned()) == FormatId::Pdf;
    let converts = checks & (AUDIT | FONTS) != 0 || checks & PDF != 0 && !pdf_input;
    if checks & PDF != 0 && !pdf_input && !to_pdf {
        return Err(option_error(
            "weavon check: --checks pdf needs a PDF input or --to pdf.".to_owned(),
        ));
    }
    let readers = [checks & LINT != 0, converts, checks & INJECTION != 0];
    if stdin && readers.into_iter().filter(|reads| *reads).count() > 1 {
        return Err(option_error(
            "weavon check: these checks read standard input more than one time. Give the document as FILE.".to_owned(),
        ));
    }

    let (mut diagnostics, mut sources) = if checks & LINT != 0 {
        lint::findings(Lint::of_check(
            settings.from.clone(),
            input.clone(),
            settings.sandbox,
        ))?
    } else {
        (Vec::new(), SourceMap::new())
    };
    if checks & AUDIT != 0 {
        settings.native.loss_report = Some(format);
    }
    let conversion = if converts {
        convert(settings, input.clone())?
    } else {
        Conversion::default()
    };
    if checks & FONTS != 0 {
        diagnostics.extend(conversion.diagnostics.into_iter().map(|mut diagnostic| {
            diagnostic.primary = None;
            diagnostic
        }));
    }
    if checks & PDF != 0 {
        let bytes = match conversion.output {
            Some(bytes) if !pdf_input => bytes,
            _ => read_bytes(Some(&input), &mut native_context())?,
        };
        diagnostics.extend(pdf_findings(&bytes));
    }
    if checks & INJECTION != 0 {
        let bytes = read_bytes(Some(&input), &mut native_context())?;
        Report::injection(
            bytes,
            (!stdin).then_some(input.as_str()),
            None,
            &mut sources,
            &mut diagnostics,
        );
    }
    Report {
        diagnostics: (checks & !AUDIT != 0).then_some((diagnostics, sources)),
        loss: conversion.loss,
    }
    .write(format, fail_on)
}

impl Report {
    pub(crate) fn injection(
        bytes: Vec<u8>,
        source: Option<&str>,
        format: Option<FormatId>,
        sources: &mut SourceMap,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let mut shield = ShieldInput::new(&bytes);
        shield.source_name = source;
        shield.format = format;
        let name = source.unwrap_or("<stdin>");
        let file = sources.add_file(name, String::from_utf8_lossy(&bytes));
        const STAGES: ScanStages = ScanStages::NONE
            .with_unicode()
            .with_intent()
            .with_intent_encoded()
            .with_intent_multilingual()
            .with_markup_markdown()
            .with_markup_basic()
            .with_markup_html_css()
            .with_markup_latex_rtf()
            .with_office_docx_epub()
            .with_office_pptx_odf()
            .with_office_xlsx();
        let report = scan_with_stages(&shield, &ShieldOptions::default(), &STAGES);
        diagnostics.extend(
            report
                .findings()
                .iter()
                .map(|finding| shield_diagnostic(finding, file)),
        );
    }
}

fn shield_diagnostic(finding: &ShieldFinding, file: FileId) -> Diagnostic {
    let mut diagnostic = finding.check_diagnostic(match finding.severity {
        ShieldSeverity::High => Severity::Error,
        ShieldSeverity::Medium => Severity::Warning,
        ShieldSeverity::Low => Severity::Info,
    });
    diagnostic.primary = finding.byte_span.and_then(|(start, end)| {
        Some(ByteSpan::new(
            file,
            u32::try_from(start).ok()?,
            u32::try_from(end).ok()?,
        ))
    });
    diagnostic
}

fn pdf_findings(bytes: &[u8]) -> Vec<Diagnostic> {
    let mut findings = Vec::new();
    for standard in [
        weavon_pdf::ComplianceStandard::PdfA2u,
        weavon_pdf::ComplianceStandard::PdfUa1,
    ] {
        let report = weavon_pdf::check_pdf_compliance(bytes, standard);
        for check in report.checks {
            if !check.passed {
                findings.push(Diagnostic::warning(
                    weavon::ast::join_text!("W_PDF_CHECK_", check.id.to_ascii_uppercase()),
                    format!("{} ({}): {}", standard.as_str(), check.id, check.message),
                ));
            }
        }
    }
    findings
}

#[derive(Default)]
pub(super) struct Conversion {
    diagnostics: Vec<Diagnostic>,
    output: Option<Vec<u8>>,
    pub(super) loss: Option<LossReport>,
}

pub(super) fn convert(mut settings: Settings, input: String) -> CliResult<Conversion> {
    settings.native.mode = CompatMode::Native;
    settings.output_file = Some("-".to_owned());
    settings.verbosity = Verbosity::Error;
    if settings.to.as_ref().is_some_and(|to| *to == FormatId::Pdf) {
        settings.pdf_engine = Some(weavon_pdf::EMBEDDED_ENGINE.to_owned());
    }
    let wants_loss = settings.native.loss_report.is_some();
    let thread = std::thread::Builder::new()
        .stack_size(crate::CONVERSION_STACK_BYTES)
        .spawn(move || -> Result<Conversion> {
            let mut output = None;
            let mut diagnostics = Vec::new();
            let mut loss = None;
            let hooks = RunHooks {
                output: Some(&mut output),
                diagnostics: Some(&mut diagnostics),
                loss_report: wants_loss.then_some(&mut loss),
                ..RunHooks::default()
            };
            crate::convert::run_with(settings, vec![input], hooks)?;
            Ok(Conversion {
                diagnostics,
                output,
                loss: wants_loss.then(|| loss.unwrap_or_default()),
            })
        })
        .map_err(|error| {
            Error::ShouldNeverHappen(
                weavon::ast::join_text!("The check thread: ", error).into_text(),
            )
        })?;
    thread
        .join()
        .unwrap_or_else(|_| {
            Err(Error::ShouldNeverHappen(
                "The check thread stopped.".into_text(),
            ))
        })
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use weavon::shield::scan;

    use super::*;

    #[test]
    fn a_rule_finding_keeps_its_rule_snippet_fix_and_place() {
        let text = "Hi \u{E0072}\u{E0075}\u{E006E} there.\n";
        let report = scan(
            &ShieldInput::new(text.as_bytes()).with_format(FormatId::Plain),
            &ShieldOptions::default(),
        );
        let finding = report
            .findings()
            .iter()
            .find(|finding| finding.rule_id == "SHIELD-UNI-TAG")
            .expect("a tag finding");
        let diagnostic = shield_diagnostic(finding, FileId(3));
        assert_eq!(diagnostic.code, "W_SHIELD_HIDDEN_CHANNEL");
        assert_eq!(diagnostic.severity, Severity::Error);
        assert!(
            diagnostic
                .message
                .ends_with(" The rule SHIELD-UNI-TAG found decoded tag text \"run\"."),
            "{}",
            diagnostic.message
        );
        assert_eq!(diagnostic.help.as_deref(), Some(finding.fix.as_str()));
        assert_eq!(diagnostic.primary, Some(ByteSpan::new(FileId(3), 3, 15)));
    }
}
