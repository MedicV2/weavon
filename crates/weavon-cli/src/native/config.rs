//! `weavon.yaml` on the command line (ADR 34 item 5).
//!
//! The settings of the project file go first, the settings of a profile
//! replace them, and the command line replaces both. Compat mode never
//! reads a project file, and `--sandbox` turns it off.
//!
//! A found file applies its settings that need trust only when the trust
//! record of `weavon trust` holds it ([`super::trust`]). Else
//! [`Loaded::apply_trust`] keeps only its pure data
//! ([`weavon::config::DataConfig`]). `--config PATH` trusts a named file
//! for one run.

use std::sync::Arc;
use weavon::ast::slicing::SliceExt as _;

use weavon::config::{
    ConfigOrigin, ExtendedConfig, PdfFallback, ProjectFile, ResolvedConfig, discover_config,
    format_extended_config,
};
use weavon::{DiagnosticFormat, FormatId, Host, Result, WrapOption};

use crate::cli::metadata_value;
use crate::opts::{Opt, Parsed};
use crate::settings::{Filter, Settings, VarValue};

use super::NativeSettings;
use super::trust::{DataFolders, Refusal, TrustedScripts};

/// Why the program applies the settings of a project file that need trust,
/// or why it does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// A found file that its trust record does not cover. Only its pure
    /// data applies.
    Untrusted(Refusal),
    /// `--config PATH` names the file.
    NamedFile,
    /// The trust record holds the found file and each of its scripts with
    /// equal hashes.
    Record(Arc<TrustedScripts>),
}

impl Trust {
    /// Returns `true` when all settings of the file apply.
    pub fn is_trusted(&self) -> bool {
        !matches!(self, Trust::Untrusted(_))
    }
}

/// A project file with its bytes from the one read, its settings and its
/// trust.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The path and the bytes that the settings come from.
    pub file: ProjectFile,
    /// The settings of the file and of the selected profile.
    pub config: ExtendedConfig,
    /// Why the settings that need trust apply, or that they do not.
    pub trust: Trust,
}

/// The settings of a project file that apply.
#[derive(Debug, Clone)]
pub struct Applied {
    /// The name of the file for a message, for example `weavon.yaml`.
    pub name: String,
    /// The path of the file.
    pub path: String,
    /// All settings of a trusted file, or only the pure data of a file
    /// without trust.
    pub config: ExtendedConfig,
    /// The keys that need trust and were skipped.
    pub skipped: Vec<&'static str>,
    /// Why the keys were skipped.
    pub refusal: Option<Refusal>,
    /// The checked Lua scripts of a file that the trust record holds.
    pub scripts: Option<Arc<TrustedScripts>>,
    /// The folder of a trusted file, which becomes the include root when
    /// the command line gives none.
    pub include_root: Option<String>,
}

impl Loaded {
    /// Returns the name of the file for a message, for example
    /// `weavon.yaml`.
    pub fn name(&self) -> &str {
        self.file
            .path
            .rsplit(std::path::is_separator)
            .next()
            .unwrap_or("weavon.yaml")
    }

    /// Returns the settings that apply. A file that its trust record does
    /// not cover keeps only its pure data, with a warning for each skipped
    /// key.
    pub fn apply_trust(self) -> Applied {
        let name = self.name().to_owned();
        let include_root = Some(parent_folder(&self.file.path));
        let path = self.file.path;
        let refusal = match self.trust {
            Trust::NamedFile => {
                return Applied {
                    name,
                    path,
                    config: self.config,
                    skipped: Vec::new(),
                    refusal: None,
                    scripts: None,
                    include_root,
                };
            }
            Trust::Record(scripts) => {
                return Applied {
                    name,
                    path,
                    config: self.config,
                    skipped: Vec::new(),
                    refusal: None,
                    scripts: Some(scripts),
                    include_root,
                };
            }
            Trust::Untrusted(refusal) => refusal,
        };
        let (data, trusted) = self.config.split();
        let skipped = trusted.skipped_keys();
        if !skipped.is_empty() {
            if let Refusal::Changed(what) = &refusal {
                warn(&weavon::ast::join_text!(name, ": ", what));
            }
            for key in &skipped {
                warn(&weavon::ast::join_text!(
                    name,
                    ": '",
                    key,
                    "' needs trust and was skipped"
                ));
            }
            warn(&weavon::ast::join_text!(
                name,
                ": run 'weavon trust' to trust the file and its scripts"
            ));
        }
        Applied {
            name,
            path,
            config: data.into_config(),
            skipped,
            refusal: Some(refusal),
            scripts: None,
            include_root: None,
        }
    }
}

pub(crate) struct ConfigTo {
    format: String,
    from_profile: bool,
    untrusted: Option<Untrusted>,
}

struct Untrusted {
    name: String,
    hinted: bool,
}

impl ConfigTo {
    pub(crate) fn of(applied: &Applied) -> Option<ConfigTo> {
        let format = applied.config.base.to.clone()?;
        let from_profile = matches!(
            applied.config.base.origins.get("to"),
            Some(ConfigOrigin::Profile { .. })
        );
        let untrusted = applied.refusal.as_ref().map(|_| Untrusted {
            name: applied.name.clone(),
            hinted: !applied.skipped.is_empty(),
        });
        Some(ConfigTo {
            format,
            from_profile,
            untrusted,
        })
    }

    pub(crate) fn resolve(self, output_format: Option<&str>) -> Option<String> {
        let name =
            weavon::formats::format_spec_with_mode(&self.format, weavon::CompatMode::Native).name;
        match (output_format, self.untrusted) {
            (None, _) => Some(self.format),
            (Some(_), _) if !self.from_profile => None,
            (Some(out), Some(file)) if out == FormatId::Pdf && name != out => {
                warn(&weavon::ast::join_text!(
                    file.name,
                    ": 'to' needs trust and was skipped"
                ));
                if !file.hinted {
                    warn(&weavon::ast::join_text!(
                        file.name,
                        ": run 'weavon trust' to trust the file and its scripts"
                    ));
                }
                None
            }
            (Some(_), _) => Some(self.format),
        }
    }
}

/// Finds and reads the project file for the inputs.
///
/// `--config PATH` names the file. Else the search starts in the folder of
/// the first input file, or in the working folder for standard input.
/// `--no-config` and `--sandbox` turn the file off. The trust record of a
/// found file decides if its settings that need trust apply. `data_dir` is
/// the user data folder of the run, where the converter also looks for a
/// script.
///
/// [`Loaded::apply_trust`] removes the settings that need trust from a
/// file that is not trusted.
///
/// # Errors
///
/// A project file that cannot be read gives [`weavon::Error::Option`]. So does
/// `--profile` with no project file.
pub fn load(
    native: &NativeSettings,
    sandbox: bool,
    inputs: &[String],
    data_dir: Option<&str>,
    host: &mut dyn Host,
) -> Result<Option<Loaded>> {
    if native.no_config || sandbox {
        return Ok(None);
    }
    if let Some(path) = &native.config {
        let (file, config) = read(path, native.profile.as_deref(), host)?;
        return Ok(Some(Loaded {
            file,
            config,
            trust: Trust::NamedFile,
        }));
    }
    let start = inputs
        .iter()
        .find(|input| {
            *input != "-" && !input.contains(['*', '?']) && !crate::convert::is_http_url(input)
        })
        .map_or_else(
            || ".".to_owned(),
            |input| {
                if host
                    .path_kind(input, true)
                    .is_ok_and(|kind| matches!(kind, weavon::PathKind::Directory))
                {
                    input.clone()
                } else {
                    parent_folder(input)
                }
            },
        );
    let Some(path) = discover(&start, host) else {
        if let Some(profile) = &native.profile {
            return Err(crate::opt_err_fmt(format_args!(
                "--profile {profile} needs a weavon.yaml file, and none was found from '{start}' up to the folder with .git."
            )));
        }
        return Ok(None);
    };
    let (file, config) = read(&path, native.profile.as_deref(), host)?;
    let folders = DataFolders {
        user: data_dir.map_or_else(crate::default_user_data_dir, str::to_owned),
        extra: crate::pandoc_data_dirs(),
    };
    let trust = match super::trust::check(&file, &config, &folders, host) {
        Ok(scripts) => Trust::Record(scripts),
        Err(refusal) => Trust::Untrusted(refusal),
    };
    Ok(Some(Loaded {
        file,
        config,
        trust,
    }))
}

pub(crate) enum ProjectConfig {
    Find,
    Loaded(Option<Box<Loaded>>),
}

pub(crate) fn select(
    project: ProjectConfig,
    native: &NativeSettings,
    parsed: &Parsed,
    host: &mut dyn Host,
) -> Result<Option<Applied>> {
    let loaded = match project {
        ProjectConfig::Find => {
            let data_dir = parsed
                .actions
                .iter()
                .rfind(|action| action.opt == Opt::DataDir)
                .and_then(|action| action.value.as_deref());
            let sandbox = crate::sandbox_requested(parsed);
            load(native, sandbox, &parsed.positional, data_dir, host)?
        }
        ProjectConfig::Loaded(loaded) => loaded.map(|loaded| *loaded),
    };
    let Some(loaded) = loaded else {
        return Ok(None);
    };
    if native.config.is_none()
        && native.profile.is_none()
        && !native.print_config
        && loaded.config.base.is_multi_target()
    {
        return Ok(None);
    }
    Ok(Some(loaded.apply_trust()))
}

fn read(
    path: &str,
    profile: Option<&str>,
    host: &mut dyn Host,
) -> Result<(ProjectFile, ExtendedConfig)> {
    let file = ProjectFile::read(path, host)?;
    let mut config = file.parse(profile, host)?;
    if let Some(raw) = &config.pdf_preset {
        config.pdf_preset = Some(super::parse_pdf_preset(raw)?);
    }
    if let Some(raw) = &config.pdf_standard {
        config.pdf_standard = Some(super::parse_pdf_standard(raw)?);
    }
    for warning in &config.base.unknown_key_warnings {
        warn(warning);
    }
    Ok((file, config))
}

/// Returns the folder of a path, for example `docs` for
/// `docs/weavon.yaml`, `.` for `weavon.yaml` and, on Windows, `C:\` for
/// `C:\weavon.yaml`.
pub fn parent_folder(path: &str) -> String {
    match path.rfind(std::path::is_separator) {
        Some(end) if end == 0 || path.at(..end).ends_with(':') => path.at(..end + 1).to_owned(),
        Some(end) => path.at(..end).to_owned(),
        None => ".".to_owned(),
    }
}

pub(crate) fn discover(start: &str, host: &mut dyn Host) -> Option<String> {
    let found = discover_config(start, host);
    for path in &found.skipped {
        warn(&weavon::ast::join_text!(
            path,
            " is not a regular file, so Weavon skipped it"
        ));
    }
    found.path
}

pub(crate) fn warn(text: &str) {
    let _ = crate::stderr::text(&weavon::ast::join_text!("[WARNING] ", text, "\n"));
}

/// Applies the values of a project file to the settings. A style sheet
/// path of `css` goes into the output as a path from the working folder
/// `cwd`.
pub fn apply(extended: &ExtendedConfig, settings: &mut Settings, cwd: Option<&str>) {
    let config = &extended.base;
    let set = |target: &mut Option<String>, value: &Option<String>| {
        if value.is_some() {
            target.clone_from(value);
        }
    };
    set(&mut settings.from, &config.from);
    set(&mut settings.to, &config.to);
    set(&mut settings.output_file, &config.output_file);
    set(&mut settings.csl, &config.csl);
    set(&mut settings.reference_doc, &config.reference_doc);
    set(&mut settings.template, &config.template);
    if let Some(standalone) = config.standalone {
        settings.standalone = standalone;
    }
    if let Some(toc) = config.toc {
        settings.toc = toc;
    }
    if let Some(number_sections) = config.number_sections {
        settings.number_sections = number_sections;
    }
    set(
        &mut settings.pdf_engine,
        &config
            .pdf_engine
            .as_ref()
            .map(|engine| engine.as_str().to_owned()),
    );
    settings
        .include_in_header
        .extend(config.include_in_header.iter().cloned());
    settings
        .syntax_definitions
        .extend(config.syntax_definitions.iter().cloned());
    for css in &config.css {
        if css.contains('{') {
            warn(
                "'css' with inline CSS applies only to 'weavon build', so this conversion skips it",
            );
            continue;
        }
        let path = std::path::Path::new(css);
        settings.css.push(match cwd {
            Some(cwd) if path.is_absolute() => {
                crate::subcommands::output_record::relative_from(std::path::Path::new(cwd), path)
            }
            _ => css.clone(),
        });
    }
    if let Some(columns) = config.columns {
        settings.columns = i64::try_from(columns).unwrap_or(i64::MAX);
    }
    if let Some(wrap) = config.wrap.as_deref().and_then(parse_wrap) {
        settings.wrap = wrap;
    }
    settings
        .bibliography
        .extend(config.bibliography.iter().cloned());
    settings
        .filters
        .extend(config.filters.iter().cloned().map(Filter::Json));
    settings
        .filters
        .extend(config.lua_filters.iter().cloned().map(Filter::Lua));
    for (key, value) in &config.metadata {
        settings
            .metadata
            .push((key.clone(), metadata_value(Some(value))));
    }
    for (key, value) in &config.variables {
        settings
            .variables
            .push((key.clone(), VarValue::Text(value.clone())));
    }
    let native = &mut settings.native;
    native.clean |= config.clean.unwrap_or(false);
    native.main_content |= config.main_content.unwrap_or(false);
    native.keep_going |= config.keep_going.unwrap_or(false);
    native.emit_llms_txt |= config.emit_llms_txt.unwrap_or(false);
    native.optimize_assets |= config.optimize_assets.unwrap_or(false);
    if let Some(max_w) = config.max_image_width {
        native.max_image_width = Some(max_w);
    }
    set(&mut native.base_url, &config.base_url);
    set(&mut native.output_dir, &config.output_dir);
    if let Some(jobs) = config.jobs.filter(|jobs| *jobs > 0) {
        native.jobs = Some(jobs);
    }
    if let Some(format) = config
        .diagnostics
        .as_deref()
        .and_then(DiagnosticFormat::parse)
    {
        native.diagnostics = Some(format);
    }
    if let Some(api) = config
        .filter_api
        .as_deref()
        .and_then(super::FilterApiVersion::parse)
    {
        native.filter_api = Some(api);
    }
    native.docx_live_fields |= extended.docx_live_fields.unwrap_or(false);
    set(&mut native.pdf_preset, &extended.pdf_preset);
    set(&mut native.pdf_standard, &extended.pdf_standard);
    if let Some(fallback) = extended.pdf_fallback {
        native.pdf_fallback = Some(fallback.as_str().to_owned());
    }
}

fn parse_wrap(value: &str) -> Option<WrapOption> {
    weavon::ast::match_name! { value,
        "auto" => Some(WrapOption::WrapAuto),
        "none" => Some(WrapOption::WrapNone),
        "preserve" => Some(WrapOption::WrapPreserve),
        _ => None,
    }
}

/// Returns the text of `--print-config`: the project settings with the
/// values of the command line and the origin of each value.
pub fn print(config: Option<ExtendedConfig>, parsed: &Parsed, settings: &Settings) -> String {
    let mut extended = config.unwrap_or_default();
    let config = &mut extended.base;
    let typed: Vec<Opt> = parsed.actions.iter().map(|action| action.opt).collect();
    let native: Vec<&str> = parsed.native.iter().map(|action| action.name).collect();
    let mut cli = |key: &str| {
        config.origins.insert(key.to_owned(), ConfigOrigin::Cli);
    };
    let mut changed = Vec::new();
    let pandoc_keys = [
        (Opt::From, "from"),
        (Opt::To, "to"),
        (Opt::Output, "output-file"),
        (Opt::Standalone, "standalone"),
        (Opt::Columns, "columns"),
        (Opt::Wrap, "wrap"),
        (Opt::Csl, "csl"),
        (Opt::ReferenceDoc, "reference-doc"),
        (Opt::Toc, "toc"),
        (Opt::NumberSections, "number-sections"),
        (Opt::PdfEngine, "pdf-engine"),
        (Opt::IncludeInHeader, "include-in-header"),
        (Opt::SyntaxDefinition, "syntax-definitions"),
    ];
    for (opt, key) in pandoc_keys {
        if typed.contains(&opt) {
            changed.push(key);
        }
    }
    for key in [
        "clean",
        "main-content",
        "base-url",
        "diagnostics",
        "filter-api",
        "output-dir",
        "jobs",
        "keep-going",
        "emit-llms-txt",
        "optimize-assets",
        "max-image-width",
    ] {
        if native.contains(&key) {
            changed.push(key);
        }
    }
    for key in &changed {
        cli(key);
    }
    let native_opts = native;
    let native = &settings.native;
    if native_opts.contains(&"docx-live-fields") {
        extended.docx_live_fields = Some(true);
    }
    if native_opts.contains(&"pdf-preset") {
        extended.pdf_preset.clone_from(&native.pdf_preset);
    }
    if native_opts.contains(&"pdf-standard") {
        extended.pdf_standard.clone_from(&native.pdf_standard);
    }
    if native_opts.contains(&"pdf-fallback") {
        extended.pdf_fallback = native.pdf_fallback.as_deref().and_then(PdfFallback::parse);
    }
    for key in [
        "docx-live-fields",
        "pdf-preset",
        "pdf-standard",
        "pdf-fallback",
    ] {
        if native_opts.contains(&key) {
            config.origins.insert(key.to_owned(), ConfigOrigin::Cli);
        }
    }
    config.from.clone_from(&settings.from);
    config.to.clone_from(&settings.to);
    config.output_file.clone_from(&settings.output_file);
    config.csl.clone_from(&settings.csl);
    config.reference_doc.clone_from(&settings.reference_doc);
    config.base_url.clone_from(&native.base_url);
    config.output_dir.clone_from(&native.output_dir);
    if changed.contains(&"standalone") || config.standalone.is_some() {
        config.standalone = Some(settings.standalone);
    }
    if changed.contains(&"toc") || config.toc.is_some() {
        config.toc = Some(settings.toc);
    }
    if changed.contains(&"number-sections") || config.number_sections.is_some() {
        config.number_sections = Some(settings.number_sections);
    }
    config.pdf_engine.clone_from(&settings.pdf_engine);
    config
        .include_in_header
        .clone_from(&settings.include_in_header);
    config.syntax_definitions = settings.syntax_definitions.iter().cloned().collect();
    if changed.contains(&"columns") {
        config.columns = usize::try_from(settings.columns).ok();
    }
    if changed.contains(&"wrap") {
        config.wrap = Some(
            match settings.wrap {
                WrapOption::WrapAuto => "auto",
                WrapOption::WrapNone => "none",
                WrapOption::WrapPreserve => "preserve",
            }
            .to_owned(),
        );
    }
    let flag = |value: bool, old: Option<bool>| (value || old.is_some()).then_some(value);
    config.clean = flag(native.clean, config.clean);
    config.main_content = flag(native.main_content, config.main_content);
    config.keep_going = flag(native.keep_going, config.keep_going);
    config.emit_llms_txt = flag(native.emit_llms_txt, config.emit_llms_txt);
    config.optimize_assets = flag(native.optimize_assets, config.optimize_assets);
    config.max_image_width = native.max_image_width;
    config.jobs = native.jobs;
    config.diagnostics = native.diagnostics.map(|format| {
        match format {
            DiagnosticFormat::Human => "human",
            DiagnosticFormat::Json => "json",
            DiagnosticFormat::Sarif => "sarif",
        }
        .to_owned()
    });
    config.filter_api = native.filter_api.map(|api| api.as_str().to_owned());
    config.compat = Some(native.mode.as_str().to_owned());
    config.origins.insert(
        "compat".to_owned(),
        if native.compat_explicit {
            ConfigOrigin::Cli
        } else {
            ConfigOrigin::BuiltIn
        },
    );
    shorten_config_paths(config);
    format_extended_config(&extended)
}

/// Shortens config file paths in `config` relative to the current working
/// directory when they reside inside it, keeping `--print-config` readable.
fn shorten_config_paths(config: &mut ResolvedConfig) {
    let cwd = std::env::current_dir().ok();
    let canonical_cwd = cwd.as_deref().and_then(|d| std::fs::canonicalize(d).ok());
    let shorten = |raw: &str| -> String {
        let path = std::path::Path::new(raw);
        for base in [cwd.as_deref(), canonical_cwd.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Ok(rel) = path.strip_prefix(base) {
                let s = rel.to_string_lossy();
                if !s.is_empty() {
                    return s.into_owned();
                }
            }
        }
        raw.to_owned()
    };
    if let Some(path) = &mut config.config_path {
        *path = shorten(path);
    }
    for origin in config.origins.values_mut() {
        match origin {
            ConfigOrigin::ProjectFile(file) => *file = shorten(file),
            ConfigOrigin::Profile { file, .. } => *file = shorten(file),
            ConfigOrigin::BuiltIn | ConfigOrigin::Cli => {}
        }
    }
}
