//! `weavon check`: check a document for missing glyphs, font issues, and PDF compliance.

use weavon::lint::render_lint_sarif;
use weavon::{
    CompatMode, Diagnostic, DiagnosticFormat, Error, FormatId, Result, Severity, SourceMap,
    Verbosity, WEAVON_VERSION, render_human, render_json,
};

use super::args::{Arg, Args};
use super::document::{is_stdin, native_context, read_bytes, write_output};
use crate::convert::RunHooks;
use crate::settings::{Settings, VarValue};

const KNOWN: &str = "from to format diagnostics fail-on sandbox data-dir variable metadata help";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailOn {
    Error,
    Warning,
    Never,
}

impl FailOn {
    fn fails(self, diagnostic: &Diagnostic) -> bool {
        match self {
            FailOn::Error => diagnostic.severity == Severity::Error,
            FailOn::Warning => matches!(diagnostic.severity, Severity::Error | Severity::Warning),
            FailOn::Never => false,
        }
    }
}

fn option_error(text: String) -> Error {
    Error::Option(text.into())
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("check", KNOWN, arguments);
    let mut settings = Settings::default();
    let mut format = DiagnosticFormat::Human;
    let mut fail_on = FailOn::Warning;
    let mut input = None;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) => match name.as_str() {
                "-f" | "--from" => settings.from = Some(args.value(&name, value)?),
                "-t" | "--to" => settings.to = Some(args.value(&name, value)?),
                "--format" | "--diagnostics" => {
                    let value = args.value(&name, value)?;
                    format = DiagnosticFormat::parse(&value).ok_or_else(|| {
                        option_error(format!(
                            "weavon check: unknown {name} value '{value}'. The values are human, json and sarif."
                        ))
                    })?;
                }
                "--fail-on" => {
                    let value = args.value(&name, value)?;
                    fail_on = match value.as_str() {
                        "error" => FailOn::Error,
                        "warning" => FailOn::Warning,
                        "never" => FailOn::Never,
                        _ => {
                            return Err(option_error(format!(
                                "weavon check: unknown --fail-on value '{value}'. The values are error, warning and never."
                            )));
                        }
                    };
                }
                "--sandbox" => {
                    args.flag(&name, value)?;
                    settings.sandbox = true;
                }
                "--data-dir" => {
                    settings.data_dir = Some(args.value(&name, value)?);
                }
                "-V" | "--variable" => {
                    let raw = args.value(&name, value)?;
                    let (k, v) = raw
                        .split_once('=')
                        .or_else(|| raw.split_once(':'))
                        .map_or((raw.as_str(), "true"), |(k, v)| (k, v));
                    settings
                        .variables
                        .push((k.to_owned(), VarValue::Text(v.to_owned())));
                }
                "-M" | "--metadata" => {
                    let raw = args.value(&name, value)?;
                    let (k, v) = raw
                        .split_once('=')
                        .or_else(|| raw.split_once(':'))
                        .map_or((raw.as_str(), "true"), |(k, v)| (k, v));
                    settings
                        .metadata
                        .push((k.to_owned(), weavon::ast::MetaValue::MetaString(v.into())));
                }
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
    let is_pdf_input = !is_stdin(Some(&input))
        && input
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf"));

    let findings = if is_pdf_input {
        check_existing_pdf(&input)?
    } else {
        check_document(settings, input)?
    };

    let sources = SourceMap::new();
    let text = match format {
        DiagnosticFormat::Human => render_human(
            &findings,
            &sources,
            crate::terminal::stdout_surface().styled(),
        ),
        DiagnosticFormat::Json => render_json(&findings, &sources),
        DiagnosticFormat::Sarif => render_lint_sarif(&findings, &sources, WEAVON_VERSION),
    };
    write_output(None, text.as_bytes())?;
    Ok(i32::from(findings.iter().any(|d| fail_on.fails(d))))
}

fn check_existing_pdf(path: &str) -> Result<Vec<Diagnostic>> {
    let mut context = native_context();
    let bytes = read_bytes(Some(path), &mut context)?;
    let mut findings = Vec::new();
    for standard in [
        weavon_pdf::ComplianceStandard::PdfA2u,
        weavon_pdf::ComplianceStandard::PdfUa1,
    ] {
        let report = weavon_pdf::check_pdf_compliance(&bytes, standard);
        for check in report.checks {
            if !check.passed {
                findings.push(Diagnostic::warning(
                    format!("W_PDF_CHECK_{}", check.id.to_ascii_uppercase()),
                    format!("{} ({}): {}", standard.as_str(), check.id, check.message),
                ));
            }
        }
    }
    Ok(findings)
}

fn check_document(mut settings: Settings, input: String) -> Result<Vec<Diagnostic>> {
    let to = settings.to.clone().unwrap_or_else(|| "pdf".to_owned());
    settings.to = Some(to.clone());
    settings.native.mode = CompatMode::Native;
    settings.output_file = Some("-".to_owned());
    // Capture diagnostics silently during conversion so `weavon check` renders
    // them cleanly once on stdout in the requested format.
    settings.verbosity = Verbosity::Error;
    if to == FormatId::Pdf {
        settings.pdf_engine = Some(weavon_pdf::EMBEDDED_ENGINE.to_owned());
    }
    let thread = std::thread::Builder::new()
        .stack_size(crate::CONVERSION_STACK_BYTES)
        .spawn(move || -> Result<Vec<Diagnostic>> {
            let mut output = None;
            let mut diagnostics = Vec::new();
            let hooks = RunHooks {
                output: Some(&mut output),
                diagnostics: Some(&mut diagnostics),
                ..RunHooks::default()
            };
            crate::convert::run_with(settings, vec![input], hooks)?;
            Ok(diagnostics)
        })
        .map_err(|error| Error::ShouldNeverHappen(format!("The check thread: {error}").into()))?;
    thread
        .join()
        .unwrap_or_else(|_| Err(Error::ShouldNeverHappen("The check thread stopped.".into())))
}
