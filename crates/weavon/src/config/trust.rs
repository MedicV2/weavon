use std::collections::BTreeMap;

use weavon_core::CompatMode;

use crate::lint::RuleLevel;

use super::{
    ConfigOrigin, EMBEDDED_PDF_ENGINE, ExtendedConfig, ResolvedConfig, TargetConfig,
    enables_charts, strip_charts,
};

/// The metadata keys that a project file can set without trust. Each
/// default template puts a plain value of these keys in as escaped text.
pub const DATA_METADATA_KEYS: [&str; 6] =
    ["lang", "title", "author", "date", "subtitle", "keywords"];

/// Returns `true` when each default template escapes the value of a key of
/// [`DATA_METADATA_KEYS`]. The ConTeXt writer puts the value of `lang` into
/// the template with no escape, so `lang` must be a language tag such as
/// `en-GB`. The HTML templates put `keywords` into an attribute with no
/// escape of `"`, so `keywords` must not hold `"`. Each other value must be
/// plain text.
pub fn is_plain_metadata(key: &str, value: &str) -> bool {
    match key {
        "lang" => is_language_tag(value),
        "keywords" => has_no_control_character(value) && !value.contains('"'),
        _ => has_no_control_character(value),
    }
}

fn has_no_control_character(value: &str) -> bool {
    !value.chars().any(char::is_control)
}

fn is_language_tag(value: &str) -> bool {
    value.len() <= 35
        && value.split('-').all(|part| {
            (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// A format of `from`, `to` or `reader` and `writer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatValue {
    /// A built-in format with its extension changes, for example
    /// `markdown+smart`.
    BuiltIn(String),
    /// A custom Lua reader or writer, for example `custom.lua`. The
    /// program runs the script.
    Script(String),
}

impl FormatValue {
    /// Reads a format specification. A name that ends with `.lua` is a
    /// script, as [`crate::formats::is_lua_script`] decides for the
    /// command line.
    pub fn parse(spec: &str) -> FormatValue {
        let name = crate::formats::format_spec_with_mode(spec, CompatMode::Native).name;
        if crate::formats::is_lua_script(&name) {
            FormatValue::Script(spec.to_owned())
        } else {
            FormatValue::BuiltIn(spec.to_owned())
        }
    }

    /// Returns the specification as the file gives it.
    pub fn as_str(&self) -> &str {
        match self {
            FormatValue::BuiltIn(spec) | FormatValue::Script(spec) => spec,
        }
    }
}

/// A `pdf-engine` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfEngine {
    /// The built-in engine, `embedded`. It runs no program.
    Embedded,
    /// A program, for example `lualatex` or a path.
    Program(String),
}

impl PdfEngine {
    /// Reads a `pdf-engine` value. Each value other than `embedded` names a
    /// program.
    pub fn parse(value: &str) -> PdfEngine {
        if value == EMBEDDED_PDF_ENGINE {
            PdfEngine::Embedded
        } else {
            PdfEngine::Program(value.to_owned())
        }
    }

    /// Returns the value as the file gives it.
    pub fn as_str(&self) -> &str {
        match self {
            PdfEngine::Embedded => EMBEDDED_PDF_ENGINE,
            PdfEngine::Program(program) => program,
        }
    }
}

/// A `pdf-fallback` value. It tells the embedded PDF engine what to do with
/// raw LaTeX that it cannot typeset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfFallback {
    /// Skip the raw LaTeX with a warning.
    Off,
    /// Stop with an error that names an external engine.
    Document,
    /// Compile the raw LaTeX with an external LaTeX engine. This value
    /// runs a program.
    Fragment,
}

impl PdfFallback {
    /// Reads a `pdf-fallback` value, without regard to case.
    pub fn parse(value: &str) -> Option<PdfFallback> {
        weavon_ast::match_name! { value.trim().to_ascii_lowercase().as_str(),
            "off" => Some(PdfFallback::Off),
            "document" => Some(PdfFallback::Document),
            "fragment" => Some(PdfFallback::Fragment),
            _ => None,
        }
    }

    /// Returns the value in lowercase.
    pub fn as_str(self) -> &'static str {
        match self {
            PdfFallback::Off => "off",
            PdfFallback::Document => "document",
            PdfFallback::Fragment => "fragment",
        }
    }
}

impl ExtendedConfig {
    /// Divides the settings into pure data and the values that need trust.
    ///
    /// `from` goes to both groups when it turns on `x_charts`. The data
    /// group gets the format without this extension. A metadata value, the
    /// book `title` and the book `author` are data only when the value is
    /// plain (see [`is_plain_metadata`]).
    pub fn split(self) -> (DataConfig, TrustedConfig) {
        let ExtendedConfig {
            base,
            pdf_preset,
            pdf_standard,
            pdf_fallback,
            docx_live_fields,
            lint_rules,
        } = self;
        let ResolvedConfig {
            from,
            to,
            standalone,
            output_file,
            output_dir,
            title,
            author,
            chapters,
            targets,
            search,
            citeproc,
            toc,
            number_sections,
            pdf_engine,
            include_in_header,
            css,
            template,
            syntax_definitions,
            columns,
            wrap,
            clean,
            main_content,
            base_url,
            diagnostics,
            filter_api,
            compat,
            jobs,
            keep_going,
            emit_llms_txt,
            optimize_assets,
            max_image_width,
            csl,
            reference_doc,
            bibliography,
            filters,
            lua_filters,
            metadata,
            variables,
            origins,
            config_path,
            available_profiles,
            unknown_key_warnings,
        } = base;
        let (data_from, trusted_from) = match from.as_deref().map(FormatValue::parse) {
            Some(FormatValue::BuiltIn(spec)) if enables_charts(&spec) => (
                Some(BuiltInFormat(strip_charts(&spec))),
                Some(FormatValue::BuiltIn(spec)),
            ),
            Some(FormatValue::BuiltIn(spec)) => (Some(BuiltInFormat(spec)), None),
            Some(script @ FormatValue::Script(_)) => (None, Some(script)),
            None => (None, None),
        };
        let (data_to, writer_script) = match to.as_deref().map(FormatValue::parse) {
            Some(FormatValue::BuiltIn(spec)) => (Some(BuiltInFormat(spec)), None),
            Some(FormatValue::Script(path)) => (None, Some(path)),
            None => (None, None),
        };
        let (embedded_pdf_engine, pdf_program) = match pdf_engine.as_deref().map(PdfEngine::parse) {
            Some(PdfEngine::Embedded) => (true, None),
            Some(PdfEngine::Program(program)) => (false, Some(program)),
            None => (false, None),
        };
        let (data_fallback, pdf_fallback_fragment) = match pdf_fallback {
            Some(PdfFallback::Off) => (Some(EmbeddedFallback::Off), false),
            Some(PdfFallback::Document) => (Some(EmbeddedFallback::Document), false),
            Some(PdfFallback::Fragment) => (None, true),
            None => (None, false),
        };
        let (data_targets, trusted_targets) = targets
            .into_iter()
            .map(|target| {
                let TargetConfig {
                    format,
                    output_file,
                    preset,
                    standard,
                    css,
                    search,
                    template,
                    reference_doc,
                    toc,
                    number_sections,
                    syntax_definitions,
                } = target;
                (
                    DataTarget {
                        format,
                        preset,
                        standard,
                        search,
                        toc,
                        number_sections,
                    },
                    TrustedTarget {
                        output_file,
                        css,
                        template,
                        reference_doc,
                        syntax_definitions,
                    },
                )
            })
            .unzip();
        let lua_filters_in_filters =
            origins.contains_key("filters") && !origins.contains_key("lua-filters");
        let (data_metadata, metadata) = metadata.into_iter().partition(|(key, value)| {
            DATA_METADATA_KEYS.contains(&key.as_str()) && is_plain_metadata(key, value)
        });
        let (data_title, title) = match title {
            Some(title) if has_no_control_character(&title) => (Some(title), None),
            title => (None, title),
        };
        let (data_author, author) = if author.iter().all(|name| has_no_control_character(name)) {
            (author, Vec::new())
        } else {
            (Vec::new(), author)
        };
        let data = DataConfig {
            from: data_from,
            to: data_to,
            standalone,
            title: data_title,
            author: data_author,
            chapters,
            targets: data_targets,
            search,
            citeproc,
            toc,
            number_sections,
            embedded_pdf_engine,
            pdf_preset,
            pdf_standard,
            pdf_fallback: data_fallback,
            docx_live_fields,
            lint_rules,
            columns,
            wrap,
            diagnostics,
            filter_api,
            compat,
            jobs,
            keep_going,
            metadata: data_metadata,
            origins,
            config_path,
            available_profiles,
            unknown_key_warnings,
        };
        let trusted = TrustedConfig {
            from: trusted_from,
            writer_script,
            pdf_program,
            pdf_fallback_fragment,
            output_file,
            output_dir,
            title,
            author,
            include_in_header,
            css,
            template,
            syntax_definitions,
            clean,
            main_content,
            base_url,
            emit_llms_txt,
            optimize_assets,
            max_image_width,
            csl,
            reference_doc,
            bibliography,
            filters,
            lua_filters,
            lua_filters_in_filters,
            metadata,
            variables,
            targets: trusted_targets,
        };
        (data, trusted)
    }
}

/// A built-in format with its extension changes, for example
/// `markdown+smart`. Only [`FormatValue::parse`] makes one, so the value
/// never names a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltInFormat(String);

impl BuiltInFormat {
    /// Returns the format specification.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A `pdf-fallback` value that runs no program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddedFallback {
    /// Skip the raw LaTeX with a warning.
    Off,
    /// Stop with an error that names an external engine.
    Document,
}

impl From<EmbeddedFallback> for PdfFallback {
    fn from(value: EmbeddedFallback) -> PdfFallback {
        match value {
            EmbeddedFallback::Off => PdfFallback::Off,
            EmbeddedFallback::Document => PdfFallback::Document,
        }
    }
}

/// The settings of a project file that are pure data. A value of this type
/// cannot run code, read or write a file outside the folder of the project
/// file, or put active content or a link into the output. A project file
/// that the user did not trust gives only these settings.
///
/// `chapters` are paths, and `weavon build` refuses each chapter that
/// resolves outside the folder of the project file, links included. In
/// `weavon build`, the `x_include` extension of `from` reads only files in
/// that folder. In a single conversion, the include root stays the folder
/// of the document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataConfig {
    /// The input format, without `x_charts`.
    pub from: Option<BuiltInFormat>,
    /// The output format.
    pub to: Option<BuiltInFormat>,
    /// Standalone output (`standalone`).
    pub standalone: Option<bool>,
    /// The book title (`title`), as plain text.
    pub title: Option<String>,
    /// The book authors (`author`), as plain text.
    pub author: Vec<String>,
    /// The chapter files of a book (`chapters`).
    pub chapters: Vec<String>,
    /// The output targets of a book (`targets`).
    pub targets: Vec<DataTarget>,
    /// The book search index (`search`).
    pub search: Option<bool>,
    /// Citation processing (`citeproc`).
    pub citeproc: Option<bool>,
    /// A table of contents (`toc`).
    pub toc: Option<bool>,
    /// Numbered sections (`number-sections`).
    pub number_sections: Option<bool>,
    /// `pdf-engine: embedded`.
    pub embedded_pdf_engine: bool,
    /// The embedded PDF layout preset (`pdf-preset`).
    pub pdf_preset: Option<String>,
    /// The embedded PDF standards (`pdf-standard`).
    pub pdf_standard: Option<String>,
    /// What the embedded PDF engine does with raw LaTeX (`pdf-fallback`).
    pub pdf_fallback: Option<EmbeddedFallback>,
    /// Live DOCX fields (`docx-live-fields`).
    pub docx_live_fields: Option<bool>,
    /// The levels of the lint rules (`lint.rules`).
    pub lint_rules: Vec<(String, RuleLevel)>,
    /// The line width (`columns`).
    pub columns: Option<usize>,
    /// The line wrapping (`wrap`).
    pub wrap: Option<String>,
    /// The diagnostics form (`diagnostics`).
    pub diagnostics: Option<String>,
    /// The JSON filter API version (`filter-api`).
    pub filter_api: Option<String>,
    /// The conversion mode, which only `--print-config` sets.
    pub compat: Option<String>,
    /// The number of batch workers (`jobs`). A batch uses at most one
    /// worker for each input.
    pub jobs: Option<usize>,
    /// A batch continues after a failed file (`keep-going`).
    pub keep_going: Option<bool>,
    /// The plain metadata values of [`DATA_METADATA_KEYS`] (`metadata`).
    pub metadata: BTreeMap<String, String>,
    /// The origin of each setting, by key.
    pub origins: BTreeMap<String, ConfigOrigin>,
    /// The project file.
    pub config_path: Option<String>,
    /// The profile names of the project file.
    pub available_profiles: Vec<String>,
    /// A warning for each unknown key.
    pub unknown_key_warnings: Vec<String>,
}

impl DataConfig {
    /// Returns the settings with no value that needs trust.
    pub fn into_config(self) -> ExtendedConfig {
        let DataConfig {
            from,
            to,
            standalone,
            title,
            author,
            chapters,
            targets,
            search,
            citeproc,
            toc,
            number_sections,
            embedded_pdf_engine,
            pdf_preset,
            pdf_standard,
            pdf_fallback,
            docx_live_fields,
            lint_rules,
            columns,
            wrap,
            diagnostics,
            filter_api,
            compat,
            jobs,
            keep_going,
            metadata,
            origins,
            config_path,
            available_profiles,
            unknown_key_warnings,
        } = self;
        let base = ResolvedConfig {
            from: from.map(|format| format.0),
            to: to.map(|format| format.0),
            standalone,
            output_file: None,
            output_dir: None,
            title,
            author,
            chapters,
            targets: targets
                .into_iter()
                .map(|target| TargetConfig {
                    format: target.format,
                    preset: target.preset,
                    standard: target.standard,
                    search: target.search,
                    toc: target.toc,
                    number_sections: target.number_sections,
                    output_file: None,
                    css: Vec::new(),
                    template: None,
                    reference_doc: None,
                    syntax_definitions: Vec::new(),
                })
                .collect(),
            search,
            citeproc,
            toc,
            number_sections,
            pdf_engine: embedded_pdf_engine.then(|| EMBEDDED_PDF_ENGINE.to_owned()),
            include_in_header: Vec::new(),
            css: Vec::new(),
            template: None,
            syntax_definitions: Vec::new(),
            columns,
            wrap,
            clean: None,
            main_content: None,
            base_url: None,
            diagnostics,
            filter_api,
            compat,
            jobs,
            keep_going,
            emit_llms_txt: None,
            optimize_assets: None,
            max_image_width: None,
            csl: None,
            reference_doc: None,
            bibliography: Vec::new(),
            filters: Vec::new(),
            lua_filters: Vec::new(),
            metadata,
            variables: BTreeMap::new(),
            origins,
            config_path,
            available_profiles,
            unknown_key_warnings,
        };
        ExtendedConfig {
            base,
            pdf_preset,
            pdf_standard,
            pdf_fallback: pdf_fallback.map(PdfFallback::from),
            docx_live_fields,
            lint_rules,
        }
    }
}

/// The data settings of one book target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataTarget {
    /// The output format. `weavon build` knows a fixed list of formats.
    pub format: String,
    /// The embedded PDF layout preset.
    pub preset: Option<String>,
    /// The embedded PDF standards.
    pub standard: Option<String>,
    /// The search index of an HTML target.
    pub search: Option<bool>,
    /// A table of contents.
    pub toc: Option<bool>,
    /// Numbered sections.
    pub number_sections: Option<bool>,
}

/// The settings of a project file that need trust. They run code, read or
/// write a file, put active content or links into the output, or replace
/// or remove text of the document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrustedConfig {
    /// `from` when it names a Lua reader or turns on `x_charts`.
    pub from: Option<FormatValue>,
    /// `to` when it names a Lua writer.
    pub writer_script: Option<String>,
    /// `pdf-engine` when it names a program.
    pub pdf_program: Option<String>,
    /// `pdf-fallback: fragment`, which runs an external LaTeX engine.
    pub pdf_fallback_fragment: bool,
    /// The output file (`output-file`).
    pub output_file: Option<String>,
    /// The output folder (`output-dir`).
    pub output_dir: Option<String>,
    /// The book title (`title`) when it is not plain text.
    pub title: Option<String>,
    /// The book authors (`author`) when one is not plain text.
    pub author: Vec<String>,
    /// The files for the document head (`include-in-header`).
    pub include_in_header: Vec<String>,
    /// The style sheets (`css`).
    pub css: Vec<String>,
    /// The template (`template`).
    pub template: Option<String>,
    /// The syntax definition files (`syntax-definitions`).
    pub syntax_definitions: Vec<String>,
    /// Clean markup, which removes raw blocks and attributes (`clean`).
    pub clean: Option<bool>,
    /// Main content extraction, which removes parts of HTML input
    /// (`main-content`).
    pub main_content: Option<bool>,
    /// The base URL of relative links and images (`base-url`).
    pub base_url: Option<String>,
    /// `llms.txt` in the output folder (`emit-llms-txt`).
    pub emit_llms_txt: Option<bool>,
    /// Image optimization, which rewrites image links (`optimize-assets`).
    pub optimize_assets: Option<bool>,
    /// The width limit of image optimization (`max-image-width`).
    pub max_image_width: Option<u32>,
    /// The CSL style (`csl`).
    pub csl: Option<String>,
    /// The reference document (`reference-doc`).
    pub reference_doc: Option<String>,
    /// The bibliography files (`bibliography`).
    pub bibliography: Vec<String>,
    /// The JSON filters (`filters`).
    pub filters: Vec<String>,
    /// The Lua filters (`filters` and `lua-filters`).
    pub lua_filters: Vec<String>,
    /// `true` when the Lua filters come from the `filters` key.
    pub lua_filters_in_filters: bool,
    /// The metadata values (`metadata`) that are not plain values of
    /// [`DATA_METADATA_KEYS`].
    pub metadata: BTreeMap<String, String>,
    /// The template variables (`variables`).
    pub variables: BTreeMap<String, String>,
    /// The trusted settings of each book target, in the order of
    /// [`DataConfig::targets`].
    pub targets: Vec<TrustedTarget>,
}

impl TrustedConfig {
    /// Returns the name of each key with a value, in a fixed order. A key
    /// of a book target has the name of the top-level key.
    pub fn skipped_keys(&self) -> Vec<&'static str> {
        let TrustedConfig {
            from,
            writer_script,
            pdf_program,
            pdf_fallback_fragment,
            output_file,
            output_dir,
            title,
            author,
            include_in_header,
            css,
            template,
            syntax_definitions,
            clean,
            main_content,
            base_url,
            emit_llms_txt,
            optimize_assets,
            max_image_width,
            csl,
            reference_doc,
            bibliography,
            filters,
            lua_filters,
            lua_filters_in_filters,
            metadata,
            variables,
            targets,
        } = self;
        let in_target = |pick: fn(&TrustedTarget) -> bool| targets.iter().any(pick);
        let from_spec = from.as_ref().map(FormatValue::as_str).unwrap_or_default();
        let present = [
            ("from", matches!(from, Some(FormatValue::Script(_)))),
            ("to", writer_script.is_some()),
            (
                "filters",
                !filters.is_empty() || (!lua_filters.is_empty() && *lua_filters_in_filters),
            ),
            (
                "lua-filters",
                !lua_filters.is_empty() && !*lua_filters_in_filters,
            ),
            (
                "output-file",
                output_file.is_some() || in_target(|t| t.output_file.is_some()),
            ),
            ("output-dir", output_dir.is_some()),
            (
                "reference-doc",
                reference_doc.is_some() || in_target(|t| t.reference_doc.is_some()),
            ),
            ("csl", csl.is_some()),
            ("bibliography", !bibliography.is_empty()),
            (
                "template",
                template.is_some() || in_target(|t| t.template.is_some()),
            ),
            ("css", !css.is_empty() || in_target(|t| !t.css.is_empty())),
            ("include-in-header", !include_in_header.is_empty()),
            (
                "syntax-definitions",
                !syntax_definitions.is_empty() || in_target(|t| !t.syntax_definitions.is_empty()),
            ),
            ("pdf-engine", pdf_program.is_some()),
            ("pdf-fallback", *pdf_fallback_fragment),
            ("from (x_charts)", enables_charts(from_spec)),
            ("metadata", !metadata.is_empty()),
            ("variables", !variables.is_empty()),
            ("base-url", base_url.is_some()),
            ("clean", clean.is_some()),
            ("main-content", main_content.is_some()),
            ("emit-llms-txt", emit_llms_txt.is_some()),
            ("optimize-assets", optimize_assets.is_some()),
            ("max-image-width", max_image_width.is_some()),
            ("title", title.is_some()),
            ("author", !author.is_empty()),
        ];
        present
            .into_iter()
            .filter_map(|(key, is_present)| is_present.then_some(key))
            .collect()
    }

    /// Returns each local script that the settings name: a Lua reader or
    /// writer, each Lua filter, each JSON filter and the PDF engine program.
    /// The path of a reader or writer has no extension changes.
    pub fn local_scripts(&self) -> Vec<LocalScript<'_>> {
        let TrustedConfig {
            from,
            writer_script,
            pdf_program,
            filters,
            lua_filters,
            pdf_fallback_fragment: _,
            output_file: _,
            output_dir: _,
            title: _,
            author: _,
            include_in_header: _,
            css: _,
            template: _,
            syntax_definitions: _,
            clean: _,
            main_content: _,
            base_url: _,
            emit_llms_txt: _,
            optimize_assets: _,
            max_image_width: _,
            csl: _,
            reference_doc: _,
            bibliography: _,
            lua_filters_in_filters: _,
            metadata: _,
            variables: _,
            targets: _,
        } = self;
        let reader = match from {
            Some(FormatValue::Script(spec)) => Some(spec),
            _ => None,
        };
        let script = |kind, path| LocalScript { kind, path };
        reader
            .into_iter()
            .chain(writer_script)
            .map(|spec| script(ScriptKind::Custom, script_name(spec)))
            .chain(
                lua_filters
                    .iter()
                    .map(|path| script(ScriptKind::LuaFilter, path.as_str())),
            )
            .chain(
                filters
                    .iter()
                    .map(|path| script(ScriptKind::JsonFilter, path.as_str())),
            )
            .chain(
                pdf_program
                    .iter()
                    .map(|path| script(ScriptKind::Program, path.as_str())),
            )
            .collect()
    }
}

pub(super) fn script_name(spec: &str) -> &str {
    let name = weavon_core::FormatSpec::parse(spec).name;
    spec.get(..name.len()).unwrap_or(spec)
}

/// How the converter finds and runs a local script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    /// A custom Lua reader or writer of `from` or `to`. The converter also
    /// looks in the folder `custom` of each data folder.
    Custom,
    /// A Lua filter. The converter also looks in the folder `filters` of
    /// each data folder.
    LuaFilter,
    /// A JSON filter program. The converter also looks in the folder
    /// `filters` of each data folder, and on the program search path for a
    /// name without a folder part.
    JsonFilter,
    /// A PDF engine program. The converter looks on the program search
    /// path for a name without a folder part.
    Program,
}

impl ScriptKind {
    /// Returns `true` when the converter looks for `path` on the program
    /// search path: a program or a JSON filter, named without a folder.
    pub fn searches_path(self, path: &str) -> bool {
        matches!(self, ScriptKind::JsonFilter | ScriptKind::Program) && !path.contains(['/', '\\'])
    }

    /// Returns `true` for a Lua script, which the program reads and runs
    /// in its own Lua state.
    pub fn is_lua(self) -> bool {
        matches!(self, ScriptKind::Custom | ScriptKind::LuaFilter)
    }
}

/// A local script that a setting names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LocalScript<'a> {
    /// How the converter finds and runs the script.
    pub kind: ScriptKind,
    /// The path as the setting gives it, after the path resolution of the
    /// project file.
    pub path: &'a str,
}

/// The trusted settings of one book target.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TrustedTarget {
    /// The output file name, relative to `output-dir`.
    pub output_file: Option<String>,
    /// Style sheet paths or inline CSS.
    pub css: Vec<String>,
    /// The template path.
    pub template: Option<String>,
    /// The reference document path, for DOCX, ODT and PPTX output.
    pub reference_doc: Option<String>,
    /// The KDE XML syntax definition files.
    pub syntax_definitions: Vec<String>,
}
