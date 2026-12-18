//! The conversion mode and the native options of the command line (ADR 28
//! and ADR 34).
//!
//! The program resolves the [`CompatMode`] one time, before `--version`,
//! `--help`, a subcommand or a defaults file ([`resolve_mode`]). Compat mode
//! keeps each message, exit code and output of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. Native mode
//! adds the options of [`native_options`], `weavon.yaml` ([`config`]) and
//! "did you mean?" hints ([`hints`]).

pub mod config;
pub mod hints;
pub mod trust;

use weavon::ast::slicing::SliceExt as _;
use weavon::citations_lock::ResolveCitationsMode;
use weavon::{CompatMode, DiagnosticFormat, Result};

use crate::opts::{NativeAction, NativeDef, SECRET};

/// The environment variable that selects the mode when the command line
/// has no `--compat`.
pub const COMPAT_VARIABLE: &str = "WEAVON_COMPAT";

/// The environment variable that turns off outbound HTTP/HTTPS access in
/// native mode (`1`, `true`, `yes` or `on`, case-insensitive).
pub const OFFLINE_VARIABLE: &str = "WEAVON_OFFLINE";

/// Returns `true` when an environment value requests offline mode.
pub fn offline_env_enabled(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        weavon::ast::is_name!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// Returns `true` when `WEAVON_OFFLINE` requests offline mode.
pub(crate) fn offline_from_env() -> bool {
    offline_env_enabled(std::env::var(OFFLINE_VARIABLE).ok().as_deref())
}

/// The Pandoc JSON API version written to external JSON filters in native mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilterApiVersion {
    /// Pandoc 3 JSON (`pandoc-api-version` 1.23.1.2, default).
    #[default]
    V1_23,
    /// Legacy Pandoc 2 JSON (`pandoc-api-version` 1.22.2.1).
    V1_22,
}

impl FilterApiVersion {
    /// Parses `1.22` or `1.23` (ignoring surrounding ASCII whitespace).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "1.22" => Some(Self::V1_22),
            "1.23" => Some(Self::V1_23),
            _ => None,
        }
    }

    /// Returns the canonical option value (`"1.22"` or `"1.23"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V1_22 => "1.22",
            Self::V1_23 => "1.23",
        }
    }

    /// Returns `true` when legacy 1.22 mode is active.
    pub const fn is_v1_22(self) -> bool {
        matches!(self, Self::V1_22)
    }
}

/// The native settings of one run. The default is compat mode with no
/// native option, so a caller that does not resolve the mode gets the
/// behaviour of Pandoc.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NativeSettings {
    /// The conversion mode.
    pub mode: CompatMode,
    /// Output selected by `--json` or `--error-format=json`.
    pub json: crate::JsonMode,
    /// True when `--compat` or `WEAVON_COMPAT` was explicitly provided.
    pub compat_explicit: bool,
    /// `--help-all`: print full native and Pandoc option tables.
    pub help_all: bool,
    /// `--diagnostics=human|json|sarif`.
    pub diagnostics: Option<DiagnosticFormat>,
    /// `--filter-api=1.22|1.23`: Pandoc JSON API version for external filters.
    pub filter_api: Option<FilterApiVersion>,
    /// `--loss-report[=human|json|sarif]`: the form of the conversion loss
    /// report. `--loss-report-file` alone also sets it.
    pub loss_report: Option<DiagnosticFormat>,
    /// `--loss-report-file=PATH`: the file of the loss report. `None`
    /// writes the report to standard error.
    pub loss_report_file: Option<String>,
    /// The dependency file of `--depfile=FILE` and the files that the run
    /// read.
    pub depfile: Option<crate::convert::Depfile>,
    /// Each `-o` of a command line with more than one, in order.
    pub outputs: Vec<crate::convert::OutputFile>,
    /// The `--map` steps of the output of this run.
    pub map: Vec<crate::convert::Step>,
    /// `--clean`.
    pub clean: bool,
    /// `--main-content`.
    pub main_content: bool,
    /// `--password=PASS` or `--password-env=VAR`.
    pub password: Option<PasswordOption>,
    /// `--base-url=URL`.
    pub base_url: Option<String>,
    /// `--envelope` puts the text output between the boundary lines of an
    /// untrusted document.
    pub envelope: bool,
    /// `--profile=NAME`.
    pub profile: Option<String>,
    /// `--print-config`.
    pub print_config: bool,
    /// `--no-config`.
    pub no_config: bool,
    /// `--output-dir=DIR`.
    pub output_dir: Option<String>,
    /// `--jobs=N` or `-j N`.
    pub jobs: Option<usize>,
    /// `--keep-going`.
    pub keep_going: bool,
    /// `--max-memory=MIB` sets the memory limit of the conversion.
    pub max_memory: Option<weavon::memory::MemoryLimit>,
    /// `--emit-llms-txt`.
    pub emit_llms_txt: bool,
    /// `--config=PATH` names a project file, which the user trusts.
    pub config: Option<String>,
    /// The Lua scripts of a project file that the trust record holds, with
    /// the bytes that the check hashed.
    pub trusted: Option<std::sync::Arc<trust::TrustedScripts>>,
    /// `--include-root=DIR` names the folder that `x_include` files must be in.
    pub include_root: Option<String>,
    /// `--allow-include-outside` lets `x_include` read each file.
    pub allow_include_outside: bool,
    /// `--preserve-yaml-types` keeps the text of each plain YAML scalar in
    /// metadata, so `version: 3.10` stays `3.10`.
    pub preserve_yaml_types: bool,
    /// `--resolve-citations=off|lockfile|update` resolves the citation keys
    /// `doi:`, `arxiv:`, `pmid:` and `isbn:`.
    pub resolve_citations: ResolveCitationsMode,
    /// `--citations-lockfile=PATH`. `None` uses `weavon-citations.lock.json`.
    pub citations_lockfile: Option<String>,
    /// `--diagram-cache=DIR` names the folder of the `x_diagrams` cache.
    pub diagram_cache: Option<String>,
    /// `--cache-dir=DIR` overrides the persistent incremental build cache
    /// folder (default `.weavon-cache`).
    pub cache_dir: Option<String>,
    /// `--no-cache` disables reading and writing the persistent build cache.
    pub no_cache: bool,
    /// `--math-svg` converts TeX math to SVG during HTML conversion (ADR 31).
    /// It has priority over the other math options.
    pub math_svg: bool,
    /// `--offline` (or `WEAVON_OFFLINE=1`) disables all outbound HTTP/HTTPS
    /// requests in native mode. Compat mode always keeps network access off.
    pub offline: bool,
    /// `--docx-live-fields` emits live Word `REF`/`SEQ` and Zotero citation
    /// fields in DOCX output.
    pub docx_live_fields: bool,
    /// `--pdf-preset=PRESET` selects a PDF layout preset
    /// (`article|report|book|letter|resume|slides`).
    pub pdf_preset: Option<String>,
    /// `--pdf-standard=STANDARD` selects PDF archival/accessibility standards
    /// (for example `a-2u`, `a-2b`, `ua-1`, `a-2u,ua-1`, or `none`).
    pub pdf_standard: Option<String>,
    /// `--pdf-fallback=MODE` selects external PDF fallback behavior
    /// (`off|fragment|document`).
    pub pdf_fallback: Option<String>,
    /// `--optimize-assets` enables content-hash deduplication and oversized
    /// raster downscaling during `weavon build`.
    pub optimize_assets: bool,
    /// `--max-image-width=PX` sets the maximum pixel width for raster image
    /// downscaling during `--optimize-assets` (default `1600`).
    pub max_image_width: Option<u32>,
    /// `--pdf-prepend=FILE` (repeatable) prepends external PDF pages before body pages.
    pub pdf_prepend: Vec<String>,
    /// `--pdf-append=FILE` (repeatable) appends external PDF pages after body pages.
    pub pdf_append: Vec<String>,
    /// `--pdf-watermark=TEXT` stamps a translucent diagonal watermark on every page.
    pub pdf_watermark: Option<String>,
    /// `--pdf-bates=SPEC` stamps sequential Bates numbers (e.g. `CASE-000001`) on every page.
    pub pdf_bates: Option<String>,
    /// `--pdf-check[=pdfa-2u|pdfa-2b|pdfua-1|all]` runs built-in PDF compliance checks.
    pub pdf_check: Option<PdfCheckTarget>,
    /// True when `--pdf-check=<STANDARD>` was passed explicitly (rather than bare `--pdf-check`).
    pub pdf_check_explicit: bool,
}

/// The password of an encrypted PDF input, with the option that gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordOption {
    /// `password` or `password-env`.
    pub option: &'static str,
    /// The password.
    pub password: weavon::Password,
}

impl NativeSettings {
    /// Returns the effective JSON filter API version for this run.
    /// Compatibility mode always uses 1.23.
    pub fn effective_filter_api(&self) -> FilterApiVersion {
        if self.mode.is_native() {
            self.filter_api.unwrap_or_default()
        } else {
            FilterApiVersion::V1_23
        }
    }

    pub(crate) fn record_read(&self, path: &str) {
        if let Some(depfile) = &self.depfile {
            depfile.record(path);
        }
    }

    /// Returns `false` when a trusted project file is in use and does not
    /// name `setting` as a filter, a custom script or a PDF engine.
    pub fn guards(&self, setting: &str) -> bool {
        self.trusted
            .as_ref()
            .is_none_or(|trusted| trusted.names(setting))
    }
}

pub(crate) fn password_env(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| {
        crate::opt_err_fmt(format_args!(
            "The environment variable '{name}' of --password-env is not set."
        ))
    })
}

/// Parses the value of `--filter-api`.
///
/// # Errors
///
/// A value other than `1.22` and `1.23` gives [`weavon::Error::Option`].
pub fn parse_filter_api(value: &str) -> Result<FilterApiVersion> {
    FilterApiVersion::parse(value).ok_or_else(|| {
        crate::opt_err_fmt(format_args!(
            "Unknown --filter-api value '{value}'. The values are 1.22 and 1.23."
        ))
    })
}

/// Runs `step`, with no start guard when `guarded` is `false`.
pub fn run_step<T>(
    guarded: bool,
    context: &mut weavon::Context,
    step: impl FnOnce(&mut weavon::Context) -> T,
) -> T {
    if guarded {
        step(context)
    } else {
        context.without_start_guard(step)
    }
}

/// The native options of a conversion. Compat mode does not know them.
pub fn native_options() -> &'static [NativeDef] {
    static OPTIONS: std::sync::OnceLock<Vec<NativeDef>> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| {
        let mut opts: Vec<NativeDef> =
            weavon_data::cold::get(weavon_data::cold::CLI_NATIVE_OPTIONS)
                .lines()
                .filter_map(|line| {
                    let mut parts = line.split('\t');
                    let long = parts.next()?;
                    let short = parts.next()?.chars().next();
                    let value = parts.next().filter(|s| !s.is_empty());
                    let optional = parts.next()? == "1";
                    Some(NativeDef {
                        long,
                        short,
                        value,
                        optional,
                    })
                })
                .collect();
        opts.push(NativeDef {
            long: "clean-markup",
            short: None,
            value: None,
            optional: false,
        });
        opts
    })
}

/// Removes each `--compat` option before `--` and returns the mode with the
/// other arguments.
///
/// The order is: the last `--compat` value of the command line, else the
/// value of `WEAVON_COMPAT` (`env_value`), else the default of the program
/// name ([`CompatMode::for_program_name`]).
///
/// # Errors
///
/// An unknown value or a `--compat` with no value gives [`weavon::Error::Option`].
/// Resolves the conversion mode and reports whether `--compat` or
/// `WEAVON_COMPAT` was explicitly provided.
pub fn resolve_mode_with_origin(
    args: &[String],
    env_value: Option<&str>,
    program: &str,
) -> Result<(CompatMode, Vec<String>, bool)> {
    let mut rest = Vec::with_capacity(args.len());
    let mut explicit = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            rest.push(arg.clone());
            rest.extend(iter.by_ref().cloned());
            break;
        }
        if arg.strip_prefix("--") == Some(SECRET) {
            rest.push(arg.clone());
            rest.extend(iter.next().cloned());
            continue;
        }
        let value = if let Some(value) = arg.strip_prefix("--compat=") {
            value.to_owned()
        } else if arg == "--compat" {
            iter.next()
                .cloned()
                .ok_or_else(|| crate::opt_err("option `--compat' requires an argument MODE"))?
        } else {
            rest.push(arg.clone());
            continue;
        };
        explicit = Some(parse_mode(&value, "--compat")?);
    }
    let env_non_empty = env_value.filter(|value| !value.is_empty());
    let from_explicit = explicit.is_some() || env_non_empty.is_some();
    let mode = match (explicit, env_non_empty) {
        (Some(mode), _) => mode,
        (None, Some(value)) => parse_mode(value, COMPAT_VARIABLE)?,
        (None, None) => CompatMode::for_program_name(program),
    };
    Ok((mode, rest, from_explicit))
}

/// Removes each `--compat` option before `--` and returns the mode with the
/// other arguments.
pub fn resolve_mode(
    args: &[String],
    env_value: Option<&str>,
    program: &str,
) -> Result<(CompatMode, Vec<String>)> {
    let (mode, rest, _) = resolve_mode_with_origin(args, env_value, program)?;
    Ok((mode, rest))
}

fn parse_mode(value: &str, origin: &str) -> Result<CompatMode> {
    CompatMode::parse(value).ok_or_else(|| {
        crate::opt_err_fmt(format_args!(
            "Unknown {origin} value '{value}'. The values are pandoc, native, weavon, pandoc-3.14 and pandoc-3.13."
        ))
    })
}

/// Returns the form of the last `--diagnostics` option of a conversion
/// command line when it is `json` or `sarif`. A subcommand, which has its
/// own output, gives `None`.
pub fn machine_diagnostics(args: &[String]) -> Option<DiagnosticFormat> {
    if args
        .first()
        .is_some_and(|first| crate::subcommands::Subcommand::from_name(first).is_some())
    {
        return None;
    }
    let mut format = None;
    let mut args = args.iter().take_while(|arg| *arg != "--");
    while let Some(arg) = args.next() {
        if arg.strip_prefix("--") == Some(SECRET) {
            args.next();
            continue;
        }
        let value = match arg.strip_prefix("--diagnostics") {
            Some("") => args.next().map(String::as_str),
            Some(value) => value.strip_prefix('='),
            None => continue,
        };
        format = value.and_then(DiagnosticFormat::parse);
    }
    format.filter(|format| *format != DiagnosticFormat::Human)
}

/// Applies one native option to the settings.
///
/// # Errors
///
/// A value of the wrong form gives [`weavon::Error::Option`].
pub fn apply(native: &mut NativeSettings, action: &NativeAction) -> Result<()> {
    let value = action.value.clone().unwrap_or_default();
    weavon::ast::match_name! { action.name,
        "help-all" => native.help_all = true,
        "diagnostics" => {
            native.diagnostics = Some(DiagnosticFormat::parse(&value).ok_or_else(|| {
                crate::opt_err_fmt(format_args!(
                    "Unknown --diagnostics value '{value}'. The values are human, json and sarif."
                ))
            })?);
        },
        "filter-api" => native.filter_api = Some(parse_filter_api(&value)?),
        "loss-report" => {
            native.loss_report = Some(match action.value.as_deref() {
                None => DiagnosticFormat::Human,
                Some(value) => DiagnosticFormat::parse(value).ok_or_else(|| {
                    crate::opt_err_fmt(format_args!(
                        "Unknown --loss-report value '{value}'. The values are human, json and sarif."
                    ))
                })?,
            });
        },
        "loss-report-file" => {
            // The file name gives the form when `--loss-report` gives none:
            // `.json` gives JSON and `.sarif` gives SARIF.
            let lower = value.to_ascii_lowercase();
            let format = if lower.ends_with(".sarif") || lower.ends_with(".sarif.json") {
                DiagnosticFormat::Sarif
            } else if lower.ends_with(".json") {
                DiagnosticFormat::Json
            } else {
                DiagnosticFormat::Human
            };
            native.loss_report.get_or_insert(format);
            native.loss_report_file = Some(value);
        },
        "depfile" => {
            if value.is_empty()
                || value == "-"
                || value.ends_with(std::path::is_separator)
                || std::path::Path::new(&value).is_dir()
            {
                return Err(crate::opt_err(
                    "--depfile needs a file name, not a folder or standard output.",
                ));
            }
            native.depfile = Some(crate::convert::Depfile::new(value));
        },
        "clean" | "clean-markup" => native.clean = true,
        "main-content" => native.main_content = true,
        "password" | "password-env" => {
            if native
                .password
                .as_ref()
                .is_some_and(|given| given.option != action.name)
            {
                return Err(crate::opt_err(
                    "Use --password or --password-env, not both.",
                ));
            }
            let password = if action.name == "password" {
                value
            } else {
                password_env(&value)?
            };
            native.password = Some(PasswordOption {
                option: action.name,
                password: weavon::Password::new(password),
            });
        },
        "base-url" => native.base_url = Some(value),
        "envelope" => native.envelope = true,
        "profile" => native.profile = Some(value),
        "print-config" => native.print_config = true,
        "no-config" => native.no_config = true,
        "output-dir" => native.output_dir = Some(value),
        "jobs" => native.jobs = Some(parse_jobs(&value)?),
        "max-memory" => {
            let limit = weavon::memory::MemoryLimit::parse_mib(&value)
                .map_err(|message| crate::opt_err(&message))?;
            native.max_memory = Some(limit);
        },
        "keep-going" => native.keep_going = true,
        "emit-llms-txt" => native.emit_llms_txt = true,
        "config" => native.config = Some(value),
        "include-root" => native.include_root = Some(value),
        "allow-include-outside" => native.allow_include_outside = true,
        "preserve-yaml-types" => native.preserve_yaml_types = true,
        "resolve-citations" => {
            native.resolve_citations = ResolveCitationsMode::parse(&value).ok_or_else(|| {
                crate::opt_err_fmt(format_args!(
                    "Unknown --resolve-citations value '{value}'. The values are off, lockfile and update."
                ))
            })?;
        },
        "citations-lockfile" => native.citations_lockfile = Some(value),
        "diagram-cache" => native.diagram_cache = Some(value),
        "cache-dir" => native.cache_dir = Some(value),
        "no-cache" => native.no_cache = true,
        "math-svg" => native.math_svg = true,
        "offline" => native.offline = true,
        "docx-live-fields" => native.docx_live_fields = true,
        "pdf-preset" => native.pdf_preset = Some(parse_pdf_preset(&value)?),
        "pdf-standard" => native.pdf_standard = Some(parse_pdf_standard(&value)?),
        "pdf-fallback" => native.pdf_fallback = Some(parse_pdf_fallback(&value)?),
        "optimize-assets" => native.optimize_assets = true,
        "max-image-width" => native.max_image_width = Some(parse_max_image_width(&value)?),
        "pdf-prepend" => {
            if value.trim().is_empty() {
                return Err(crate::opt_err("--pdf-prepend requires a file path."));
            }
            native.pdf_prepend.push(value);
        },
        "pdf-append" => {
            if value.trim().is_empty() {
                return Err(crate::opt_err("--pdf-append requires a file path."));
            }
            native.pdf_append.push(value);
        },
        "pdf-watermark" => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(crate::opt_err(
                    "--pdf-watermark requires non-empty watermark text.",
                ));
            }
            native.pdf_watermark = Some(trimmed.to_owned());
        },
        "pdf-bates" => {
            if weavon_pdf::BatesSpec::parse(&value).is_none() {
                return Err(crate::opt_err_fmt(format_args!(
                    "Invalid --pdf-bates value '{value}'. Expected a trailing integer such as CASE-000001."
                )));
            }
            native.pdf_bates = Some(value.trim().to_owned());
        },
        "pdf-check" => {
            let (standard, explicit) = match action.value.as_deref() {
                None => (
                    PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::All),
                    false,
                ),
                Some(raw) => (parse_pdf_check(raw)?, true),
            };
            native.pdf_check = Some(standard);
            native.pdf_check_explicit = explicit;
        },
        _ => {}
    }
    Ok(())
}

/// Valid preset names accepted by `--pdf-preset`.
pub const PDF_PRESETS: &[&str] = &["article", "report", "book", "letter", "resume", "slides"];

/// Valid fallback modes accepted by `--pdf-fallback`.
pub const PDF_FALLBACK_MODES: &[&str] = &["off", "fragment", "document"];

/// Valid PDF standard tokens accepted by `--pdf-standard` (in addition to `none`).
const PDF_STANDARD_TOKENS: &[&str] = &["a-2b", "a-2u", "ua-1"];

/// Validates `--pdf-preset` and returns its canonical lowercase name.
pub(crate) fn parse_pdf_preset(value: &str) -> Result<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if PDF_PRESETS.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(crate::opt_err_fmt(format_args!(
            "Unknown --pdf-preset value '{value}'. The values are article, report, book, letter, resume and slides."
        )))
    }
}

/// Normalizes one `--pdf-standard` token (`a-2b`/`pdfa-2b`, `a-2u`/`pdfa-2u`,
/// `ua-1`/`pdfua-1`, or `none`) to its canonical short form.
fn normalize_pdf_standard_token(token: &str) -> Option<&'static str> {
    weavon::ast::match_name! { token,
        "none" => Some("none"),
        "a-2b" | "pdfa-2b" | "pdf/a-2b" => Some("a-2b"),
        "a-2u" | "pdfa-2u" | "pdf/a-2u" => Some("a-2u"),
        "ua-1" | "pdfua-1" | "pdf/ua-1" => Some("ua-1"),
        _ => None,
    }
}

/// Target standard selection for `--pdf-check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfCheckTarget {
    /// A single `weavon_pdf::ComplianceStandard` (`PdfA2b`, `PdfA2u`, `PdfUa1`, or `All`).
    Single(weavon_pdf::ComplianceStandard),
    /// Combined PDF/A-2b and PDF/UA-1 check set (`a-2b,ua-1`).
    PdfA2bAndUa1,
}

/// Merged compliance report produced by [`PdfCheckTarget::check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CliComplianceReport {
    pub(crate) standard_label: &'static str,
    pub(crate) passed: bool,
    pub(crate) checks: Vec<weavon_pdf::ComplianceCheck>,
    single_report: Option<weavon_pdf::ComplianceReport>,
}

impl CliComplianceReport {
    pub(crate) fn format_human(&self) -> String {
        use std::fmt::Write as _;

        if let Some(report) = &self.single_report {
            return report.format_human();
        }
        let mut out = String::new();
        let status = if self.passed { "PASS" } else { "FAIL" };
        let passed_count = self.checks.iter().filter(|c| c.passed).count();
        let _ = writeln!(
            out,
            "PDF compliance check ({}): {status} ({passed_count}/{} checks passed)",
            self.standard_label,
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

    pub(crate) fn format_json(&self) -> String {
        if let Some(report) = &self.single_report {
            return report.format_json();
        }
        let mut out = weavon::ast::json::JsonWriter::pretty(2);
        out.object(|w| {
            w.field_str("standard", self.standard_label);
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

impl PdfCheckTarget {
    /// Returns the canonical CLI display label for this check target.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Single(std) => std.as_str(),
            Self::PdfA2bAndUa1 => "pdfa-2b,pdfua-1",
        }
    }

    /// Runs the selected compliance checks against `pdf_bytes` and returns one merged report.
    pub(crate) fn check(self, pdf_bytes: &[u8]) -> CliComplianceReport {
        match self {
            Self::Single(std) => {
                let report = weavon_pdf::check_pdf_compliance(pdf_bytes, std);
                CliComplianceReport {
                    standard_label: std.as_str(),
                    passed: report.passed,
                    checks: report.checks.clone(),
                    single_report: Some(report),
                }
            }
            Self::PdfA2bAndUa1 => {
                let mut checks = weavon_pdf::check_pdf_compliance(
                    pdf_bytes,
                    weavon_pdf::ComplianceStandard::PdfA2b,
                )
                .checks;
                let parse_failed = checks.iter().any(|c| c.id == "pdf.parse" && !c.passed);
                if !parse_failed {
                    let ua_report = weavon_pdf::check_pdf_compliance(
                        pdf_bytes,
                        weavon_pdf::ComplianceStandard::PdfUa1,
                    );
                    checks.extend(ua_report.checks);
                }
                let passed = checks.iter().all(|c| c.passed);
                CliComplianceReport {
                    standard_label: self.as_str(),
                    passed,
                    checks,
                    single_report: None,
                }
            }
        }
    }
}

/// Validates `--pdf-check` (`a-2u`/`pdfa-2u`, `a-2b`/`pdfa-2b`, `ua-1`/`pdfua-1`,
/// `all`, or comma-separated combinations).
pub(crate) fn parse_pdf_check(value: &str) -> Result<PdfCheckTarget> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(crate::opt_err(
            "Unknown --pdf-check value ''. Expected one of: pdfa-2u, pdfa-2b, pdfua-1, or all.",
        ));
    }
    let mut want_a2b = false;
    let mut want_a2u = false;
    let mut want_ua = false;
    for raw in trimmed.split(',') {
        let token = raw.trim().to_ascii_lowercase();
        if token.is_empty() {
            return Err(crate::opt_err_fmt(format_args!(
                "Invalid --pdf-check value '{value}': empty standard token."
            )));
        }
        match weavon_pdf::ComplianceStandard::parse(&token) {
            Some(weavon_pdf::ComplianceStandard::PdfA2b) => want_a2b = true,
            Some(weavon_pdf::ComplianceStandard::PdfA2u) => want_a2u = true,
            Some(weavon_pdf::ComplianceStandard::PdfUa1) => want_ua = true,
            Some(weavon_pdf::ComplianceStandard::All) => {
                want_a2u = true;
                want_ua = true;
            }
            None => {
                return Err(crate::opt_err_fmt(format_args!(
                    "Unknown --pdf-check value '{raw}'. The values are pdfa-2u, pdfa-2b, pdfua-1 and all."
                )));
            }
        }
    }
    Ok(match (want_a2u, want_a2b, want_ua) {
        (true, _, true) => PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::All),
        (false, true, true) => PdfCheckTarget::PdfA2bAndUa1,
        (true, _, false) => PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::PdfA2u),
        (false, true, false) => PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::PdfA2b),
        (false, false, true) => PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::PdfUa1),
        (false, false, false) => PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::All),
    })
}

/// Validates `--pdf-standard` (`none` or comma-separated supported PDF standard
/// tokens: `a-2b`/`pdfa-2b`, `a-2u`/`pdfa-2u`, `ua-1`/`pdfua-1`).
pub(crate) fn parse_pdf_standard(value: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(crate::opt_err(
            "Unknown --pdf-standard value ''. Expected one of: none, pdfa-2b, pdfa-2u, pdfua-1.",
        ));
    }
    let mut tokens = Vec::new();
    for raw in trimmed.split(',') {
        let token = raw.trim().to_ascii_lowercase();
        if token.is_empty() {
            return Err(crate::opt_err_fmt(format_args!(
                "Invalid --pdf-standard value '{value}': empty standard token."
            )));
        }
        let Some(canonical) = normalize_pdf_standard_token(&token) else {
            return Err(crate::opt_err_fmt(format_args!(
                "Unknown --pdf-standard value '{token}'. Expected one of: none, pdfa-2b, pdfa-2u, pdfua-1."
            )));
        };
        tokens.push(canonical);
    }
    if tokens.len() == 1 && tokens.copy_at(0) == "none" {
        return Ok("none".to_owned());
    }
    for token in &tokens {
        if *token == "none" {
            return Err(crate::opt_err_fmt(format_args!(
                "Invalid --pdf-standard value '{value}': 'none' cannot be combined with other standards."
            )));
        }
        if !PDF_STANDARD_TOKENS.contains(token) {
            return Err(crate::opt_err_fmt(format_args!(
                "Unknown --pdf-standard value '{token}'. Expected one of: none, pdfa-2b, pdfa-2u, pdfua-1."
            )));
        }
    }
    Ok(tokens.join(","))
}

/// Validates `--pdf-fallback` and returns its canonical lowercase mode.
pub(crate) fn parse_pdf_fallback(value: &str) -> Result<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if PDF_FALLBACK_MODES.contains(&normalized.as_str()) {
        Ok(normalized)
    } else {
        Err(crate::opt_err_fmt(format_args!(
            "Unknown --pdf-fallback value '{value}'. The values are off, fragment and document."
        )))
    }
}

/// Reads the value of `--jobs`: a whole number from 1.
pub(crate) fn parse_jobs(value: &str) -> Result<usize> {
    value
        .parse::<usize>()
        .ok()
        .filter(|jobs| *jobs > 0)
        .ok_or_else(|| {
            crate::opt_err_fmt(format_args!(
                "--jobs must be a whole number from 1, not '{value}'"
            ))
        })
}

/// Reads the value of `--max-image-width`: a whole pixel width in `1..=16384`.
pub(crate) fn parse_max_image_width(value: &str) -> Result<u32> {
    value
        .parse::<u32>()
        .ok()
        .filter(|&px| (1..=16_384).contains(&px))
        .ok_or_else(|| {
            crate::opt_err_fmt(format_args!(
                "--max-image-width must be a whole number between 1 and 16384, not '{value}'"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn machine_diagnostics_reads_the_last_option_of_a_conversion() {
        let format = |list: &[&str]| machine_diagnostics(&args(list));
        assert_eq!(
            format(&["--diagnostics=json", "a.md"]),
            Some(DiagnosticFormat::Json)
        );
        assert_eq!(
            format(&["--diagnostics", "sarif"]),
            Some(DiagnosticFormat::Sarif)
        );
        assert_eq!(format(&["--diagnostics=json", "--diagnostics=human"]), None);
        assert_eq!(format(&["--", "--diagnostics=json"]), None);
        assert_eq!(format(&["lint", "--diagnostics=json"]), None);
        assert_eq!(format(&["a.md"]), None);
    }

    #[test]
    fn the_command_line_wins_over_the_variable_and_the_program_name() {
        let (mode, rest) = resolve_mode(
            &args(&["--compat=native", "a.md", "--compat", "pandoc-3.13", "-s"]),
            Some("native"),
            "weavon",
        )
        .unwrap();
        assert_eq!(mode, CompatMode::Pandoc3_14);
        assert_eq!(rest, args(&["a.md", "-s"]));
        let (mode, _) = resolve_mode(&[], Some("pandoc-3.13"), "weavon").unwrap();
        assert_eq!(mode, CompatMode::Pandoc3_14);
        let (mode, _) = resolve_mode(&[], Some(""), "pandoc").unwrap();
        assert_eq!(mode, CompatMode::Pandoc3_14);
        let (mode, _) = resolve_mode(&[], None, "weavon").unwrap();
        assert_eq!(mode, CompatMode::Native);
    }

    #[test]
    fn a_compat_option_after_the_separator_is_a_file() {
        let (mode, rest) = resolve_mode(&args(&["--", "--compat=native"]), None, "pandoc").unwrap();
        assert_eq!(mode, CompatMode::Pandoc3_14);
        assert_eq!(rest, args(&["--", "--compat=native"]));
    }

    #[test]
    fn bad_values_are_option_errors() {
        for list in [&["--compat=pandoc-3.12"][..], &["--compat"]] {
            let error = resolve_mode(&args(list), None, "weavon").unwrap_err();
            assert_eq!(error.exit_code(), 6, "{list:?}");
        }
        assert!(resolve_mode(&[], Some("x"), "weavon").is_err());
    }

    #[test]
    fn native_options_fill_the_settings() {
        let mut native = NativeSettings::default();
        let parsed = crate::opts::parse_with_native(
            &args(&[
                "--clean",
                "--diagnostics=sarif",
                "-j3",
                "--output-dir",
                "out",
                "--base-url=https://x.test/",
                "--resolve-citations=lockfile",
                "--citations-lockfile",
                "refs.lock.json",
                "--diagram-cache=.cache/diagrams",
                "--docx-live-fields",
                "--pdf-preset=report",
                "--pdf-standard=a-2u,ua-1",
                "--pdf-fallback=fragment",
                "--pdf-prepend=cover.pdf",
                "--pdf-append",
                "exhibit1.pdf",
                "--pdf-append=exhibit2.pdf",
                "--pdf-watermark=CONFIDENTIAL",
                "--pdf-bates=CASE-000001",
                "--pdf-check=pdfa-2u",
                "--filter-api=1.22",
            ]),
            native_options(),
        );
        for action in &parsed.native {
            apply(&mut native, action).unwrap();
        }
        assert!(native.clean);
        assert_eq!(native.diagnostics, Some(DiagnosticFormat::Sarif));
        assert_eq!(native.jobs, Some(3));
        assert_eq!(native.output_dir.as_deref(), Some("out"));
        assert_eq!(native.base_url.as_deref(), Some("https://x.test/"));
        assert_eq!(native.resolve_citations, ResolveCitationsMode::Lockfile);
        assert_eq!(native.citations_lockfile.as_deref(), Some("refs.lock.json"));
        assert_eq!(native.diagram_cache.as_deref(), Some(".cache/diagrams"));
        assert!(native.docx_live_fields);
        assert_eq!(native.pdf_preset.as_deref(), Some("report"));
        assert_eq!(native.pdf_standard.as_deref(), Some("a-2u,ua-1"));
        assert_eq!(native.pdf_fallback.as_deref(), Some("fragment"));
        assert_eq!(native.pdf_prepend, ["cover.pdf"]);
        assert_eq!(native.pdf_append, ["exhibit1.pdf", "exhibit2.pdf"]);
        assert_eq!(native.pdf_watermark.as_deref(), Some("CONFIDENTIAL"));
        assert_eq!(native.pdf_bates.as_deref(), Some("CASE-000001"));
        assert_eq!(
            native.pdf_check,
            Some(PdfCheckTarget::Single(
                weavon_pdf::ComplianceStandard::PdfA2u
            ))
        );
        assert_eq!(native.filter_api, Some(FilterApiVersion::V1_22));
        assert!(parsed.unknown.is_empty() && parsed.errors.is_empty());

        // Bare `--pdf-check` defaults to `all` and does not consume positional args.
        let bare =
            crate::opts::parse_with_native(&args(&["--pdf-check", "doc.md"]), native_options());
        assert_eq!(bare.positional, ["doc.md"]);
        let mut bare_native = NativeSettings::default();
        for action in &bare.native {
            apply(&mut bare_native, action).unwrap();
        }
        assert_eq!(
            bare_native.pdf_check,
            Some(PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::All))
        );

        for (name, val) in [
            ("resolve-citations", "always"),
            ("jobs", "0"),
            ("pdf-preset", "magazine"),
            ("pdf-standard", "invalid-std"),
            ("pdf-standard", "x-4"),
            ("pdf-standard", "a-1b"),
            ("pdf-standard", "a-4"),
            ("pdf-standard", "ua-2"),
            ("pdf-standard", "none,a-2u"),
            ("pdf-standard", "a-2u,"),
            ("pdf-fallback", "always"),
            ("pdf-bates", "NODIGITS"),
            ("pdf-watermark", "   "),
            ("pdf-check", "bogus"),
            ("filter-api", "1.20"),
            ("filter-api", "1.22.2.1"),
        ] {
            let bad = NativeAction {
                name,
                value: Some(val.to_owned()),
                at: 0,
            };
            assert!(apply(&mut native, &bad).is_err(), "{name}={val}");
        }
        let err = parse_pdf_standard("x-4").unwrap_err().to_string();
        assert!(err.contains("none, pdfa-2b, pdfa-2u, pdfua-1"), "{err}");
        let check_err = parse_pdf_check("bogus").unwrap_err().to_string();
        assert!(
            check_err.contains("pdfa-2u, pdfa-2b, pdfua-1 and all"),
            "{check_err}"
        );
        assert_eq!(parse_pdf_standard("none").unwrap(), "none");
        assert_eq!(parse_pdf_standard("pdfa-2b").unwrap(), "a-2b");
        assert_eq!(parse_pdf_standard("pdfa-2u").unwrap(), "a-2u");
        assert_eq!(parse_pdf_standard("pdfua-1").unwrap(), "ua-1");
        assert_eq!(parse_pdf_standard("a-2b").unwrap(), "a-2b");
        assert_eq!(parse_pdf_standard("a-2u").unwrap(), "a-2u");
        assert_eq!(parse_pdf_standard("ua-1").unwrap(), "ua-1");
    }

    #[test]
    fn password_options_set_the_pdf_password() {
        let password_after_two_passes = |list: &[&str]| {
            let parsed = crate::opts::parse_with_native(&args(list), native_options());
            let mut native = NativeSettings::default();
            for _ in 0..2 {
                for action in &parsed.native {
                    apply(&mut native, action)?;
                }
            }
            Ok::<_, weavon::Error>(native.password.map(|given| given.password))
        };
        let given = password_after_two_passes(&["--password=s3cret"]).unwrap();
        assert_eq!(given, Some(weavon::Password::new("s3cret")));
        let path = std::env::var("PATH").unwrap();
        let from_env = password_after_two_passes(&["--password-env", "PATH"]).unwrap();
        assert_eq!(from_env, Some(weavon::Password::new(path)));
        let both = password_after_two_passes(&["--password=a", "--password-env=PATH"]).unwrap_err();
        assert!(both.to_string().contains("not both"), "{both}");
        let missing =
            password_after_two_passes(&["--password-env=WEAVON_TEST_UNSET_PASSWORD"]).unwrap_err();
        assert!(
            missing.to_string().contains("WEAVON_TEST_UNSET_PASSWORD"),
            "{missing}"
        );
    }

    #[test]
    fn no_scan_and_no_debug_output_shows_the_password() {
        let secret = "my-secret-pw";
        let list = args(&["--password", "--compat=my-secret-pw", "--diagnostics=json"]);
        let (mode, rest, explicit) = resolve_mode_with_origin(&list, None, "weavon").unwrap();
        assert_eq!(
            (mode, rest, explicit),
            (CompatMode::Native, list.clone(), false)
        );
        assert_eq!(
            machine_diagnostics(&args(&["--password", "--diagnostics=json"])),
            None
        );
        let parsed =
            crate::opts::parse_with_native(&args(&["--password", secret]), native_options());
        let mut native = NativeSettings::default();
        for action in &parsed.native {
            apply(&mut native, action).unwrap();
        }
        let compat = crate::opts::parse(&args(&["--password", "--my-secret-pw"]));
        assert_eq!(compat.unknown, ["--password"]);
        for shown in [format!("{parsed:?}"), format!("{native:?}")] {
            assert!(shown.contains("[REDACTED]"), "{shown}");
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn loss_report_takes_an_optional_form_and_a_file() {
        let native_of = |list: &[&str]| {
            let parsed = crate::opts::parse_with_native(&args(list), native_options());
            assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
            let mut native = NativeSettings::default();
            for action in &parsed.native {
                apply(&mut native, action).unwrap();
            }
            (native, parsed.positional)
        };
        // Without `=`, the next word is an input, not the form.
        let (native, positional) = native_of(&["--loss-report", "json"]);
        assert_eq!(native.loss_report, Some(DiagnosticFormat::Human));
        assert_eq!(positional, ["json"]);
        let (native, _) = native_of(&["--loss-report=sarif"]);
        assert_eq!(native.loss_report, Some(DiagnosticFormat::Sarif));
        let (native, _) = native_of(&["--loss-report-file", "out/loss.json"]);
        assert_eq!(native.loss_report, Some(DiagnosticFormat::Json));
        assert_eq!(native.loss_report_file.as_deref(), Some("out/loss.json"));
        let (native, _) = native_of(&["--loss-report=human", "--loss-report-file=a.sarif"]);
        assert_eq!(native.loss_report, Some(DiagnosticFormat::Human));
        let parsed =
            crate::opts::parse_with_native(&args(&["--loss-report=xml"]), native_options());
        let mut native = NativeSettings::default();
        assert!(apply(&mut native, &parsed.native[0]).is_err());
    }

    #[test]
    fn compat_parsing_does_not_know_native_options() {
        let parsed = crate::opts::parse(&args(&[
            "--clean",
            "-j",
            "2",
            "--resolve-citations=update",
            "--diagram-cache=x",
            "--citations-lockfile=y",
            "--docx-live-fields",
            "--pdf-preset=article",
            "--pdf-standard=a-2u",
            "--pdf-fallback=fragment",
            "--loss-report=json",
            "--loss-report-file=x.json",
            "--depfile=out.d",
            "--pdf-prepend=cover.pdf",
            "--pdf-append=exhibit.pdf",
            "--pdf-watermark=DRAFT",
            "--pdf-bates=CASE-0001",
            "--pdf-check",
        ]));
        assert_eq!(
            parsed.unknown,
            [
                "--clean",
                "-j",
                "--resolve-citations",
                "--diagram-cache",
                "--citations-lockfile",
                "--docx-live-fields",
                "--pdf-preset",
                "--pdf-standard",
                "--pdf-fallback",
                "--loss-report",
                "--loss-report-file",
                "--depfile",
                "--pdf-prepend",
                "--pdf-append",
                "--pdf-watermark",
                "--pdf-bates",
                "--pdf-check",
            ]
        );
        assert!(parsed.native.is_empty());
    }

    #[test]
    fn depfile_takes_a_file_name_and_not_standard_output() {
        let apply_all = |list: &[&str]| {
            let mut native = NativeSettings::default();
            let parsed = crate::opts::parse_with_native(&args(list), native_options());
            parsed
                .native
                .iter()
                .try_for_each(|action| apply(&mut native, action))
                .map(|()| native.depfile.map(|depfile| depfile.path))
        };
        for list in [&["--depfile=out.d"][..], &["--depfile", "out.d"]] {
            assert_eq!(apply_all(list).unwrap().as_deref(), Some("out.d"));
        }
        for list in [
            &["--depfile="][..],
            &["--depfile", ""],
            &["--depfile=-"],
            &["--depfile", "-"],
        ] {
            assert_eq!(apply_all(list).unwrap_err().exit_code(), 6, "{list:?}");
        }
    }

    #[test]
    fn parse_pdf_check_keeps_a2b_and_ua1_distinct_from_all() {
        assert_eq!(
            parse_pdf_check("a-2b,ua-1").unwrap(),
            PdfCheckTarget::PdfA2bAndUa1
        );
        assert_eq!(
            parse_pdf_check("ua-1,pdfa-2b").unwrap(),
            PdfCheckTarget::PdfA2bAndUa1
        );
        assert_eq!(
            parse_pdf_check("a-2u,ua-1").unwrap(),
            PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::All)
        );
        assert_eq!(
            parse_pdf_check("a-2b").unwrap(),
            PdfCheckTarget::Single(weavon_pdf::ComplianceStandard::PdfA2b)
        );
    }
}
