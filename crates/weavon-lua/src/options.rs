//! `PANDOC_READER_OPTIONS` and `PANDOC_WRITER_OPTIONS`: the options of the
//! conversion that a filter can read, made from the options of `weavon-core`
//! (oracle matrix `tests/replay/options-expected.txt`).

mod access;

pub(crate) use access::{call, reader_options, writer_options};

use mlua::{Lua, Table, UserData, UserDataFields, Value};
use weavon_core::{
    CaptionPosition, CiteMethod, Extensions, HighlightMethod, HtmlMathMethod, ObfuscationMethod,
    ReaderOptions, ReferenceLocation, Text, TopLevelDivision, TrackChanges, WrapOption,
    WriterOptions,
};
use weavon_highlight::{Color, Style};
use weavon_templates::{Context as TemplateContext, Template, Val};

use crate::object::{ensure_cache, typed_fields};
use crate::peek::{Cx, LuaText, Peek, PeekError};
use crate::push;
use access::{EPUB_CHAPTER_LEVEL, SPLIT_LEVEL};

/// The reader options of the command line of Pandoc for the input format
/// `format`: the default extensions of the format and 72 columns (the
/// library default of Pandoc is 80).
pub(crate) fn default_reader_options(format: &str) -> ReaderOptions {
    let mut options = ReaderOptions::default();
    options.extensions = crate::formats::default_extensions_of(format);
    options.columns = 72;
    options
}

/// The writer options of Pandoc for the output format `format` and a
/// conversion from the standard input to the standard output.
pub(crate) fn default_writer_options(format: &str) -> WriterOptions {
    default_writer_options_inner(format, true)
}

/// Like [`default_writer_options`], without reading the host working directory
/// into `variables.curdir`.
pub(crate) fn default_writer_options_sandboxed(format: &str) -> WriterOptions {
    default_writer_options_inner(format, false)
}

fn default_writer_options_inner(format: &str, include_curdir: bool) -> WriterOptions {
    let mut options = WriterOptions::default();
    options.extensions = crate::formats::default_extensions_of(format);
    options.number_offset = Vec::new();
    let text = |value: &str| Val::Simple(weavon_layout::literal(value));
    if include_curdir {
        let current = std::env::current_dir()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        options.variables.insert("curdir", text(&current));
    }
    options.variables.insert("outputfile", text("-"));
    options
        .variables
        .insert("pandoc-version", text(weavon_core::PANDOC_VERSION));
    options
        .variables
        .insert("sourcefile", Val::List(vec![text("-")]));
    options
}

/// One field value in its Lua form.
enum Field<'a> {
    Boolean(bool),
    Integer(i64),
    Text(&'a str),
    Nil,
    Texts(&'a [Text]),
    Integers(&'a [i64]),
    Extensions(Extensions),
    /// A set: a table from each name to `true`, without a metatable.
    Set(Vec<&'a str>),
    /// A text, or a table with the method and the URL.
    Math(&'static str, Option<&'a str>),
    /// A resolved skylighting style table for `highlight_method`.
    HighlightStyle(Box<Style>),
    Variables(&'a TemplateContext),
    Template(&'a Template),
}

fn optional_text(value: &Option<Text>) -> Field<'_> {
    value.as_deref().map_or(Field::Nil, Field::Text)
}

fn reader_fields(options: &ReaderOptions) -> Vec<(&'static str, Field<'_>)> {
    use Field::{Boolean, Integer, Texts};
    let track_changes = name_of(&TRACK_CHANGES, &options.track_changes);
    vec![
        (
            "abbreviations",
            Field::Set(options.abbreviations.iter().collect()),
        ),
        ("columns", Integer(options.columns)),
        (
            "default_image_extension",
            Field::Text(&options.default_image_extension),
        ),
        ("extensions", Field::Extensions(options.extensions)),
        (
            "indented_code_classes",
            Texts(&options.indented_code_classes),
        ),
        ("standalone", Boolean(options.standalone)),
        ("strip_comments", Boolean(options.strip_comments)),
        ("tab_stop", Integer(options.tab_stop)),
        ("track_changes", Field::Text(track_changes)),
    ]
}

fn caption(position: CaptionPosition) -> &'static str {
    name_of(&CAPTION_POSITIONS, &position)
}

fn writer_fields(options: &WriterOptions) -> Vec<(&'static str, Field<'_>)> {
    use Field::{Boolean, Integer, Integers, Texts};
    let text = Field::Text;
    let math = match &options.html_math_method {
        HtmlMathMethod::PlainMath => Field::Math("plain", None),
        HtmlMathMethod::WebTex(url) => Field::Math("webtex", Some(url)),
        HtmlMathMethod::GladTex => Field::Math("gladtex", None),
        HtmlMathMethod::MathMl => Field::Math("mathml", None),
        HtmlMathMethod::MathJax(url) => Field::Math("mathjax", Some(url)),
        HtmlMathMethod::KaTex(url) => Field::Math("katex", Some(url)),
        HtmlMathMethod::MathSvg => Field::Math("mathsvg", None),
    };
    let highlight =
        if options.listings || matches!(options.highlight_method, HighlightMethod::Idiomatic) {
            Field::Text("idiomatic")
        } else if options.highlight_style.is_none()
            || matches!(options.highlight_method, HighlightMethod::None)
        {
            Field::Text("none")
        } else {
            let named = match &options.highlight_method {
                HighlightMethod::Style(style) => Some(style.as_str()),
                HighlightMethod::Default => options
                    .highlight_style
                    .as_deref()
                    .filter(|style| *style != "pygments" && *style != "default"),
                HighlightMethod::None | HighlightMethod::Idiomatic => None,
            };
            if let Some(style_name) = named {
                let resolved = options
                    .highlight_theme
                    .as_ref()
                    .and_then(|loaded| std::str::from_utf8(&loaded.bytes).ok())
                    .and_then(|json| Style::from_json(json).ok())
                    .or_else(|| Style::builtin(style_name));
                match resolved {
                    Some(style) => Field::HighlightStyle(Box::new(style)),
                    None => Field::Text(style_name),
                }
            } else {
                Field::Text("default")
            }
        };
    vec![
        ("chunk_template", text(&options.chunk_template)),
        (
            "cite_method",
            text(name_of(&CITE_METHODS, &options.cite_method)),
        ),
        ("columns", Integer(options.columns)),
        ("dpi", Integer(options.dpi)),
        (
            "email_obfuscation",
            text(name_of(&OBFUSCATION_METHODS, &options.email_obfuscation)),
        ),
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> keeps one value for both names.
        (EPUB_CHAPTER_LEVEL, Integer(options.split_level)),
        ("epub_fonts", Texts(&options.epub_fonts)),
        ("epub_metadata", optional_text(&options.epub_metadata)),
        ("epub_subdirectory", text(&options.epub_subdirectory)),
        ("epub_title_page", Boolean(options.epub_title_page)),
        ("extensions", Field::Extensions(options.extensions)),
        (
            "figure_caption_position",
            text(caption(options.figure_caption_position)),
        ),
        ("highlight_method", highlight),
        ("html_math_method", math),
        ("html_q_tags", Boolean(options.html_q_tags)),
        ("identifier_prefix", text(&options.identifier_prefix)),
        ("incremental", Boolean(options.incremental)),
        ("link_images", Boolean(options.link_images)),
        ("list_of_figures", Boolean(options.list_of_figures)),
        ("list_of_tables", Boolean(options.list_of_tables)),
        ("list_tables", Boolean(options.list_tables)),
        ("number_offset", Integers(&options.number_offset)),
        ("number_sections", Boolean(options.number_sections)),
        ("prefer_ascii", Boolean(options.prefer_ascii)),
        ("reference_doc", optional_text(&options.reference_doc)),
        ("reference_links", Boolean(options.reference_links)),
        (
            "reference_location",
            text(name_of(&REFERENCE_LOCATIONS, &options.reference_location)),
        ),
        ("section_divs", Boolean(options.section_divs)),
        ("setext_headers", Boolean(options.setext_headers)),
        (
            "slide_level",
            options.slide_level.map_or(Field::Nil, Integer),
        ),
        (SPLIT_LEVEL, Integer(options.split_level)),
        ("tab_stop", Integer(options.tab_stop)),
        (
            "table_caption_position",
            text(caption(options.table_caption_position)),
        ),
        ("table_of_contents", Boolean(options.table_of_contents)),
        // Pandoc passes a compiled `Template` userdata (with partials already resolved).
        (
            "template",
            options
                .template
                .as_ref()
                .map_or(Field::Nil, Field::Template),
        ),
        ("toc_depth", Integer(options.toc_depth)),
        (
            "top_level_division",
            text(name_of(&TOP_LEVEL_DIVISIONS, &options.top_level_division)),
        ),
        ("variables", Field::Variables(&options.variables)),
        (
            "wrap_text",
            text(name_of(&WRAP_OPTIONS, &options.wrap_text)),
        ),
    ]
}

/// Converts a template value to Lua. The depth limit applies to lists and maps.
fn push_template_value(
    lua: &Lua,
    value: &Val,
    level: usize,
    max_depth: usize,
) -> mlua::Result<Value> {
    Ok(match value {
        Val::Simple(doc) => crate::layout::userdata(lua, doc.clone())
            .map_err(|error| mlua::Error::runtime(error.text()))?,
        Val::List(items) => {
            let level = inner_level(level, max_depth)?;
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                values.push(push_template_value(lua, item, level, max_depth)?);
            }
            Value::Table(push::seq(lua, values)?)
        }
        Val::Map(context) => Value::Table(push_context(
            lua,
            context,
            inner_level(level, max_depth)?,
            max_depth,
        )?),
        Val::Bool(value) => Value::Boolean(*value),
        Val::Null => Value::Nil,
    })
}

fn inner_level(level: usize, max_depth: usize) -> mlua::Result<usize> {
    if level >= max_depth {
        return Err(mlua::Error::runtime(crate::peek::depth_message(max_depth)));
    }
    crate::bridge::ensure_stack(0)?;
    Ok(level + 1)
}

fn push_context(
    lua: &Lua,
    context: &TemplateContext,
    level: usize,
    max_depth: usize,
) -> mlua::Result<Table> {
    let table = crate::template::context_table(lua)?;
    for (name, value) in &context.0 {
        push::set_value(
            &table,
            name.as_str(),
            push_template_value(lua, value, level, max_depth)?,
        )?;
    }
    Ok(table)
}

fn push_field(lua: &Lua, field: &Field, max_depth: usize) -> mlua::Result<Value> {
    Ok(match field {
        Field::Boolean(value) => Value::Boolean(*value),
        Field::Integer(value) => Value::Integer(*value),
        Field::Text(text) => push::text(lua, text)?,
        Field::Nil => Value::Nil,
        Field::Texts(items) => push::list(lua, items, |lua, item| push::text(lua, item))?,
        Field::Integers(items) => push::list(lua, items, |_, item| Ok(Value::Integer(*item)))?,
        Field::Extensions(extensions) => {
            let names = crate::formats::extension_names(*extensions);
            push::list(lua, &names, |lua, name| push::text(lua, name))?
        }
        Field::Set(items) => {
            let table = lua.create_table()?;
            for item in items {
                push::set_value(&table, item, Value::Boolean(true))?;
            }
            Value::Table(table)
        }
        Field::Math(method, None) => push::text(lua, method)?,
        Field::Math(method, Some(url)) => {
            let table = lua.create_table()?;
            push::set_text(lua, &table, "method", method)?;
            push::set_text(lua, &table, "url", url)?;
            Value::Table(table)
        }
        Field::HighlightStyle(style) => push_highlight_style(lua, style)?,
        Field::Variables(context) => Value::Table(push_context(lua, context, 1, max_depth)?),
        Field::Template(template) => crate::template::userdata(lua, (*template).clone())?,
    })
}

/// The fields that Lua assigned to an options object, in the order of
/// assignment. Their values stay in the cache table of the object until a
/// function uses the object.
type Assigned = Vec<&'static str>;

#[derive(Clone)]
struct LuaReaderOptions(ReaderOptions, Option<Vec<Text>>, Assigned);
struct ReadOnlyReaderOptions(ReaderOptions);
#[derive(Clone)]
struct LuaWriterOptions(WriterOptions, Option<Vec<Text>>, Assigned);

impl UserData for LuaReaderOptions {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        typed_fields(fields, "ReaderOptions", &[]);
    }
}

impl UserData for ReadOnlyReaderOptions {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        typed_fields(fields, "ReaderOptions (read-only)", &[]);
    }
}

impl UserData for LuaWriterOptions {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        typed_fields(fields, "WriterOptions", &[]);
    }
}

pub(crate) fn reader_object(
    cx: &Cx,
    options: &ReaderOptions,
    extensions: Option<&[Text]>,
) -> mlua::Result<Value> {
    Ok(Value::UserData(cx.lua.create_userdata(
        LuaReaderOptions(
            options.clone(),
            extensions.map(<[Text]>::to_vec),
            Vec::new(),
        ),
    )?))
}

pub(crate) fn writer_object(
    cx: &Cx,
    options: &WriterOptions,
    extensions: Option<&[Text]>,
) -> mlua::Result<Value> {
    let variables = push_field(cx.lua, &Field::Variables(&options.variables), cx.max_depth)?;
    let object = cx.lua.create_userdata(LuaWriterOptions(
        options.clone(),
        extensions.map(<[Text]>::to_vec),
        Vec::new(),
    ))?;
    push::raw_set_value(&ensure_cache(cx.lua, &object)?, "variables", variables)?;
    Ok(Value::UserData(object))
}

pub(crate) fn set_globals(
    lua: &Lua,
    reader: &ReaderOptions,
    writer: &WriterOptions,
    max_depth: usize,
) -> mlua::Result<()> {
    let globals = lua.globals();
    push::set_value(
        &globals,
        "PANDOC_READER_OPTIONS",
        Value::UserData(lua.create_userdata(ReadOnlyReaderOptions(reader.clone()))?),
    )?;
    push::set_value(
        &globals,
        "PANDOC_WRITER_OPTIONS",
        writer_object(&Cx { lua, max_depth }, writer, None)?,
    )
}

/// The Lua names of the values of each option type with fixed names. The
/// first row of a value gives the name that Lua reads. Each later row is a
/// name that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> also accepts as input.
const TRACK_CHANGES: [(TrackChanges, &str); 9] = [
    (TrackChanges::AcceptChanges, "accept-changes"),
    (TrackChanges::RejectChanges, "reject-changes"),
    (TrackChanges::AllChanges, "all-changes"),
    (TrackChanges::AcceptChanges, "accept"),
    (TrackChanges::RejectChanges, "reject"),
    (TrackChanges::AllChanges, "all"),
    (TrackChanges::AcceptChanges, "AcceptChanges"),
    (TrackChanges::RejectChanges, "RejectChanges"),
    (TrackChanges::AllChanges, "AllChanges"),
];
const CAPTION_POSITIONS: [(CaptionPosition, &str); 2] = [
    (CaptionPosition::CaptionAbove, "above"),
    (CaptionPosition::CaptionBelow, "below"),
];
const CITE_METHODS: [(CiteMethod, &str); 3] = [
    (CiteMethod::Citeproc, "citeproc"),
    (CiteMethod::Natbib, "natbib"),
    (CiteMethod::Biblatex, "biblatex"),
];
const OBFUSCATION_METHODS: [(ObfuscationMethod, &str); 3] = [
    (ObfuscationMethod::NoObfuscation, "none"),
    (ObfuscationMethod::ReferenceObfuscation, "references"),
    (ObfuscationMethod::JavascriptObfuscation, "javascript"),
];
const REFERENCE_LOCATIONS: [(ReferenceLocation, &str); 6] = [
    (ReferenceLocation::EndOfBlock, "end-of-block"),
    (ReferenceLocation::EndOfSection, "end-of-section"),
    (ReferenceLocation::EndOfDocument, "end-of-document"),
    (ReferenceLocation::EndOfBlock, "block"),
    (ReferenceLocation::EndOfSection, "section"),
    (ReferenceLocation::EndOfDocument, "document"),
];
const TOP_LEVEL_DIVISIONS: [(TopLevelDivision, &str); 8] = [
    (TopLevelDivision::TopLevelPart, "top-level-part"),
    (TopLevelDivision::TopLevelChapter, "top-level-chapter"),
    (TopLevelDivision::TopLevelSection, "top-level-section"),
    (TopLevelDivision::TopLevelDefault, "top-level-default"),
    (TopLevelDivision::TopLevelPart, "part"),
    (TopLevelDivision::TopLevelChapter, "chapter"),
    (TopLevelDivision::TopLevelSection, "section"),
    (TopLevelDivision::TopLevelDefault, "default"),
];
const WRAP_OPTIONS: [(WrapOption, &str); 6] = [
    (WrapOption::WrapAuto, "wrap-auto"),
    (WrapOption::WrapNone, "wrap-none"),
    (WrapOption::WrapPreserve, "wrap-preserve"),
    (WrapOption::WrapAuto, "auto"),
    (WrapOption::WrapNone, "none"),
    (WrapOption::WrapPreserve, "preserve"),
];

fn name_of<T: PartialEq>(names: &[(T, &'static str)], value: &T) -> &'static str {
    names
        .iter()
        .find(|(item, _)| item == value)
        .map_or("", |(_, name)| name)
}

fn unknown_property() -> PeekError {
    PeekError::throw("Cannot set unknown property.".into())
}

fn integral(cx: &Cx, value: &Value) -> Peek<i64> {
    cx.integral(value).map_err(PeekError::thrown)
}

fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Nil | Value::Boolean(false))
}

fn text_list(cx: &Cx, value: &Value) -> Peek<Vec<Text>> {
    cx.list(value, |item| cx.text(item))
        .map_err(PeekError::thrown)
}

/// A text field that Pandoc decodes from JSON.
fn json_text(value: &Value) -> Peek<String> {
    match value {
        Value::String(text) => Ok((text.text()).into_string()),
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "failed to decode: parsing Text failed, expected String, but encountered ",
            json_kind(other)
        ))),
    }
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Integer(_) | Value::Number(_) => "Number",
        Value::Boolean(_) => "Boolean",
        Value::Table(_) => "Object",
        _ => "Null",
    }
}

#[inline(never)]
fn named_string(label: &str, value: &Value) -> Peek<Text> {
    if let Value::String(text) = value {
        return Ok(text.text());
    }
    let shown = match value {
        Value::Integer(number) => number.to_string(),
        Value::Number(number) => number.to_string(),
        Value::Boolean(on) => on.to_string(),
        other => json_kind(other).to_string(),
    };
    Err(PeekError::throw(weavon_ast::join_text!(
        "failed to decode: Unknown ",
        label,
        " ",
        shown
    )))
}

#[cold]
#[inline(never)]
fn unknown_named(label: &str, text: &str) -> PeekError {
    let mut quoted = String::new();
    crate::json::write_string(&mut quoted, text);
    PeekError::throw(weavon_ast::join_text!(
        "failed to decode: Unknown ",
        label,
        " ",
        quoted
    ))
}

/// A value with a fixed name; `label` is the type in the error text of
/// Pandoc, for example `Unknown wrap method "bad"`.
fn named<T: Copy>(names: &[(T, &'static str)], label: &str, value: &Value) -> Peek<T> {
    let text = named_string(label, value)?;
    if let Some((item, _)) = names.iter().find(|(_, name)| *name == text) {
        return Ok(*item);
    }
    Err(unknown_named(label, &text))
}

fn show_reader(
    options: &ReaderOptions,
    custom_extensions: Option<&[Text]>,
    depth: usize,
) -> String {
    let quote = |text: &str| crate::show::show_text(text, depth);
    let extensions = crate::formats::extension_names(options.extensions)
        .into_iter()
        .map(|name| weavon_ast::join_text!("Ext_", name))
        .chain(
            custom_extensions
                .into_iter()
                .flatten()
                .filter(|name| weavon_core::Extension::from_name(name).is_none())
                .map(|name| weavon_ast::join_text!("CustomExtension ", quote(name))),
        )
        .collect::<Vec<_>>()
        .join(",");
    let list = |values: Vec<&str>| values.into_iter().map(quote).collect::<Vec<_>>().join(",");
    let abbreviations = list(options.abbreviations.iter().collect());
    let classes = list(
        options
            .indented_code_classes
            .iter()
            .map(weavon_ast::Text::as_str)
            .collect(),
    );
    let flag = |value| if value { "True" } else { "False" };
    format!(
        "ReaderOptions {{readerExtensions = Extensions (fromList [{extensions}]), readerStandalone = {}, readerColumns = {}, readerTabStop = {}, readerIndentedCodeClasses = [{classes}], readerAbbreviations = fromList [{abbreviations}], readerDefaultImageExtension = {}, readerTrackChanges = {:?}, readerStripComments = {}, readerTypstInputs = []}}",
        flag(options.standalone),
        options.columns,
        options.tab_stop,
        quote(&options.default_image_extension),
        options.track_changes,
        flag(options.strip_comments)
    )
}

fn push_opt_color(lua: &Lua, color: Option<Color>) -> mlua::Result<Value> {
    match color {
        Some(color) => push::text(lua, &color.to_string()),
        None => Ok(crate::json::null()),
    }
}

fn push_highlight_style(lua: &Lua, style: &Style) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    push::set_value(
        &table,
        "text-color",
        push_opt_color(lua, style.default_color)?,
    )?;
    push::set_value(
        &table,
        "background-color",
        push_opt_color(lua, style.background_color)?,
    )?;
    push::set_value(
        &table,
        "line-number-color",
        push_opt_color(lua, style.line_number_color)?,
    )?;
    push::set_value(
        &table,
        "line-number-background-color",
        push_opt_color(lua, style.line_number_background_color)?,
    )?;
    let styles = lua.create_table()?;
    for (token, ts) in style.token_styles.iter() {
        let entry = lua.create_table()?;
        push::set_value(&entry, "text-color", push_opt_color(lua, ts.color)?)?;
        push::set_value(
            &entry,
            "background-color",
            push_opt_color(lua, ts.background)?,
        )?;
        push::set_value(&entry, "bold", Value::Boolean(ts.bold))?;
        push::set_value(&entry, "italic", Value::Boolean(ts.italic))?;
        push::set_value(&entry, "underline", Value::Boolean(ts.underline))?;
        push::set_value(&styles, token.name(), Value::Table(entry))?;
    }
    push::set_value(&table, "text-styles", Value::Table(styles))?;
    Ok(Value::Table(table))
}

fn show_writer(
    options: &WriterOptions,
    custom_extensions: Option<&[Text]>,
    depth: usize,
) -> String {
    let quote = |text: &str| crate::show::show_text(text, depth);
    let flag = |value| if value { "True" } else { "False" };
    let extensions = crate::formats::extension_names(options.extensions)
        .into_iter()
        .map(|name| weavon_ast::join_text!("Ext_", name))
        .chain(
            custom_extensions
                .into_iter()
                .flatten()
                .filter(|name| weavon_core::Extension::from_name(name).is_none())
                .map(|name| weavon_ast::join_text!("CustomExtension ", quote(name))),
        )
        .collect::<Vec<_>>()
        .join(",");
    let offsets = options
        .number_offset
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let fonts = options
        .epub_fonts
        .iter()
        .map(|f| quote(f))
        .collect::<Vec<_>>()
        .join(",");
    let template = if options.template.is_some() {
        "Just (Template)"
    } else {
        "Nothing"
    };
    let math = match &options.html_math_method {
        HtmlMathMethod::PlainMath => "PlainMath".to_owned(),
        HtmlMathMethod::WebTex(u) => weavon_ast::join_text!("WebTeX ", quote(u)),
        HtmlMathMethod::GladTex => "GladTeX".to_owned(),
        HtmlMathMethod::MathMl => "MathML".to_owned(),
        HtmlMathMethod::MathJax(u) => weavon_ast::join_text!("MathJax ", quote(u)),
        HtmlMathMethod::KaTex(u) => weavon_ast::join_text!("KaTeX ", quote(u)),
        HtmlMathMethod::MathSvg => "MathSVG".to_owned(),
    };
    let highlight =
        if options.listings || matches!(options.highlight_method, HighlightMethod::Idiomatic) {
            "IdiomaticHighlighting".to_owned()
        } else if options.highlight_style.is_none()
            || matches!(options.highlight_method, HighlightMethod::None)
        {
            "NoHighlighting".to_owned()
        } else if let HighlightMethod::Style(style) = &options.highlight_method {
            weavon_ast::join_text!("Skylighting ", quote(style))
        } else {
            "DefaultHighlighting".to_owned()
        };
    let opt_text = |value: &Option<Text>| match value {
        Some(t) => weavon_ast::join_text!("Just ", quote(t)),
        None => "Nothing".to_owned(),
    };
    let slide_level = match options.slide_level {
        Some(n) => weavon_ast::join_text!("Just ", n),
        None => "Nothing".to_owned(),
    };
    format!(
        "WriterOptions {{writerTemplate = {template}, writerVariables = Context {{unContext = fromList []}}, writerTabStop = {}, writerTableOfContents = {}, writerListOfFigures = {}, writerListOfTables = {}, writerIncremental = {}, writerMathMethod = {math}, writerNumberSections = {}, writerNumberOffset = [{offsets}], writerSectionDivs = {}, writerExtensions = Extensions (fromList [{extensions}]), writerReferenceLinks = {}, writerDpi = {}, writerWrapText = {:?}, writerColumns = {}, writerEmailObfuscation = {:?}, writerIdentifierPrefix = {}, writerCiteMethod = {:?}, writerHtmlQTags = {}, writerSlideLevel = {slide_level}, writerTopLevelDivision = {:?}, writerHighlightMethod = {highlight}, writerSetextHeaders = {}, writerListTables = {}, writerEpubSubdirectory = {}, writerEpubMetadata = {}, writerEpubFonts = [{fonts}], writerEpubTitlePage = {}, writerSplitLevel = {}, writerChunkTemplate = PathTemplate {{unPathTemplate = {}}}, writerTOCDepth = {}, writerReferenceDoc = {}, writerReferenceLocation = {:?}, writerFigureCaptionPosition = {:?}, writerTableCaptionPosition = {:?}, writerSyntaxMap = fromList [], writerPreferAscii = {}, writerLinkImages = {}}}",
        options.tab_stop,
        flag(options.table_of_contents),
        flag(options.list_of_figures),
        flag(options.list_of_tables),
        flag(options.incremental),
        flag(options.number_sections),
        flag(options.section_divs),
        flag(options.reference_links),
        options.dpi,
        options.wrap_text,
        options.columns,
        options.email_obfuscation,
        quote(&options.identifier_prefix),
        options.cite_method,
        flag(options.html_q_tags),
        options.top_level_division,
        flag(options.setext_headers),
        flag(options.list_tables),
        quote(&options.epub_subdirectory),
        opt_text(&options.epub_metadata),
        flag(options.epub_title_page),
        options.split_level,
        quote(&options.chunk_template),
        options.toc_depth,
        opt_text(&options.reference_doc),
        options.reference_location,
        options.figure_caption_position,
        options.table_caption_position,
        flag(options.prefer_ascii),
        flag(options.link_images),
    )
}
