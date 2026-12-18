use std::collections::HashSet;
use weavon_ast::SortCold as _;

use crate::CrateResult as Result;
use weavon_archive::xml::{self, XmlElement, XmlNode};
use weavon_ast::{Meta, MetaValue};
use weavon_citeproc::{Lang, parse_lang};
use weavon_core::shared::civil_date;
use weavon_core::shared::stringify;
use weavon_core::{Context, Error, LogMessage, WriterOptions};
use weavon_highlight::{Style, TokenType};

use super::package::{MIME, parse_reference_xml, parse_xml};
use super::{attribute, escaped, show};
use crate::ns::{self, OFFICE, STYLE, is_el};

pub(super) const XML: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n";

pub(super) const XLINK: &str = "http://www.w3.org/1999/xlink";
pub(super) const OOO: &str = "http://openoffice.org/2004/office";
const GRDDL: &str = "http://www.w3.org/2003/g/data-view#";

/// Writes `meta.xml` with one line for each element, as Pandoc does.
pub(super) fn meta_xml(meta: &Meta, stamp: i64) -> String {
    let mut out = weavon_data::concat_slices(&[
        XML,
        "<office:document-meta xmlns:office=\"",
        OFFICE,
        "\" xmlns:xlink=\"",
        XLINK,
        "\" xmlns:dc=\"",
        ns::DC,
        "\" xmlns:meta=\"",
        ns::META,
        "\" xmlns:ooo=\"",
        OOO,
        "\" xmlns:grddl=\"",
        GRDDL,
        "\" office:version=\"1.3\">\n  <office:meta>\n",
    ]);
    for element in metadata(meta, stamp) {
        weavon_data::push3(&mut out, "    ", &element, "\n");
    }
    out.push_str("  </office:meta>\n</office:document-meta>");
    out
}

/// Joins the parts of an ODT package into one flat document, as Pandoc does.
/// The root has the attributes and namespace declarations of all parts in
/// the order of their names. The sections of `content.xml` come first in
/// each section, then the elements of the same section in `styles.xml`.
pub(super) fn flat_document(content: XmlElement, styles: &XmlElement, meta: XmlElement) -> String {
    let mut attributes: Vec<(String, String)> = Vec::new();
    let mut put_if_absent = |k: String, v: String| {
        if !attributes.iter().any(|(existing, _)| existing == &k) {
            attributes.push((k, v));
        }
    };
    for root in [&content, styles, &meta] {
        for (prefix, uri) in &root.ns_decls {
            let name = prefix.as_ref().map_or_else(
                || "xmlns".to_owned(),
                |prefix| weavon_data::concat2("xmlns:", prefix),
            );
            put_if_absent(name, uri.to_string());
        }
        for (name, value) in &root.attrs {
            put_if_absent(qualified_name(name), value.to_string());
        }
    }
    let office = content
        .name
        .prefix
        .as_ref()
        .map(|prefix| prefix.to_string())
        .or_else(|| {
            attributes.iter().find_map(|(name, uri)| {
                name.strip_prefix("xmlns:")
                    .filter(|_| uri == OFFICE)
                    .map(str::to_owned)
            })
        })
        .unwrap_or_else(|| {
            if !attributes.iter().any(|(k, _)| k == "xmlns:odf") {
                attributes.push(("xmlns:odf".into(), OFFICE.into()));
            }
            "odf".into()
        });
    let mime_key = weavon_data::concat2(&office, ":mimetype");
    if !attributes.iter().any(|(k, _)| k == &mime_key) {
        attributes.push((mime_key, MIME.into()));
    }
    attributes.sort_cold_by(|a, b| a.0.cmp(&b.0));
    let root = match &content.name.prefix {
        Some(prefix) => weavon_data::concat2(prefix, ":document"),
        None => "document".into(),
    };

    let section = |root: &XmlElement, name: &str| {
        root.elements()
            .find(|element| is_el(element, OFFICE, name))
            .cloned()
    };
    let mut sections = vec![
        meta.elements()
            .find(|element| is_el(element, OFFICE, "meta"))
            .cloned(),
    ];
    for name in [
        "font-face-decls",
        "styles",
        "automatic-styles",
        "master-styles",
    ] {
        sections.push(match (section(&content, name), section(styles, name)) {
            (Some(mut generated), Some(inherited)) => {
                let fonts: HashSet<String> = generated
                    .elements()
                    .filter_map(|font| font.attr(STYLE, "name").map(str::to_owned))
                    .collect();
                generated.children.extend(
                    inherited
                        .elements()
                        .filter(|element| {
                            name != "font-face-decls"
                                || element
                                    .attr(STYLE, "name")
                                    .is_none_or(|font| !fonts.contains(font))
                        })
                        .cloned()
                        .map(XmlNode::Element),
                );
                Some(generated)
            }
            (generated, inherited) => generated.or(inherited),
        });
    }
    let merged = [
        "meta",
        "font-face-decls",
        "styles",
        "automatic-styles",
        "master-styles",
    ];
    let rest = content
        .elements()
        .filter(|element| !merged.iter().any(|name| is_el(element, OFFICE, name)))
        .cloned()
        .map(Some);

    let mut out = weavon_data::concat3(show::DECLARATION, "<", &root);
    for (name, value) in &attributes {
        weavon_data::push3(&mut out, " ", name, "=\"");
        show::escape(&mut out, value);
        out.push('"');
    }
    out.push('>');
    for element in sections.into_iter().chain(rest).flatten() {
        show::element(&mut out, &element);
    }
    weavon_data::push3(&mut out, "</", &root, ">");
    out
}

fn qualified_name(name: &xml::QName) -> String {
    match &name.prefix {
        Some(prefix) => weavon_data::concat3(prefix, ":", &(name.local)),
        None => name.local.to_string(),
    }
}

pub(super) fn document_language(meta: &Meta, context: &mut Context) -> Option<Lang> {
    let value = meta.0.get("lang").and_then(meta_text)?;
    match parse_lang(&value) {
        Ok(lang) => Some(lang),
        Err(_) => {
            context.report(LogMessage::InvalidLang(weavon_core::shared::text_owned(
                value,
            )));
            None
        }
    }
}

fn localize_styles(element: &mut xml::XmlElement, lang: &Lang) {
    if is_el(element, STYLE, "text-properties") {
        for (name, value) in &mut element.attrs {
            if name.ns.as_deref() == Some(ns::FO) {
                match name.local.as_str() {
                    "language" => value.replace_range(.., &lang.language),
                    "country" => value.replace_range(.., lang.region.as_deref().unwrap_or("")),
                    _ => {}
                }
            }
        }
    }
    for child in &mut element.children {
        if let XmlNode::Element(child) = child {
            localize_styles(child, lang);
        }
    }
}

pub(super) fn styles_xml(
    reference: Option<Vec<u8>>,
    options: &WriterOptions,
    lang: Option<&Lang>,
    context: &Context,
) -> Result<String> {
    let reference = reference
        .map(String::from_utf8)
        .transpose()
        .map_err(|error| Error::Xml {
            file: weavon_core::shared::text_from("'styles.xml'"),
            message: weavon_core::shared::text_owned(error.to_string()),
        })?;
    let additions = extra_styles(options);
    if let Some(reference) = reference {
        let mut root = parse_reference_xml(&reference, "styles.xml", context)?.root;
        if let Some(lang) = lang {
            localize_styles(&mut root, lang);
        }
        let index =
            match root.children.iter().position(
                |node| matches!(node, XmlNode::Element(el) if is_el(el, OFFICE, "styles")),
            ) {
                Some(index) => index,
                None => {
                    let root_xml =
                        weavon_data::concat3("<office:styles xmlns:office=\"", OFFICE, "\" />");
                    root.children.insert(
                        0,
                        XmlNode::Element(parse_xml(&root_xml, "styles.xml", context)?.root),
                    );
                    0
                }
            };
        if let Some(XmlNode::Element(styles)) = root.children.get_mut(index) {
            // Pandoc appends the styles also when the reference has a style
            // of the same name.
            for definition in additions {
                let definition = definition.replacen(
                    "<style:style",
                    &weavon_data::concat5(
                        "<style:style xmlns:style=\"",
                        STYLE,
                        "\" xmlns:fo=\"",
                        ns::FO,
                        "\"",
                    ),
                    1,
                );
                let mut element = parse_xml(&definition, "styles.xml", context)?.root;
                // The declarations only serve the parse: the root of the
                // reference declares these prefixes.
                element.ns_decls.clear();
                styles.children.push(XmlNode::Element(element));
            }
        }
        let mut out = show::DECLARATION.to_owned();
        show::element(&mut out, &root);
        return Ok(out);
    }

    let mut out = default_styles(lang, context.compat_mode().is_native());
    for style in additions {
        out.push_str(&style);
    }
    out.push_str(weavon_data::cold::get(weavon_data::cold::ODT_STYLES_TAIL));
    Ok(out)
}

fn default_styles(lang: Option<&Lang>, native: bool) -> String {
    let language = lang.map_or_else(String::new, |lang| attribute("fo:language", &lang.language));
    let mut default_block = String::new();
    if native || lang.is_some() {
        let country = lang.map_or_else(String::new, |lang| {
            attribute("fo:country", lang.region.as_deref().unwrap_or(""))
        });
        let (paragraph, typography) = if native {
            (
                r#"<style:paragraph-properties fo:line-height="128%" fo:margin-bottom="0.16in" />"#,
                r##" fo:font-family="Carlito" fo:font-size="11pt" fo:color="#233546""##,
            )
        } else {
            ("", "")
        };
        weavon_data::push_slices(
            &mut default_block,
            &[
                "<style:default-style style:family=\"paragraph\">",
                paragraph,
                "<style:text-properties",
                &language,
                &country,
                typography,
                " /></style:default-style>",
            ],
        );
    }
    let template = weavon_data::cold::get(if native {
        weavon_data::cold::ODT_STYLES_NATIVE
    } else {
        weavon_data::cold::ODT_STYLES_COMPAT
    });
    template
        .replace("{{DEFAULT}}", &default_block)
        .replace("{{LANG}}", &language)
}

/// Returns the styles that Pandoc adds to `styles.xml`: one text style for
/// each token type, in this order, when highlighting is on.
fn extra_styles(options: &WriterOptions) -> Vec<String> {
    let mut styles = Vec::new();
    let palette = options
        .highlight_theme
        .as_ref()
        .and_then(|file| std::str::from_utf8(&file.bytes).ok())
        .and_then(|value| Style::from_json(value).ok())
        .or_else(|| options.highlight_style.as_deref().and_then(Style::builtin));
    if let Some(palette) = palette {
        for kind in TokenType::ALL {
            let name = weavon_data::concat2(kind.name(), "Tok");
            let style = palette.token_styles.get(&kind).copied().unwrap_or_default();
            let mut props = String::new();
            if let Some(color) = style.color.or(palette.default_color) {
                weavon_data::push3(&mut props, " fo:color=\"", &color.to_string(), "\"");
            }
            if let Some(color) = style.background {
                weavon_data::push3(
                    &mut props,
                    " fo:background-color=\"",
                    &color.to_string(),
                    "\"",
                );
            }
            if style.italic {
                props.push_str(" fo:font-style=\"italic\"");
            }
            if style.bold {
                props.push_str(" fo:font-weight=\"bold\"");
            }
            if style.underline {
                props.push_str(" style:text-underline-style=\"solid\"");
            }
            styles.push(weavon_data::concat5(
                "<style:style style:name=\"",
                &name,
                "\" style:family=\"text\"><style:text-properties",
                &props,
                " /></style:style>",
            ));
        }
    }
    styles
}

fn iso_time(unix_seconds: i64) -> String {
    let (year, month, day) = civil_date(unix_seconds.div_euclid(86_400));
    let seconds = unix_seconds.rem_euclid(86_400) as u64;
    weavon_data::iso_datetime(year, month, day, seconds)
}

/// Returns the child elements of `office:meta`.
fn metadata(meta: &Meta, timestamp: i64) -> Vec<String> {
    let mut out = vec![weavon_data::concat3(
        "<meta:generator>Pandoc/",
        weavon_core::PANDOC_VERSION,
        "</meta:generator>",
    )];
    for (field, tag) in [
        ("title", "dc:title"),
        ("description", "dc:description"),
        ("subject", "dc:subject"),
        ("keywords", "meta:keyword"),
        ("lang", "dc:language"),
        ("author", "meta:initial-creator"),
        ("author", "dc:creator"),
    ] {
        let value = meta
            .0
            .get(field)
            .map(|field_value| match field_value {
                MetaValue::MetaList(values) if field == "keywords" => values
                    .iter()
                    .map(keyword_text)
                    .collect::<Vec<_>>()
                    .join(", "),
                _ if field == "keywords" => String::new(),
                MetaValue::MetaList(values) => values
                    .iter()
                    .filter_map(meta_text)
                    .collect::<Vec<_>>()
                    .join(if field == "author" { "; " } else { ", " }),
                _ => meta_text(field_value).unwrap_or_default(),
            })
            .unwrap_or_default();
        if field != "lang" || !value.is_empty() {
            out.push(weavon_data::concat_slices(&[
                "<",
                tag,
                ">",
                &escaped(&value),
                "</",
                tag,
                ">",
            ]));
        }
    }
    let date = iso_time(timestamp);
    out.push(weavon_data::concat3(
        "<meta:creation-date>",
        &date,
        "</meta:creation-date>",
    ));
    out.push(weavon_data::concat3("<dc:date>", &date, "</dc:date>"));
    for (name, value) in &meta.0 {
        if weavon_ast::is_name!(
            name.as_str(),
            "title" | "description" | "subject" | "keywords" | "lang" | "author"
        ) {
            continue;
        }
        if let Some(value) = meta_text(value) {
            out.push(weavon_data::concat5(
                "<meta:user-defined meta:name=\"",
                &escaped(name),
                "\" meta:value-type=\"string\">",
                &escaped(&value),
                "</meta:user-defined>",
            ));
        }
    }
    out
}

/// Pandoc writes only the text of `MetaInlines` and `MetaBlocks` keywords,
/// and keeps an empty place in the list for each other item.
fn keyword_text(value: &MetaValue) -> String {
    match value {
        MetaValue::MetaInlines(_) | MetaValue::MetaBlocks(_) => {
            meta_text(value).unwrap_or_default()
        }
        _ => String::new(),
    }
}

pub(super) fn meta_text(value: &MetaValue) -> Option<String> {
    match value {
        MetaValue::MetaString(value) => Some(value.to_string()),
        MetaValue::MetaBool(value) => Some(value.to_string()),
        MetaValue::MetaInlines(value) => Some((stringify(value)).into_string()),
        MetaValue::MetaBlocks(value) => {
            Some((weavon_core::shared::stringify_blocks(value)).into_string())
        }
        _ => None,
    }
}
