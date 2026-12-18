use mlua::{AnyUserData, Value};
use weavon_ast::SortCold as _;
use weavon_core::{
    Extensions, HighlightMethod, HtmlMathMethod, LoadedFile, ReaderOptions, Text, WriterOptions,
};

use super::{
    Assigned, CAPTION_POSITIONS, CITE_METHODS, Field, LuaReaderOptions, LuaWriterOptions,
    OBFUSCATION_METHODS, REFERENCE_LOCATIONS, ReadOnlyReaderOptions, TOP_LEVEL_DIVISIONS,
    TRACK_CHANGES, WRAP_OPTIONS, integral, json_kind, json_text, named, push_field, reader_fields,
    reader_object, show_reader, show_writer, text_list, truthy, unknown_property, writer_fields,
    writer_object,
};
use crate::construct::Call;
use crate::object::ensure_cache;
use crate::peek::{Cx, LuaText, Peek, PeekError, mismatch, retrieving};
use crate::push;

/// Pandoc 3.14 library default abbreviations for `pandoc.ReaderOptions{}`.
const LIBRARY_DEFAULT_ABBREVIATIONS: [&str; 28] = [
    "Capt.", "Dr.", "Gen.", "Gov.", "Hon.", "M.A.", "M.D.", "Mr.", "Mrs.", "Ms.", "Ph.D.", "Pres.",
    "Prof.", "Rep.", "Rev.", "Sen.", "Sgt.", "St.", "cf.", "ch.", "cp.", "e.g.", "i.e.", "p.",
    "pp.", "sec.", "vol.", "vs.",
];

/// Reads a reader options userdata or a table of option values.
pub(crate) fn reader_options(cx: &Cx, value: &Value) -> Peek<ReaderOptions> {
    reader_parts(cx, value).map(|(options, _)| options)
}

fn reader_parts(cx: &Cx, value: &Value) -> Peek<Parts<ReaderOptions>> {
    if let Value::UserData(data) = value {
        if let Ok(object) = data
            .borrow::<LuaReaderOptions>()
            .map(|object| LuaReaderOptions::clone(&object))
        {
            let LuaReaderOptions(options, names, assigned) = object;
            return settle(cx, data, (options, names), &assigned, set_reader);
        }
        if let Ok(options) = data.borrow::<ReadOnlyReaderOptions>() {
            return Ok((options.0.clone(), None));
        }
    }
    let Value::Table(table) = value else {
        return Err(mismatch("ReaderOptions userdata or table", value));
    };
    let mut options = ReaderOptions::default();
    let mut abbreviations = std::collections::BTreeSet::new();
    for word in LIBRARY_DEFAULT_ABBREVIATIONS {
        abbreviations.insert(weavon_core::shared::text_from(word));
    }
    options.abbreviations = abbreviations.into();
    from_table(cx, table, (options, None), set_reader)
}

/// Options and the extension names that Lua reads back. The names are
/// `None` when the extensions come from a format and not from Lua.
type Parts<O> = (O, Option<Vec<Text>>);

type Setter<O> = fn(&Cx, &mut Parts<O>, &str, &Value) -> Peek<()>;

fn from_table<O>(
    cx: &Cx,
    table: &mlua::Table,
    mut parts: Parts<O>,
    set: Setter<O>,
) -> Peek<Parts<O>> {
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = cx.text(&key).map_err(|_| unknown_property())?;
        set(cx, &mut parts, &key, &value)?;
    }
    Ok(parts)
}

/// Applies the fields that Lua assigned to an options object.
/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> parses an assigned value only when a function
/// uses the object, so a wrong value fails at that use. A later assignment
/// can correct it.
fn settle<O>(
    cx: &Cx,
    data: &AnyUserData,
    mut parts: Parts<O>,
    assigned: &[&'static str],
    set: Setter<O>,
) -> Peek<Parts<O>> {
    if !assigned.is_empty() {
        let cache = ensure_cache(cx.lua, data)?;
        for &key in assigned {
            set(
                cx,
                &mut parts,
                key,
                &crate::push::raw_get_value(&cache, key)?,
            )?;
        }
    }
    Ok(parts)
}

/// Records a known field and returns its name. A `nil` value removes the
/// record, so the field gets its earlier value again.
fn assign(
    assigned: &mut Assigned,
    fields: &[(&'static str, Field<'_>)],
    key: &str,
    value: &Value,
) -> Peek<&'static str> {
    let Some(&(name, _)) = fields.iter().find(|(name, _)| *name == key) else {
        return Err(PeekError::string_error(unknown_property().text()));
    };
    let level = |field: &str| matches!(field, EPUB_CHAPTER_LEVEL | SPLIT_LEVEL);
    assigned.retain(|&field| field != name && !(level(field) && level(name)));
    if !matches!(value, Value::Nil) {
        assigned.push(name);
    }
    Ok(name)
}

/// Records a field of the options object `data` for the next use. Returns
/// `None` when the options are read-only.
fn record(data: &AnyUserData, key: &str, value: &Value) -> Peek<Option<&'static str>> {
    if let Ok(mut reader) = data.borrow_mut::<LuaReaderOptions>() {
        let LuaReaderOptions(options, _, assigned) = &mut *reader;
        assign(assigned, &reader_fields(options), key, value).map(Some)
    } else if let Ok(mut writer) = data.borrow_mut::<LuaWriterOptions>() {
        let LuaWriterOptions(options, _, assigned) = &mut *writer;
        assign(assigned, &writer_fields(options), key, value).map(Some)
    } else {
        Ok(None)
    }
}

fn set_reader(
    cx: &Cx,
    (options, names): &mut Parts<ReaderOptions>,
    key: &str,
    value: &Value,
) -> Peek<()> {
    weavon_ast::match_name! { key,
        "abbreviations" => {
            let Value::Table(set) = value else {
                return Err(PeekError::throw(format!(
                    "{}\n\twhile retrieving Set",
                    mismatch("table", value).text()
                )));
            };
            let mut items = std::collections::BTreeSet::new();
            for pair in set.pairs::<Value, Value>() {
                let (item, member) = pair?;
                if truthy(&member) {
                    items.insert(cx.text(&item).map_err(PeekError::thrown)?);
                }
            }
            options.abbreviations = items.into();
        },
        "columns" => options.columns = integral(cx, value)?,
        "default_image_extension" => {
            options.default_image_extension = cx.text(value).map_err(PeekError::thrown)?;
        },
        "extensions" => (options.extensions, *names) = extensions(cx, value)?,
        "indented_code_classes" => options.indented_code_classes = text_list(cx, value)?,
        "standalone" => options.standalone = truthy(value),
        "strip_comments" => options.strip_comments = truthy(value),
        "tab_stop" => options.tab_stop = integral(cx, value)?,
        "track_changes" => {
            options.track_changes = named(&TRACK_CHANGES, "track changes", value)
                .map_err(|_| PeekError::throw("all choices failed".into()))?;
        },
        _ => return Err(unknown_property()),
    }
    Ok(())
}

/// Reads a writer options userdata or a table of option values.
pub(crate) fn writer_options(cx: &Cx, value: &Value) -> Peek<WriterOptions> {
    writer_parts(cx, value).map(|(options, _)| options)
}

fn writer_parts(cx: &Cx, value: &Value) -> Peek<Parts<WriterOptions>> {
    if let Value::UserData(data) = value
        && let Ok(object) = data
            .borrow::<LuaWriterOptions>()
            .map(|object| LuaWriterOptions::clone(&object))
    {
        let LuaWriterOptions(options, names, assigned) = object;
        return settle(cx, data, (options, names), &assigned, set_writer);
    }
    let Value::Table(table) = value else {
        return Err(mismatch("WriterOptions userdata or table", value));
    };
    from_table(cx, table, (WriterOptions::default(), None), set_writer)
}

pub(super) const EPUB_CHAPTER_LEVEL: &str = "epub_chapter_level";
pub(super) const SPLIT_LEVEL: &str = "split_level";

fn set_writer(
    cx: &Cx,
    (o, names): &mut Parts<WriterOptions>,
    key: &str,
    value: &Value,
) -> Peek<()> {
    match key {
        "chunk_template" => o.chunk_template = weavon_core::shared::text_owned(json_text(value)?),
        "cite_method" => o.cite_method = named(&CITE_METHODS, "citation method:", value)?,
        "columns" => o.columns = integral(cx, value)?,
        "dpi" => o.dpi = integral(cx, value)?,
        "email_obfuscation" => {
            o.email_obfuscation = named(&OBFUSCATION_METHODS, "obfuscation method", value)?;
        }
        EPUB_CHAPTER_LEVEL | SPLIT_LEVEL => o.split_level = integral(cx, value)?,
        "epub_fonts" => o.epub_fonts = text_list(cx, value)?,
        "epub_metadata" => o.epub_metadata = cx.text(value).ok(),
        "epub_subdirectory" => {
            o.epub_subdirectory = weavon_core::shared::text_owned(json_text(value)?);
        }
        "epub_title_page" => o.epub_title_page = truthy(value),
        "extensions" => (o.extensions, *names) = extensions(cx, value)?,
        "figure_caption_position" => {
            o.figure_caption_position = named(&CAPTION_POSITIONS, "caption position", value)?;
        }
        "html_q_tags" => o.html_q_tags = truthy(value),
        "identifier_prefix" => {
            o.identifier_prefix = cx.text(value).map_err(PeekError::thrown)?;
        }
        "incremental" => o.incremental = truthy(value),
        "link_images" => o.link_images = truthy(value),
        "list_of_figures" => o.list_of_figures = truthy(value),
        "list_of_tables" => o.list_of_tables = truthy(value),
        "list_tables" => o.list_tables = truthy(value),
        "number_offset" => {
            o.number_offset = cx
                .list(value, |item| cx.integral(item))
                .map_err(PeekError::thrown)?;
        }
        "number_sections" => o.number_sections = truthy(value),
        "prefer_ascii" => o.prefer_ascii = truthy(value),
        "reference_doc" => o.reference_doc = cx.text(value).ok(),
        "reference_links" => o.reference_links = truthy(value),
        "reference_location" => {
            o.reference_location = named(&REFERENCE_LOCATIONS, "reference location", value)?;
        }
        "section_divs" => o.section_divs = truthy(value),
        "setext_headers" => o.setext_headers = truthy(value),
        "slide_level" => o.slide_level = cx.integral(value).ok(),
        "tab_stop" => o.tab_stop = integral(cx, value)?,
        "table_caption_position" => {
            o.table_caption_position = named(&CAPTION_POSITIONS, "caption position", value)?;
        }
        "table_of_contents" => o.table_of_contents = truthy(value),
        "toc_depth" => o.toc_depth = integral(cx, value)?,
        "top_level_division" => {
            o.top_level_division = named(&TOP_LEVEL_DIVISIONS, "top level division", value)?;
        }
        "wrap_text" => o.wrap_text = named(&WRAP_OPTIONS, "wrap method", value)?,
        "variables" => {
            o.variables = crate::template::context(cx, value).map_err(|error| {
                if error.is_failure() {
                    error.thrown()
                } else {
                    error
                }
            })?;
        }
        "template" => {
            o.template = match crate::template::extract_template(cx, value) {
                Ok(template) => Some(template),
                Err(error) if error.is_failure() => None,
                Err(error) => return Err(error),
            };
        }
        "html_math_method" => o.html_math_method = math_method(cx, value)?,
        "highlight_method" => match value {
            Value::String(name) if name.as_bytes() == b"default" => {
                o.highlight_method = HighlightMethod::Default;
                o.listings = false;
                o.highlight_style = Some(weavon_core::shared::text_from("pygments"));
                o.highlight_theme = None;
            }
            Value::String(name) if name.as_bytes() == b"none" => {
                o.highlight_method = HighlightMethod::None;
                o.listings = false;
                o.highlight_style = None;
                o.highlight_theme = None;
            }
            Value::String(name) if name.as_bytes() == b"idiomatic" => {
                o.highlight_method = HighlightMethod::Idiomatic;
                o.listings = true;
                o.highlight_style = None;
                o.highlight_theme = None;
            }
            Value::Table(_) => {
                let json = crate::json::encode_to_string(cx, value)?;
                let style = weavon_highlight::Style::from_json(&json).map_err(|err| {
                    PeekError::throw(weavon_ast::join_text!("failed to decode: ", err))
                })?;
                if same_style(o, &style) {
                    return Ok(());
                }
                let label = weavon_core::shared::text_from("custom.theme");
                o.highlight_method = HighlightMethod::Style(label.clone());
                o.highlight_style = Some(label.clone());
                o.highlight_theme = Some(LoadedFile {
                    path: label,
                    bytes: std::sync::Arc::from(json.into_bytes()),
                });
                o.listings = false;
            }
            value => {
                return Err(PeekError::throw(weavon_ast::join_text!(
                    "failed to decode: Unknown highlighting method ",
                    cx.text(value)
                        .unwrap_or_else(|_| weavon_core::shared::text_from(json_kind(value)))
                )));
            }
        },
        _ => return Err(unknown_property()),
    }
    Ok(())
}

/// Returns `true` when `style` is the style of `options`. A style table that
/// Lua read and did not change then keeps the name of its style.
fn same_style(options: &WriterOptions, style: &weavon_highlight::Style) -> bool {
    writer_fields(options).into_iter().any(|(name, field)| {
        name == "highlight_method"
            && matches!(field, Field::HighlightStyle(current) if *current == *style)
    })
}

fn extensions(cx: &Cx, value: &Value) -> Peek<(Extensions, Option<Vec<Text>>)> {
    let mut standard = Extensions::empty();
    let mut custom: Vec<Text> = Vec::new();
    for name in text_list(cx, value)? {
        if let Some(extension) = weavon_core::Extension::from_name(&name) {
            standard.enable(extension);
        } else {
            custom.push(name);
        }
    }
    custom.sort_cold();
    custom.dedup();
    let names = crate::formats::extension_names(standard)
        .into_iter()
        .map(weavon_core::shared::text_from)
        .chain(custom)
        .collect();
    Ok((standard, Some(names)))
}

/// Reads a math method. `mathsvg` is a native method: it needs native mode
/// and no URL. In compatibility mode it gives the error of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->,
/// which shows each value that is not a method as JSON.
fn math_method(cx: &Cx, value: &Value) -> Peek<HtmlMathMethod> {
    if let Some(method) = known_math_method(cx, value)? {
        return Ok(method);
    }
    let shown = crate::json::encode_to_string(cx, value)?;
    Err(PeekError::throw(weavon_ast::join_text!(
        "failed to decode: Unknown HTML math method ",
        shown
    )))
}

fn known_math_method(cx: &Cx, value: &Value) -> Peek<Option<HtmlMathMethod>> {
    let (name, url) = match value {
        Value::Table(table) => {
            let Value::String(method) = crate::push::raw_get_value(table, "method")? else {
                return Ok(None);
            };
            let url = match crate::push::raw_get_value(table, "url")? {
                Value::Nil => Text::default(),
                Value::String(url) => url.text(),
                _ => return Ok(None),
            };
            (method.text(), url)
        }
        Value::String(name) => (name.text(), Text::default()),
        _ => return Ok(None),
    };
    Ok(match name.as_str() {
        "plain" => Some(HtmlMathMethod::PlainMath),
        "mathml" => Some(HtmlMathMethod::MathMl),
        "gladtex" => Some(HtmlMathMethod::GladTex),
        "webtex" => Some(HtmlMathMethod::WebTex(url)),
        "mathjax" => Some(HtmlMathMethod::MathJax(url)),
        "katex" => Some(HtmlMathMethod::KaTex(url)),
        "mathsvg" if url.is_empty() && is_native(cx) => Some(HtmlMathMethod::MathSvg),
        _ => None,
    })
}

/// Returns `true` when the run is in native mode. A state outside a run
/// counts as compatibility mode.
fn is_native(cx: &Cx) -> bool {
    cx.lua
        .app_data_ref::<weavon_core::CompatMode>()
        .is_some_and(|mode| mode.is_native())
}

pub(crate) fn call(call: &Call) -> Peek<Value> {
    let cx = call.cx;
    match call.name {
        "ReaderOptions" => {
            let (options, names) = call.required(0, "opts", |value| {
                retrieving("ReaderOptions", reader_parts(cx, value))
            })?;
            return Ok(reader_object(cx, &options, names.as_deref())?);
        }
        "WriterOptions" => {
            let (options, names) = call.required(0, "opts", |value| {
                retrieving("WriterOptions", writer_parts(cx, value))
            })?;
            return Ok(writer_object(cx, &options, names.as_deref())?);
        }
        _ => {}
    }
    let object = call.argument(0);
    let Value::UserData(data) = &object else {
        return Err(mismatch("ReaderOptions or WriterOptions", &object));
    };
    let key = if let Value::String(key) = call.argument(1) {
        key.text()
    } else {
        weavon_ast::Text::default()
    };
    let cache = ensure_cache(cx.lua, data)?;
    if call.name == "set" {
        let value = call.argument(2);
        let Some(name) = record(data, &key, &value)? else {
            return Err(PeekError::throw(
                "This ReaderOptions value is read-only.".into(),
            ));
        };
        if matches!(name, EPUB_CHAPTER_LEVEL | SPLIT_LEVEL) {
            for alias in [EPUB_CHAPTER_LEVEL, SPLIT_LEVEL] {
                crate::push::raw_set_value(&cache, alias, Value::Nil)?;
            }
        }
        crate::push::raw_set_value(&cache, name, value)?;
        return Ok(Value::Nil);
    }
    // Lua can change a table that it reads, so the next use parses the
    // table again.
    let record_table = |value: &Value| -> Peek<()> {
        if matches!(value, Value::Table(_)) {
            record(data, &key, value)?;
        }
        Ok(())
    };
    if call.name == "get" {
        let cached = crate::push::raw_get_value(&cache, key.as_str())?;
        if !matches!(cached, Value::Nil) {
            record_table(&cached)?;
            return Ok(cached);
        }
    }
    if call.name == "tostring" && data.is::<ReadOnlyReaderOptions>() {
        return Err(PeekError::string_error(
            "ReaderOptions expected, got ReaderOptions (read-only)\n\twhile retrieving function argument opts\n\twhile retrieving arguments for function ".into(),
        ));
    }
    let writer;
    let reader;
    let (fields, names) = if data.is::<LuaWriterOptions>() {
        writer = writer_parts(cx, &object)?;
        let (options, names) = &writer;
        if call.name == "tostring" {
            let text = show_writer(options, names.as_deref(), cx.max_depth);
            return Ok(push::text(cx.lua, &text)?);
        }
        (writer_fields(options), names.as_deref())
    } else if data.is::<LuaReaderOptions>() || data.is::<ReadOnlyReaderOptions>() {
        reader = reader_parts(cx, &object)?;
        let (options, names) = &reader;
        if call.name == "tostring" {
            let text = show_reader(options, names.as_deref(), cx.max_depth);
            return Ok(push::text(cx.lua, &text)?);
        }
        (reader_fields(options), names.as_deref())
    } else {
        return Err(unknown_property());
    };
    match call.name {
        "keys" => {
            let mut keys = Vec::with_capacity(fields.len());
            for (name, _) in &fields {
                keys.push(push::text(cx.lua, name)?);
            }
            Ok(Value::Table(push::seq(cx.lua, keys)?))
        }
        "get" => {
            let Some((_, field)) = fields.iter().find(|(name, _)| *name == key) else {
                return Ok(Value::Nil);
            };
            let value = if key == "extensions"
                && let Some(names) = names
            {
                push_field(cx.lua, &Field::Texts(names), cx.max_depth)?
            } else {
                push_field(cx.lua, field, cx.max_depth)?
            };
            crate::push::raw_set_value(&cache, key.as_str(), value.clone())?;
            record_table(&value)?;
            Ok(value)
        }
        _ => Err(unknown_property()),
    }
}
