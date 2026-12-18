use weavon_archive::xml::escape_xml_text_apos;
use weavon_ast::{MetaValue, Pandoc};

use super::super::reference::{DECLARATION, Reference, relationship, with_declaration};
use super::meta_value;

const CORE: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";

const CUSTOM: &str = "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties";

/// Adds the document properties as Pandoc does: new `core.xml` and
/// `custom.xml` parts, the `app.xml` part of the reference when it has one,
/// and new package relationships.
pub(super) fn add(reference: &mut Reference, doc: &Pandoc, stamp: i64, count: usize) {
    const APP: &str = "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships/metadata";
    if !reference.parts.contains_key("docProps/app.xml") {
        let app = weavon_data::concat5(
            "<Properties xmlns=\"",
            APP,
            "\"><Application>Weavon</Application><Slides>",
            &weavon_data::usize_str(count),
            "</Slides></Properties>",
        );
        reference.parts.insert(
            "docProps/app.xml".into(),
            with_declaration(app).into_bytes(),
        );
    }
    for (path, mime, xml) in [
        (
            "docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
            core(doc, stamp),
        ),
        (
            "docProps/custom.xml",
            "application/vnd.openxmlformats-officedocument.custom-properties+xml",
            custom(doc),
        ),
    ] {
        if path != "docProps/core.xml"
            || !reference.from_shadow
            || !doc.meta.0.is_empty()
            || !reference.parts.contains_key(path)
        {
            reference.parts.insert(path.into(), xml.into_bytes());
        }
        reference.overrides.insert(path.into(), mime.into());
    }
    reference.overrides.insert(
        "docProps/app.xml".into(),
        "application/vnd.openxmlformats-officedocument.extended-properties+xml".into(),
    );
    let main = reference.main_path.clone();
    let mut rels = vec![
        relationship(1, "officeDocument", &main, false),
        relationship(2, "core-properties", "docProps/core.xml", false),
        relationship(3, "extended-properties", "docProps/app.xml", false),
        relationship(4, "custom-properties", "docProps/custom.xml", false),
    ];
    // Pandoc gives both property parts the package metadata type.
    for rel in &mut rels[1..3] {
        if let Some((_, kind)) = rel.kind.rsplit_once('/') {
            rel.kind = weavon_core::shared::text_owned(weavon_data::concat3(PACKAGE, "/", kind));
        }
    }
    reference.root_rels = rels;
}

fn core(doc: &Pandoc, stamp: i64) -> String {
    let mut out = weavon_data::concat4(
        DECLARATION,
        "<cp:coreProperties xmlns:cp=\"",
        CORE,
        "\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:dcmitype=\"http://purl.org/dc/dcmitype/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">",
    );
    for (key, tag, optional, separator) in [
        ("title", "dc:title", false, " "),
        ("author", "dc:creator", false, "; "),
        ("description", "dc:description", true, " "),
        ("lang", "dc:language", true, " "),
        ("subject", "dc:subject", true, " "),
        ("keywords", "cp:keywords", false, ", "),
    ] {
        if optional && doc.meta.get(key).is_none() {
            continue;
        }
        weavon_data::push3(&mut out, "<", tag, ">");
        escape_xml_text_apos(&meta_value(doc, key, separator), &mut out);
        weavon_data::push3(&mut out, "</", tag, ">");
    }
    let date = iso_time(stamp);
    weavon_data::push_slices(
        &mut out,
        &[
            "<dcterms:created xsi:type=\"dcterms:W3CDTF\">",
            &date,
            "</dcterms:created><dcterms:modified xsi:type=\"dcterms:W3CDTF\">",
            &date,
            "</dcterms:modified></cp:coreProperties>",
        ],
    );
    out
}

/// Writes each metadata field that `core.xml` does not hold as a custom
/// property, as Pandoc does.
fn custom(doc: &Pandoc) -> String {
    let mut out = weavon_data::concat4(
        DECLARATION,
        "<Properties xmlns=\"",
        CUSTOM,
        "\" xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\"",
    );
    let fields: Vec<_> = doc
        .meta
        .0
        .keys()
        .filter(|name| {
            !weavon_ast::is_name!(
                name.as_str(),
                "title" | "author" | "description" | "lang" | "subject" | "keywords"
            )
        })
        .collect();
    if fields.is_empty() {
        out.push_str(" />");
        return out;
    }
    out.push('>');
    for (index, name) in fields.into_iter().enumerate() {
        weavon_data::push_wrap_u64(
            &mut out,
            "<property fmtid=\"{D5CDD505-2E9C-101B-9397-08002B2CF9AE}\" pid=\"",
            (index + 2) as u64,
            "\" name=\"",
        );
        escape_xml_text_apos(name, &mut out);
        out.push_str(r#""><vt:lpwstr>"#);
        let value = match doc.meta.get(name) {
            Some(MetaValue::MetaList(_) | MetaValue::MetaMap(_)) => String::new(),
            Some(MetaValue::MetaBool(true)) => "True".into(),
            Some(MetaValue::MetaBool(false)) => "False".into(),
            _ => meta_value(doc, name, " "),
        };
        escape_xml_text_apos(&value, &mut out);
        out.push_str("</vt:lpwstr></property>");
    }
    out.push_str("</Properties>");
    out
}

fn iso_time(seconds: i64) -> String {
    let (year, month, day) = weavon_core::shared::civil_date(seconds.div_euclid(86_400));
    let time = seconds.rem_euclid(86_400) as u64;
    weavon_data::iso_datetime(year, month, day, time)
}
