#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "each test file uses a part of the helpers, and a failed step stops the test"
)]

use std::path::{Path, PathBuf};

use weavon_archive::zip::{Archive, ArchiveLimits, ArchiveWriter};
use weavon_ast::{Block, Inline, Pandoc, walk::query_inlines};
use weavon_core::shared::{stringify, stringify_blocks};
use weavon_core::{Context, Reader, ReaderOptions, TrackChanges};

pub(crate) const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

const NAMESPACES: &str = concat!(
    r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
    r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
    r#"xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" "#,
    r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" "#,
    r#"mc:Ignorable="w14""#,
);

const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

const WHITE_PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xFF, 0xFF, 0xFF,
    0x7F, 0x00, 0x09, 0xFB, 0x03, 0xFD, 0xE3, 0x55, 0xF2, 0x9C, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

const FIXED_PAST_TIME: i64 = 1_767_323_046;

#[derive(Debug, Clone, Copy)]
pub(crate) enum Story<'a> {
    Header(&'a str),
    Footer(&'a str),
    Footnotes(&'a str),
    Endnotes(&'a str),
}

struct StoryPart {
    path: String,
    root: &'static str,
    type_name: &'static str,
}

impl Story<'_> {
    fn part(&self, number: usize) -> StoryPart {
        let (path, root, type_name) = match self {
            Story::Header(_) => (format!("word/header{number}.xml"), "hdr", "header"),
            Story::Footer(_) => (format!("word/footer{number}.xml"), "ftr", "footer"),
            Story::Footnotes(_) => ("word/footnotes.xml".into(), "footnotes", "footnotes"),
            Story::Endnotes(_) => ("word/endnotes.xml".into(), "endnotes", "endnotes"),
        };
        StoryPart {
            path,
            root,
            type_name,
        }
    }

    fn body(&self) -> &str {
        match self {
            Story::Header(body)
            | Story::Footer(body)
            | Story::Footnotes(body)
            | Story::Endnotes(body) => body,
        }
    }
}

pub(crate) fn docx(body: &str, stories: &[Story<'_>]) -> Vec<u8> {
    let mut overrides = vec![
        (
            "/word/document.xml".to_owned(),
            format!("{MAIN}.document.main+xml"),
        ),
        ("/word/styles.xml".to_owned(), format!("{MAIN}.styles+xml")),
        (
            "/word/numbering.xml".to_owned(),
            format!("{MAIN}.numbering+xml"),
        ),
        (
            "/word/theme/theme1.xml".to_owned(),
            "application/vnd.openxmlformats-officedocument.theme+xml".to_owned(),
        ),
        (
            "/docProps/core.xml".to_owned(),
            "application/vnd.openxmlformats-package.core-properties+xml".to_owned(),
        ),
    ];
    let mut relationships = vec![
        (
            "rId1".to_owned(),
            "styles".to_owned(),
            "styles.xml".to_owned(),
        ),
        (
            "rId2".to_owned(),
            "numbering".to_owned(),
            "numbering.xml".to_owned(),
        ),
        (
            "rId3".to_owned(),
            "theme".to_owned(),
            "theme/theme1.xml".to_owned(),
        ),
        (
            "rId4".to_owned(),
            "image".to_owned(),
            "media/image1.png".to_owned(),
        ),
    ];
    let mut references = String::new();
    let mut parts = Vec::new();
    let (mut headers, mut footers) = (0, 0);
    for story in stories {
        let number = match story {
            Story::Header(_) => {
                headers += 1;
                headers
            }
            Story::Footer(_) => {
                footers += 1;
                footers
            }
            Story::Footnotes(_) | Story::Endnotes(_) => 0,
        };
        let StoryPart {
            path,
            root,
            type_name,
        } = story.part(number);
        let id = format!("rId{}", relationships.len() + 1);
        if matches!(story, Story::Header(_) | Story::Footer(_)) {
            let kind = ["default", "first", "even"]
                .get(number - 1)
                .copied()
                .unwrap_or("default");
            references.push_str(&format!(
                r#"<w:{type_name}Reference w:type="{kind}" r:id="{id}"/>"#
            ));
        }
        overrides.push((format!("/{path}"), format!("{MAIN}.{type_name}+xml")));
        relationships.push((
            id,
            type_name.to_owned(),
            path.trim_start_matches("word/").to_owned(),
        ));
        parts.push((path, xml_part(root, story.body())));
    }
    let document = xml_part(
        "document",
        &format!(
            r#"<w:body>{body}<w:sectPr>{references}<w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body>"#
        ),
    );
    let mut writer = ArchiveWriter::new();
    let mut deflated = |name: &str, bytes: &[u8]| {
        writer
            .write_deflated_with_time(name, bytes, Some(FIXED_PAST_TIME))
            .unwrap();
    };
    deflated("[Content_Types].xml", content_types(&overrides).as_bytes());
    deflated("_rels/.rels", package_relationships().as_bytes());
    deflated("word/document.xml", document.as_bytes());
    deflated(
        "word/_rels/document.xml.rels",
        relationship_part(&relationships).as_bytes(),
    );
    deflated("word/styles.xml", STYLES.as_bytes());
    deflated("word/numbering.xml", xml_part("numbering", "").as_bytes());
    deflated("word/theme/theme1.xml", THEME.as_bytes());
    for (path, xml) in &parts {
        deflated(path, xml.as_bytes());
    }
    deflated("docProps/core.xml", CORE.as_bytes());
    writer
        .write_stored_with_time(
            "word/media/image1.png",
            WHITE_PIXEL_PNG,
            Some(FIXED_PAST_TIME),
        )
        .unwrap();
    writer.finish().unwrap()
}

pub(crate) fn paragraph(para_id: &str, text: &str) -> String {
    format!(
        r#"<w:p w14:paraId="{para_id}" w14:textId="77777777"><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
    )
}

pub(crate) fn text_box_paragraph(para_id: &str, text: &str, inner: &str) -> String {
    format!(
        concat!(
            r#"<w:p w14:paraId="{}" w14:textId="77777777"><w:r><w:t xml:space="preserve">{}</w:t></w:r>"#,
            r#"<w:r><w:pict><v:shape xmlns:v="urn:schemas-microsoft-com:vml" style="width:100pt;height:50pt">"#,
            r#"<v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>"#,
        ),
        para_id, text, inner
    )
}

pub(crate) fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ArchiveWriter::new();
    for (name, bytes) in entries {
        writer
            .write_deflated_with_time(name, bytes, Some(FIXED_PAST_TIME))
            .unwrap();
    }
    writer.finish().unwrap()
}

pub(crate) fn xml_part(root: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<w:{root} {NAMESPACES}>{body}</w:{root}>"#,
        "\r\n"
    )
}

pub(crate) fn content_types(overrides: &[(String, String)]) -> String {
    let mut xml = String::from(concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
        r#"<Default Extension="xml" ContentType="application/xml"/>"#,
        r#"<Default Extension="png" ContentType="image/png"/>"#,
    ));
    for (name, content_type) in overrides {
        xml.push_str(&format!(
            r#"<Override PartName="{name}" ContentType="{content_type}"/>"#
        ));
    }
    xml.push_str("</Types>");
    xml
}

fn package_relationships() -> String {
    relationship_part(&[
        (
            "rId1".to_owned(),
            "officeDocument".to_owned(),
            "word/document.xml".to_owned(),
        ),
        (
            "rId2".to_owned(),
            "../package/2006/relationships/metadata/core-properties".to_owned(),
            "docProps/core.xml".to_owned(),
        ),
    ])
}

pub(crate) fn relationship_part(relationships: &[(String, String, String)]) -> String {
    let mut xml = String::from(concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    ));
    for (id, kind, target) in relationships {
        let kind = match kind.strip_prefix("../") {
            Some(full) => format!("http://schemas.openxmlformats.org/{full}"),
            None => format!("{RELATIONSHIPS}/{kind}"),
        };
        xml.push_str(&format!(
            r#"<Relationship Id="{id}" Type="{kind}" Target="{target}"/>"#
        ));
    }
    xml.push_str("</Relationships>");
    xml
}

const STYLES: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
    r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
    r#"<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:tblPr><w:tblBorders>"#,
    r#"<w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#,
    r#"<w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#,
    r#"</w:tblBorders></w:tblPr></w:style></w:styles>"#,
);

const THEME: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office Theme">"#,
    r#"<a:themeElements><a:clrScheme name="Office"/><a:fontScheme name="Office"/>"#,
    r#"<a:fmtScheme name="Office"/></a:themeElements></a:theme>"#,
);

const CORE: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" "#,
    r#"xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Edit fixture</dc:title></cp:coreProperties>"#,
);

pub(crate) fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/edit")
        .join(name)
}

pub(crate) fn fixture(name: &str) -> Vec<u8> {
    let path = fixture_path(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

pub(crate) fn check_fixtures(fixtures: &[(&str, Vec<u8>)]) {
    let update = std::env::var_os("WEAVON_UPDATE_SNAPSHOTS").is_some();
    for (name, bytes) in fixtures {
        if update {
            let path = fixture_path(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
        }
        assert!(
            fixture(name) == *bytes,
            "tests/data/edit/{name} is not the output of its builder. Run the test with WEAVON_UPDATE_SNAPSHOTS=1 to write it again"
        );
    }
}

pub(crate) fn read_docx_with(bytes: &[u8], mode: TrackChanges) -> Pandoc {
    let Some(Reader::Binary(reader)) = weavon_docx::reader("docx") else {
        panic!("the DOCX reader is a binary reader");
    };
    let mut options = ReaderOptions::default();
    options.track_changes = mode;
    reader.read(bytes, &options, &mut Context::pure()).unwrap()
}

pub(crate) fn block_texts(document: &Pandoc) -> Vec<String> {
    document
        .blocks
        .iter()
        .map(|block| stringify_blocks(std::slice::from_ref::<Block>(block)).to_string())
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub(crate) class: String,
    pub(crate) attributes: Vec<(String, String)>,
    pub(crate) text: String,
}

pub(crate) fn spans(document: &Pandoc) -> Vec<Span> {
    let mut spans = Vec::new();
    query_inlines(document, |inline| {
        if let Inline::Span(span) = inline {
            let (attr, content) = &**span;
            spans.push(Span {
                class: attr.classes.join(" "),
                attributes: attr
                    .attributes
                    .iter()
                    .map(|(key, value)| (key.to_string(), value.to_string()))
                    .collect(),
                text: stringify(content).to_string(),
            });
        }
    });
    spans
}

pub(crate) fn entry_text(bytes: &[u8], path: &str) -> String {
    let data = Archive::open(bytes, ArchiveLimits::default())
        .unwrap()
        .read(path)
        .unwrap()
        .unwrap_or_else(|| panic!("the package has no {path}"));
    String::from_utf8(data).unwrap()
}

pub(crate) fn assert_copies(
    source: &[u8],
    output: &[u8],
    modified: &[String],
    added: &[String],
) -> usize {
    let limits = ArchiveLimits::default();
    let old = Archive::open(source, limits).unwrap();
    let new = Archive::open(output, limits).unwrap();
    assert_eq!(old.len() + added.len(), new.len());
    let mut copies = 0;
    for at in 0..old.len() {
        let (a, b) = (old.raw_entry(at).unwrap(), new.raw_entry(at).unwrap());
        assert_eq!(a.name(), b.name());
        let name = String::from_utf8(a.name().to_vec()).unwrap();
        if modified.contains(&name) {
            assert_ne!(a.data(), b.data(), "{name} is a modified part");
            continue;
        }
        assert_eq!(a.local_header(), b.local_header(), "local header of {name}");
        assert_eq!(a.data(), b.data(), "data of {name}");
        assert_eq!(
            a.data_descriptor(),
            b.data_descriptor(),
            "descriptor of {name}"
        );
        copies += 1;
    }
    let names: Vec<String> = (old.len()..new.len())
        .map(|at| String::from_utf8(new.raw_entry(at).unwrap().name().to_vec()).unwrap())
        .collect();
    assert_eq!(names, added);
    copies
}
