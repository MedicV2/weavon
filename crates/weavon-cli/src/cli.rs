//! The application of the command-line options to the settings.

use crate::CliResult;
use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;
#[cfg(test)]
mod tests;

use weavon::ast::sort::SortCold;
use weavon::search_path::{Platform, split_search_path};

use weavon::ast::{
    MetaValue,
    json::{DEFAULT_MAX_DEPTH, JsonEntries, JsonItems, JsonKind, JsonValue, parse_value},
};
use weavon::{
    CaptionPosition, CiteMethod, Error, HtmlMathMethod, ObfuscationMethod, ReferenceLocation,
    Result, TopLevelDivision, TrackChanges, Verbosity, WrapOption,
};

use crate::opts::{Action, Opt};
use crate::settings::{Eol, Filter, IpynbOutput, Settings, VarJson, VarValue};

/// An information command: it prints a text and ends the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InfoCommand {
    /// `--help`.
    Help,
    /// `--help-all` (native mode only): full native + Pandoc option table.
    HelpAll,
    /// `--version` in a form that the early check does not see, for example `-sv`.
    Version,
    /// `--list-input-formats`.
    ListInputFormats,
    /// `--list-output-formats`.
    ListOutputFormats,
    /// `--list-extensions[=FORMAT]`.
    ListExtensions(Option<String>),
    /// `--list-highlight-languages`.
    ListHighlightLanguages,
    /// `--list-highlight-styles`.
    ListHighlightStyles,
    /// `--completion=SHELL` and `--bash-completion`.
    Completion(Shell),
    /// `--print-default-template=FORMAT`.
    PrintDefaultTemplate(String),
    /// `--print-default-data-file=FILE`.
    PrintDefaultDataFile(String),
    /// `--print-highlight-style=STYLE|FILE`.
    PrintHighlightStyle(String),
}

/// A shell for `--completion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// Bash.
    Bash,
    /// Zsh.
    Zsh,
    /// Fish.
    Fish,
}

/// What the program does after one option.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Continue with the next option.
    Continue,
    /// Run the information command and stop.
    Info(InfoCommand),
}

/// The names of the highlighting styles that Pandoc knows.
pub const HIGHLIGHT_STYLES: [&str; 8] = [
    "pygments",
    "tango",
    "espresso",
    "zenburn",
    "kate",
    "monochrome",
    "breezedark",
    "haddock",
];

/// The services that applying an option needs.
pub trait Environment {
    /// Prints a warning to standard error at once, for example a deprecation.
    fn warn(&mut self, text: &str);
    /// Applies the defaults file `name` to the settings.
    fn apply_defaults(&mut self, settings: &mut Settings, name: &str) -> Result<()>;
}

fn option_error(text: impl AsRef<str>) -> weavon::error::BoxError {
    crate::opt_err(text.as_ref()).into()
}

fn bool_arg(opt: Opt, value: Option<&str>) -> CliResult<bool> {
    match value.map(str::to_ascii_lowercase).as_deref() {
        None | Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(option_error(weavon::ast::join_text!(
            "Argument of ",
            opt.spellings(),
            " must be either true or false"
        ))),
    }
}

/// Reads an integer as the Haskell `read` function reads an `Int`.
///
/// The text can have spaces around each token, parentheses around the
/// number, a `-` sign (also with spaces after it, but only inside the
/// parentheses), and a decimal, `0x` hexadecimal or `0o` octal literal. A
/// value outside the 64-bit range wraps around, as `fromInteger` does in
/// Haskell. A `+` sign, a fraction and an exponent are not permitted.
pub fn read_int(text: &str) -> Option<i64> {
    let mut rest = text.trim_start();
    let mut open = 0usize;
    while let Some(after) = rest.strip_prefix('(') {
        open += 1;
        rest = after.trim_start();
    }
    let negative = match rest.strip_prefix('-') {
        Some(after) => {
            rest = after.trim_start();
            true
        }
        None => false,
    };
    let (radix, digits_start) = match rest.get(..2) {
        Some("0x" | "0X") if rest.at(2..).starts_with(|c: char| c.is_ascii_hexdigit()) => (16, 2),
        Some("0o" | "0O") if rest.at(2..).starts_with(|c: char| c.is_digit(8)) => (8, 2),
        _ => (10, 0),
    };
    rest = rest.at(digits_start..);
    let end = rest
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    let mut value: u64 = 0;
    for digit in rest.at(..end).chars().filter_map(|c| c.to_digit(radix)) {
        value = value
            .wrapping_mul(u64::from(radix))
            .wrapping_add(u64::from(digit));
    }
    rest = rest.at(end..).trim_start();
    for _ in 0..open {
        rest = rest.strip_prefix(')')?.trim_start();
    }
    if !rest.is_empty() {
        return None;
    }
    // The cast keeps the low 64 bits, which is the wrap-around of Haskell.
    let value = value as i64;
    Some(if negative {
        value.wrapping_neg()
    } else {
        value
    })
}

fn int_in(value: &str, range: std::ops::RangeInclusive<i64>, message: &str) -> CliResult<i64> {
    read_int(value)
        .filter(|n| range.contains(n))
        .ok_or_else(|| option_error(message))
}

fn positive(opt: Opt, value: &str) -> CliResult<i64> {
    let message = weavon::ast::join_text!(
        "Argument of --",
        opt.def().first_long(),
        " must be a number greater than 0"
    );
    int_in(value, 1..=i64::MAX, &message)
}

fn deprecated(env: &mut dyn Environment, old: &str, new: &str) {
    env.warn(&weavon::ast::join_text!(
        "[WARNING] Deprecated: --",
        old,
        ". Use ",
        new,
        " instead.\n"
    ));
}

/// Splits `KEY=VALUE` or `KEY:VALUE` at the first separator.
pub fn split_key_value(text: &str) -> (&str, Option<&str>) {
    match text.find(['=', ':']) {
        Some(index) => (text.at(..index), Some(text.at(index + 1..))),
        None => (text, None),
    }
}

/// Returns the metadata value of `-M KEY=VALUE`.
pub fn metadata_value(value: Option<&str>) -> MetaValue {
    match value {
        None => MetaValue::MetaBool(true),
        Some(text) => match text.to_ascii_lowercase().as_str() {
            "true" => MetaValue::MetaBool(true),
            "false" => MetaValue::MetaBool(false),
            _ => MetaValue::MetaString(text.into_text()),
        },
    }
}

/// The URL of a math method that the command line gives without a URL.
/// An empty URL that the command line gives stays empty.
fn default_math_url(method: &str) -> weavon::ast::Text {
    HtmlMathMethod::default_url(method)
        .unwrap_or_default()
        .into_text()
}

/// The native names of [`HtmlMathMethod::MathSvg`] in `--math-method` and in
/// a defaults file.
pub(crate) const MATH_SVG: &str = "mathsvg";
pub(crate) const MATH_SVG_ALIAS: &str = "svg";

/// Parses the argument of `--math-method`, for example `mathjax:URL`.
pub fn math_method(text: &str) -> Result<HtmlMathMethod> {
    math_method_with_mode(text, false)
}

/// Parses `--math-method`, accepting `mathsvg` and `svg` in native mode.
pub(crate) fn math_method_with_mode(text: &str, native: bool) -> Result<HtmlMathMethod> {
    let (name, url) = match text.split_once(':') {
        Some((name, url)) => (name, url.into_text()),
        None => (text, default_math_url(text)),
    };
    Ok(match name {
        "plain" => HtmlMathMethod::PlainMath,
        "mathml" => HtmlMathMethod::MathMl,
        "webtex" => HtmlMathMethod::WebTex(url),
        "mathjax" => HtmlMathMethod::MathJax(url),
        "katex" => HtmlMathMethod::KaTex(url),
        "gladtex" => HtmlMathMethod::GladTex,
        MATH_SVG | MATH_SVG_ALIAS if native && text == name => HtmlMathMethod::MathSvg,
        _ => {
            let message = if native {
                weavon::ast::join_text!(
                    "Unknown math-method '",
                    text,
                    "'.  Expected one of: plain, mathml, webtex, mathjax, katex, gladtex, mathsvg, svg."
                )
            } else {
                weavon::ast::join_text!(
                    "Unknown math-method '",
                    text,
                    "'.  Expected one of: plain, mathml, webtex, mathjax, katex, gladtex."
                )
            };
            return Err(crate::opt_err(&message));
        }
    })
}

/// Parses a JSON text into a [`VarJson`] value and gives the message of Pandoc
/// for an error, preserving exact number precision.
pub fn parse_json(text: &str) -> std::result::Result<VarJson, String> {
    let tape = parse_value(text, DEFAULT_MAX_DEPTH).map_err(|error| error.to_string())?;
    Ok(tape_to_var_json(tape.root()))
}

fn tape_to_var_json(root: JsonValue<'_>) -> VarJson {
    enum Children<'a> {
        Array(JsonItems<'a>),
        Object(JsonEntries<'a>),
    }
    enum Container {
        Array(Vec<VarJson>),
        Object(Vec<(String, VarJson)>),
    }
    fn next_child<'a>(children: &mut Children<'a>) -> Option<(Option<String>, JsonValue<'a>)> {
        match children {
            Children::Array(items) => items.next().map(|v| (None, v)),
            Children::Object(entries) => entries.next().map(|(k, v)| (Some(k.to_owned()), v)),
        }
    }

    let mut frames: Vec<(Option<String>, Children<'_>, Container)> = Vec::new();
    let mut next: Option<(Option<String>, JsonValue<'_>)> = Some((None, root));
    loop {
        let (key, built) = if let Some((key, value)) = next {
            let built = match value.kind() {
                JsonKind::Null => VarJson::Null,
                JsonKind::Bool(flag) => VarJson::Bool(flag),
                JsonKind::Number(token) => VarJson::Number(
                    crate::template::number_display(token).unwrap_or_else(|| token.to_owned()),
                ),
                JsonKind::String(text) => VarJson::String(text.to_owned()),
                JsonKind::Array => {
                    frames.push((
                        key,
                        Children::Array(value.items()),
                        Container::Array(Vec::new()),
                    ));
                    next = frames
                        .last_mut()
                        .and_then(|(_, items, _)| next_child(items));
                    continue;
                }
                JsonKind::Object => {
                    frames.push((
                        key,
                        Children::Object(value.entries()),
                        Container::Object(Vec::new()),
                    ));
                    next = frames
                        .last_mut()
                        .and_then(|(_, items, _)| next_child(items));
                    continue;
                }
            };
            (key, built)
        } else if let Some((key, _, container)) = frames.pop() {
            let built = match container {
                Container::Array(items) => VarJson::Array(items),
                Container::Object(mut map) => {
                    map.sort_cold_by(|a, b| a.0.cmp(&b.0));
                    map.dedup_by(|a, b| a.0 == b.0);
                    VarJson::Object(map)
                }
            };
            (key, built)
        } else {
            return VarJson::Null;
        };
        let Some((_, items, container)) = frames.last_mut() else {
            return built;
        };
        match container {
            Container::Array(values) => values.push(built),
            Container::Object(map) => {
                if let Some(key) = key {
                    map.push((key, built));
                }
            }
        }
        next = next_child(items);
    }
}

/// Applies one option to the settings.
///
/// An information command does not change the settings. The caller runs it.
pub fn apply(settings: &mut Settings, action: &Action, env: &mut dyn Environment) -> Result<Step> {
    let opt = action.opt;
    let value = action.value.as_deref();
    let arg = value.unwrap_or_default();
    let s = settings;
    match opt {
        Opt::From => s.from = Some(arg.to_owned()),
        Opt::To => s.to = Some(arg.to_owned()),
        Opt::Output => s.output_file = Some(arg.to_owned()),
        Opt::DataDir => s.data_dir = Some(arg.to_owned()),
        Opt::Metadata => {
            let (key, value) = split_key_value(arg);
            s.metadata.push((key.to_owned(), metadata_value(value)));
        }
        Opt::MetadataFile => s.metadata_files.push(arg.to_owned()),
        Opt::Defaults => env.apply_defaults(s, arg)?,
        Opt::FileScope => s.file_scope = bool_arg(opt, value)?,
        Opt::Sandbox => s.sandbox = bool_arg(opt, value)?,
        Opt::Standalone => s.standalone = bool_arg(opt, value)?,
        // A template and an include file turn on standalone output (`Settings::is_standalone`).
        Opt::Template => s.template = Some(arg.to_owned()),
        Opt::Variable => s.variables.push(variable(arg)),
        Opt::VariableJson => s.variables.push(variable_json(arg)?),
        Opt::Wrap => s.wrap = wrap_option(arg)?,
        Opt::Ascii => s.ascii = bool_arg(opt, value)?,
        Opt::Toc => s.toc = bool_arg(opt, value)?,
        Opt::TocDepth => {
            s.toc_depth = int_in(arg, 1..=6, "Argument of --toc-depth must be a number 1-6")?;
        }
        Opt::Lof => s.lof = bool_arg(opt, value)?,
        Opt::Lot => s.lot = bool_arg(opt, value)?,
        Opt::NumberSections => s.number_sections = bool_arg(opt, value)?,
        Opt::NumberOffset => apply_number_offset(s, arg)?,
        Opt::TopLevelDivision => s.top_level_division = top_level_division(arg)?,
        Opt::ExtractMedia => s.extract_media = Some(arg.to_owned()),
        Opt::ResourcePath => {
            s.add_resource_path(split_search_path(arg, Platform::current()));
        }
        Opt::IncludeInHeader => s.include_in_header.push(arg.to_owned()),
        Opt::IncludeBeforeBody => s.include_before_body.push(arg.to_owned()),
        Opt::IncludeAfterBody => s.include_after_body.push(arg.to_owned()),
        Opt::NoHighlight => {
            deprecated(env, "no-highlight", "--syntax-highlighting=none");
            s.syntax_highlighting = "none".to_owned();
        }
        Opt::HighlightStyle => {
            // The conversion checks the last value, so a later option can replace a bad one.
            deprecated(env, "highlight-style", "--syntax-highlighting");
            s.syntax_highlighting = arg.to_owned();
        }
        Opt::SyntaxDefinition => s.syntax_definitions.push_front(arg.to_owned()),
        Opt::SyntaxHighlighting => s.syntax_highlighting = arg.to_owned(),
        Opt::Dpi => s.dpi = positive(opt, arg)?,
        Opt::Eol => s.eol = eol(arg)?,
        Opt::Columns => s.columns = positive(opt, arg)?,
        Opt::PreserveTabs => s.preserve_tabs = bool_arg(opt, value)?,
        Opt::TabStop => s.tab_stop = positive(opt, arg)?,
        Opt::PdfEngine => s.pdf_engine = Some(pdf_engine(arg, s.native.mode.is_native())?),
        Opt::PdfEngineOpt => s.pdf_engine_opts.push(arg.to_owned()),
        Opt::ReferenceDoc => s.reference_doc = Some(arg.to_owned()),
        Opt::SelfContained => apply_self_contained(s, value, env)?,
        Opt::EmbedResources => s.embed_resources = bool_arg(opt, value)?,
        Opt::LinkImages => s.link_images = bool_arg(opt, value)?,
        Opt::RequestHeader => s.request_headers.push(request_header(arg)),
        Opt::NoCheckCertificate => s.no_check_certificate = bool_arg(opt, value)?,
        Opt::Abbreviations => s.abbreviations = Some(arg.to_owned()),
        Opt::TypstInput => s.typst_inputs.push(typst_input(arg)),
        Opt::IndentedCodeClasses => s.indented_code_classes = code_classes(arg),
        Opt::DefaultImageExtension => s.default_image_extension = arg.to_owned(),
        Opt::Filter => s.filters.push(Filter::Json(arg.to_owned())),
        Opt::LuaFilter => s.filters.push(Filter::Lua(arg.to_owned())),
        Opt::ShiftHeadingLevelBy => s.shift_heading_level_by = shift_heading_level_by(arg)?,
        Opt::BaseHeaderLevel => {
            deprecated(env, "base-header-level", "--shift-heading-level-by");
            let level = int_in(arg, 1..=5, "Argument of --base-header-level must be 1-5")?;
            s.shift_heading_level_by = level - 1;
        }
        Opt::TrackChanges => s.track_changes = track_changes(arg)?,
        Opt::StripComments => s.strip_comments = bool_arg(opt, value)?,
        Opt::ReferenceLinks => s.reference_links = bool_arg(opt, value)?,
        Opt::ReferenceLocation => s.reference_location = reference_location(arg)?,
        Opt::FigureCaptionPosition => s.figure_caption_position = caption(opt, arg)?,
        Opt::TableCaptionPosition => s.table_caption_position = caption(opt, arg)?,
        Opt::MarkdownHeadings => s.setext_headings = setext_headings(arg)?,
        Opt::ListTables => s.list_tables = bool_arg(opt, value)?,
        Opt::Listings => apply_listings(s, value, env)?,
        Opt::Incremental => s.incremental = bool_arg(opt, value)?,
        Opt::SlideLevel => s.slide_level = Some(slide_level(arg)?),
        Opt::SectionDivs => s.section_divs = bool_arg(opt, value)?,
        Opt::HtmlQTags => s.html_q_tags = bool_arg(opt, value)?,
        Opt::EmailObfuscation => s.email_obfuscation = email_obfuscation(arg)?,
        Opt::IdPrefix => s.identifier_prefix = arg.to_owned(),
        Opt::TitlePrefix => apply_title_prefix(s, arg),
        Opt::Css => s.css.push(arg.to_owned()),
        Opt::EpubSubdirectory => s.epub_subdirectory = arg.to_owned(),
        Opt::EpubCoverImage => s.epub_cover_image = Some(arg.to_owned()),
        Opt::EpubTitlePage => s.epub_title_page = bool_arg(opt, value)?,
        Opt::EpubMetadata => s.epub_metadata = Some(arg.to_owned()),
        Opt::EpubEmbedFont => s.epub_fonts.push_front(arg.to_owned()),
        Opt::SplitLevel => s.split_level = split_level(opt, arg)?,
        Opt::ChunkTemplate => s.chunk_template = arg.to_owned(),
        Opt::EpubChapterLevel => {
            deprecated(env, "epub-chapter-level", "--split-level");
            s.split_level = split_level(opt, arg)?;
        }
        Opt::IpynbOutput => s.ipynb_output = ipynb_output(arg)?,
        Opt::Citeproc => s.filters.push(Filter::Citeproc),
        Opt::Bibliography => s.bibliography.push(arg.to_owned()),
        Opt::Csl => s.csl = Some(arg.to_owned()),
        Opt::CitationAbbreviations => apply_citation_abbreviations(s, arg),
        Opt::Natbib => s.cite_method = CiteMethod::Natbib,
        Opt::Biblatex => s.cite_method = CiteMethod::Biblatex,
        // Native mode also accepts the SVG math of ADR 31 (`mathsvg` or `svg`).
        Opt::MathMethod => {
            s.html_math_method = math_method_with_mode(arg, s.native.mode.is_native())?;
        }
        Opt::Mathml => {
            deprecated(env, "mathml", "--math-method=mathml");
            s.html_math_method = HtmlMathMethod::MathMl;
        }
        Opt::Webtex => {
            deprecated(env, "webtex", "--math-method=webtex[:URL]");
            s.html_math_method = HtmlMathMethod::WebTex(
                value.map_or_else(|| default_math_url("webtex"), Into::into),
            );
        }
        Opt::Mathjax => {
            deprecated(env, "mathjax", "--math-method=mathjax[:URL]");
            s.html_math_method = HtmlMathMethod::MathJax(
                value.map_or_else(|| default_math_url("mathjax"), Into::into),
            );
        }
        Opt::Katex => {
            deprecated(env, "katex", "--math-method=katex[:URL]");
            s.html_math_method =
                HtmlMathMethod::KaTex(value.map_or_else(|| default_math_url("katex"), Into::into));
        }
        Opt::Gladtex => {
            deprecated(env, "gladtex", "--math-method=gladtex[:URL]");
            s.html_math_method = HtmlMathMethod::GladTex;
        }
        Opt::Trace => s.trace = bool_arg(opt, value)?,
        Opt::DumpArgs => s.dump_args = bool_arg(opt, value)?,
        Opt::IgnoreArgs => s.ignore_args = bool_arg(opt, value)?,
        Opt::Verbose => s.verbosity = Verbosity::Info,
        Opt::Quiet => s.verbosity = Verbosity::Error,
        Opt::FailIfWarnings => s.fail_if_warnings = bool_arg(opt, value)?,
        Opt::Log => s.log_file = Some(arg.to_owned()),
        Opt::Completion => return Ok(Step::Info(InfoCommand::Completion(completion_shell(arg)?))),
        Opt::BashCompletion => {
            deprecated(env, "bash-completion", "--completion=bash");
            return Ok(Step::Info(InfoCommand::Completion(Shell::Bash)));
        }
        Opt::ListInputFormats => return Ok(Step::Info(InfoCommand::ListInputFormats)),
        Opt::ListOutputFormats => return Ok(Step::Info(InfoCommand::ListOutputFormats)),
        Opt::ListExtensions => {
            return Ok(Step::Info(InfoCommand::ListExtensions(
                value.map(str::to_owned),
            )));
        }
        Opt::ListHighlightLanguages => {
            return Ok(Step::Info(InfoCommand::ListHighlightLanguages));
        }
        Opt::ListHighlightStyles => return Ok(Step::Info(InfoCommand::ListHighlightStyles)),
        Opt::PrintDefaultTemplate => {
            return Ok(Step::Info(InfoCommand::PrintDefaultTemplate(
                arg.to_owned(),
            )));
        }
        Opt::PrintDefaultDataFile => {
            return Ok(Step::Info(InfoCommand::PrintDefaultDataFile(
                arg.to_owned(),
            )));
        }
        Opt::PrintHighlightStyle => {
            return Ok(Step::Info(InfoCommand::PrintHighlightStyle(arg.to_owned())));
        }
        Opt::Version => return Ok(Step::Info(InfoCommand::Version)),
        Opt::Help => return Ok(Step::Info(InfoCommand::Help)),
    }
    Ok(Step::Continue)
}

fn variable(arg: &str) -> (String, VarValue) {
    let (key, value) = split_key_value(arg);
    let value = value.map_or(VarValue::Text("true".to_owned()), |v| {
        VarValue::Text(v.to_owned())
    });
    (key.to_owned(), value)
}

fn variable_json(arg: &str) -> CliResult<(String, VarValue)> {
    let (key, value) = match split_key_value(arg) {
        (key, Some(text)) => {
            let json = parse_json(text).map_err(|message| {
                option_error(weavon::ast::join_text!(
                    "Could not parse '",
                    text,
                    "' as JSON:\n",
                    message
                ))
            })?;
            (key, VarValue::Json(json))
        }
        (key, None) => (key, VarValue::Json(VarJson::Bool(true))),
    };
    Ok((key.to_owned(), value))
}

fn wrap_option(arg: &str) -> CliResult<WrapOption> {
    Ok(weavon::ast::match_name! { arg,
        "auto" => WrapOption::WrapAuto,
        "none" => WrapOption::WrapNone,
        "preserve" => WrapOption::WrapPreserve,
        _ => return Err(option_error("--wrap must be auto, none, or preserve")),
    })
}

fn apply_number_offset(s: &mut Settings, arg: &str) -> CliResult<()> {
    // Pandoc reads `[ARG]` as a list, so an empty argument is an empty list.
    let mut offsets = Vec::new();
    if !arg.trim().is_empty() {
        for part in arg.split(',') {
            let n = read_int(part)
                .ok_or_else(|| option_error("could not parse argument of --number-offset"))?;
            offsets.push(n);
        }
    }
    s.number_offset = offsets;
    // The option turns on numbering; the defaults key `number-offset` does not.
    s.number_sections = true;
    Ok(())
}

fn top_level_division(arg: &str) -> CliResult<TopLevelDivision> {
    Ok(weavon::ast::match_name! { arg,
        "section" => TopLevelDivision::TopLevelSection,
        "chapter" => TopLevelDivision::TopLevelChapter,
        "part" => TopLevelDivision::TopLevelPart,
        "default" => TopLevelDivision::TopLevelDefault,
        _ => {
            return Err(option_error(
                "Argument of --top-level division must be section,  chapter, part, or default",
            ));
        }
    })
}

fn eol(arg: &str) -> CliResult<Eol> {
    Ok(
        weavon::ast::match_name! { arg.to_ascii_lowercase().as_str(),
            "crlf" => Eol::Crlf,
            "lf" => Eol::Lf,
            "native" => Eol::Native,
            _ => {
                return Err(option_error(
                    "Argument of --eol must be crlf, lf, or native",
                ));
            }
        },
    )
}

fn pdf_engine(arg: &str, native: bool) -> CliResult<String> {
    // Native mode also accepts the built-in engine. Compat mode
    // gives the error of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for it.
    let embedded = native && arg == weavon_pdf::EMBEDDED_ENGINE;
    if !embedded {
        weavon_pdf::validate_pdf_engine(arg).map_err(|err| {
            if native
                && let Error::Option(msg) = &err
                && let Some(rest) = msg.strip_prefix("Argument of --pdf-engine must be one of\n")
            {
                Error::Option(
                    format!(
                        "Argument of --pdf-engine must be one of\n\t{}\n{rest}",
                        weavon_pdf::EMBEDDED_ENGINE
                    )
                    .into_text(),
                )
            } else {
                err
            }
        })?;
    }
    Ok(arg.to_owned())
}

fn apply_self_contained(
    s: &mut Settings,
    value: Option<&str>,
    env: &mut dyn Environment,
) -> CliResult<()> {
    deprecated(env, "self-contained", "--embed-resources --standalone");
    let on = bool_arg(Opt::SelfContained, value)?;
    s.embed_resources = on;
    s.self_contained = on;
    Ok(())
}

fn request_header(arg: &str) -> (String, String) {
    let (name, value) = split_key_value(arg);
    (
        name.to_owned(),
        value.unwrap_or_default().trim_start().to_owned(),
    )
}

fn typst_input(arg: &str) -> (String, String) {
    // A name without `=` gets the value `true`, as in Pandoc.
    let (key, value) = arg.split_once('=').unwrap_or((arg, "true"));
    (key.to_owned(), value.to_owned())
}

fn code_classes(arg: &str) -> Vec<String> {
    arg.split([' ', ','])
        .filter(|class| !class.is_empty())
        .map(str::to_owned)
        .collect()
}

fn shift_heading_level_by(arg: &str) -> CliResult<i64> {
    read_int(arg)
        .ok_or_else(|| option_error("Argument of --shift-heading-level-by must be an integer"))
}

fn track_changes(arg: &str) -> CliResult<TrackChanges> {
    Ok(weavon::ast::match_name! { arg,
        "accept" => TrackChanges::AcceptChanges,
        "reject" => TrackChanges::RejectChanges,
        "all" => TrackChanges::AllChanges,
        _ => {
            return Err(option_error(
                "Argument of --track-changes must be accept, reject, or all",
            ));
        }
    })
}

fn reference_location(arg: &str) -> CliResult<ReferenceLocation> {
    Ok(weavon::ast::match_name! { arg,
        "block" => ReferenceLocation::EndOfBlock,
        "section" => ReferenceLocation::EndOfSection,
        "document" => ReferenceLocation::EndOfDocument,
        _ => {
            return Err(option_error(
                "Argument of --reference-location must be block, section, or document",
            ));
        }
    })
}

fn setext_headings(arg: &str) -> CliResult<bool> {
    Ok(match arg {
        "setext" => true,
        "atx" => false,
        _ => {
            return Err(option_error(
                "Argument of --markdown-headings must be setext or atx",
            ));
        }
    })
}

fn apply_listings(
    s: &mut Settings,
    value: Option<&str>,
    env: &mut dyn Environment,
) -> CliResult<()> {
    deprecated(env, "listings", "--syntax-highlighting=idiomatic");
    if bool_arg(Opt::Listings, value)? {
        s.syntax_highlighting = "idiomatic".to_owned();
    }
    Ok(())
}

fn slide_level(arg: &str) -> CliResult<i64> {
    int_in(
        arg,
        0..=6,
        "Argument of --slide-level must be a number between 0 and 6",
    )
}

fn email_obfuscation(arg: &str) -> CliResult<ObfuscationMethod> {
    Ok(weavon::ast::match_name! { arg,
        "references" => ObfuscationMethod::ReferenceObfuscation,
        "javascript" => ObfuscationMethod::JavascriptObfuscation,
        "none" => ObfuscationMethod::NoObfuscation,
        _ => {
            return Err(option_error(
                "Argument of --email-obfuscation must be references, javascript, or none",
            ));
        }
    })
}

fn apply_title_prefix(s: &mut Settings, arg: &str) {
    s.variables
        .push(("title-prefix".to_owned(), VarValue::Text(arg.to_owned())));
    s.standalone = true;
}

fn ipynb_output(arg: &str) -> CliResult<IpynbOutput> {
    Ok(weavon::ast::match_name! { arg,
        "all" => IpynbOutput::All,
        "none" => IpynbOutput::None,
        "best" => IpynbOutput::Best,
        _ => {
            return Err(option_error(
                "Argument of --ipynb-output must be all, none, or best",
            ));
        }
    })
}

fn apply_citation_abbreviations(s: &mut Settings, arg: &str) {
    s.citation_abbreviations_options.push(arg.to_owned());
    s.metadata.push((
        "citation-abbreviations".to_owned(),
        MetaValue::MetaString(arg.into_text()),
    ));
}

fn completion_shell(arg: &str) -> CliResult<Shell> {
    Ok(weavon::ast::match_name! { arg,
        "bash" => Shell::Bash,
        "zsh" => Shell::Zsh,
        "fish" => Shell::Fish,
        _ => {
            return Err(option_error(format!(
                "Unknown completion shell '{arg}'.  Expected one of: bash, zsh, fish."
            )));
        }
    })
}

/// Returns the filter for a name in the `filters` list of a defaults file: a
/// name that ends with `.lua` is a Lua filter. Case counts: `a.LUA` is a JSON
/// filter.
pub fn filter_for(path: &str) -> Filter {
    if path.ends_with(".lua") {
        Filter::Lua(path.to_owned())
    } else {
        Filter::Json(path.to_owned())
    }
}

fn caption(opt: Opt, arg: &str) -> CliResult<CaptionPosition> {
    match arg {
        "above" => Ok(CaptionPosition::CaptionAbove),
        "below" => Ok(CaptionPosition::CaptionBelow),
        _ => Err(option_error(weavon::ast::join_text!(
            "Argument of --",
            opt.def().first_long(),
            " must be above or below"
        ))),
    }
}

fn split_level(opt: Opt, arg: &str) -> CliResult<i64> {
    let message = weavon::ast::join_text!(
        "Argument of --",
        opt.def().first_long(),
        " must be a number between 1 and 6"
    );
    int_in(arg, 1..=6, &message)
}
