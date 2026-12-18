//! Native EPUB output that EPUBCheck accepts: a BCP 47 language under the C
//! locale, a title and navigation text for an untitled document, no heading
//! that the source does not have, and one element for each identifier.

use weavon_archive::xml::{self, XmlLimits, XmlOptions};
use weavon_archive::zip::{Archive, ArchiveLimits};
use weavon_ast::{Attr, Block, Inline, MetaValue, Pandoc};
use weavon_core::{CompatMode, Context, FormatSpec, PureHost, ReaderOptions, WriterOptions};

struct Book {
    zip: Vec<u8>,
}

impl Book {
    fn part(&self, name: &str) -> String {
        let mut zip = Archive::open(&self.zip, ArchiveLimits::default()).unwrap();
        let bytes = zip.read(&format!("EPUB/{name}")).unwrap().unwrap();
        let text = String::from_utf8(bytes).unwrap();
        if let Err(error) = xml::parse(&text, &XmlLimits::default(), XmlOptions::default()) {
            panic!("{name} is not XML: {error:?}");
        }
        let ids: Vec<&str> = text
            .split(" id=\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        for (index, id) in ids.iter().enumerate() {
            assert!(!ids[..index].contains(id), "{name} repeats the id {id}");
        }
        text
    }
}

fn empty_anchors(page: &str) -> usize {
    page.split("<a ")
        .skip(1)
        .filter(|rest| rest.split('>').next().is_some_and(|tag| tag.ends_with('/')))
        .count()
}

fn write(doc: &Pandoc, mode: CompatMode, lang: Option<&str>, input: Option<&str>) -> Book {
    let mut host = PureHost::default();
    if let Some(lang) = lang {
        host.environment.insert("LANG".into(), lang.into());
    }
    let mut context = Context::new(Box::new(host));
    context.set_compat_mode(mode);
    context.state.input_files = input.into_iter().map(Into::into).collect();
    let mut options = WriterOptions::default();
    options.native_features = mode.is_native();
    let zip = super::writer("epub3")
        .unwrap()
        .write(doc, &options, &mut context)
        .unwrap()
        .into_bytes();
    Book { zip }
}

fn native(doc: &Pandoc) -> Book {
    write(
        doc,
        CompatMode::Native,
        Some("C.UTF-8"),
        Some("notes/report.md"),
    )
}

fn para(text: &str) -> Block {
    Block::Para(vec![Inline::Str(text.into())])
}

fn heading(id: &str, text: &str) -> Block {
    let inlines = if text.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Str(text.into())]
    };
    Block::header(1, Attr::new(id, Vec::new(), Vec::new()), inlines)
}

fn titled(title: &str, blocks: Vec<Block>) -> Pandoc {
    let mut doc = Pandoc {
        blocks,
        ..Pandoc::default()
    };
    doc.meta
        .insert("title", MetaValue::MetaString(title.into()));
    doc
}

#[test]
fn native_mode_writes_separate_publication_languages() {
    let mut doc = titled("Travel phrases", vec![para("Good morning.")]);
    doc.meta.insert(
        "language",
        MetaValue::MetaList(
            ["en", "fr-CA"]
                .map(|tag| MetaValue::MetaString(tag.into()))
                .to_vec(),
        ),
    );
    let package = native(&doc).part("content.opf");
    let primary = package.find("<dc:language>en</dc:language>").unwrap();
    let secondary = package.find("<dc:language>fr-CA</dc:language>").unwrap();
    assert!(primary < secondary, "{package}");
    assert!(package.contains("xml:lang=\"en\""), "{package}");

    doc.meta.insert("lang", MetaValue::MetaString("de".into()));
    let package = native(&doc).part("content.opf");
    assert!(
        package.contains("<dc:language>de</dc:language>"),
        "{package}"
    );
    assert_eq!(package.matches("<dc:language>").count(), 1);
}

#[test]
fn native_mode_gives_a_language_tag_for_the_c_locale() {
    let doc = Pandoc {
        blocks: vec![para("Text.")],
        ..Pandoc::default()
    };
    for (lang, expected) in [
        (None, "en-US"),
        (Some(""), "en-US"),
        (Some("C"), "en-US"),
        (Some("C.UTF-8"), "en-US"),
        (Some("POSIX"), "en-US"),
        (Some("de_DE.UTF-8"), "de-DE"),
        (Some("sr_RS@latin"), "sr-RS"),
    ] {
        let package = write(&doc, CompatMode::Native, lang, None).part("content.opf");
        assert!(
            package.contains(&format!("<dc:language>{expected}</dc:language>")),
            "{lang:?}: {package}"
        );
        assert!(package.contains(&format!("xml:lang=\"{expected}\"")));
    }

    let compat = write(&doc, CompatMode::Pandoc3_14, Some("C.UTF-8"), None).part("content.opf");
    assert!(compat.contains("<dc:language>C</dc:language>"), "{compat}");

    let mut french = doc.clone();
    french
        .meta
        .insert("lang", MetaValue::MetaString("fr-CA".into()));
    let package = native(&french).part("content.opf");
    assert!(
        package.contains("<dc:language>fr-CA</dc:language>"),
        "{package}"
    );
}

#[test]
fn native_mode_names_an_untitled_book_after_its_source_file() {
    let doc = Pandoc {
        blocks: vec![para("Only text.")],
        ..Pandoc::default()
    };
    let book = native(&doc);
    let package = book.part("content.opf");
    assert!(
        package.contains("<dc:title id=\"epub-title-1\">report</dc:title>"),
        "{package}"
    );
    let nav = book.part("nav.xhtml");
    assert!(
        nav.contains("<li id=\"toc-li-1\"><a href=\"text/ch001.xhtml\">report</a></li>"),
        "{nav}"
    );
    assert_eq!(empty_anchors(&nav), 0, "{nav}");
    let ncx = book.part("toc.ncx");
    assert!(!ncx.contains("<text></text>"), "{ncx}");
    let chapter = book.part("text/ch001.xhtml");
    assert!(!chapter.contains("<h1"), "{chapter}");
    assert!(chapter.contains("<p>Only text.</p>"), "{chapter}");

    let piped = write(&doc, CompatMode::Native, None, None).part("content.opf");
    assert!(piped.contains(">UNTITLED</dc:title>"), "{piped}");

    let compat = write(&doc, CompatMode::Pandoc3_14, None, None);
    assert!(!compat.part("content.opf").contains("<dc:title"));
    assert_eq!(empty_anchors(&compat.part("nav.xhtml")), 1);
}

#[test]
fn native_mode_keeps_the_given_title_metadata() {
    let doc = titled("Field Notes", vec![para("Text.")]);
    let package = native(&doc).part("content.opf");
    assert!(
        package.contains("<dc:title id=\"epub-title-1\">Field Notes</dc:title>"),
        "{package}"
    );
    assert_eq!(package.matches("<dc:title").count(), 1, "{package}");
}

#[test]
fn native_mode_lists_no_heading_without_text() {
    let doc = Pandoc {
        blocks: vec![heading("", ""), para("Text."), heading("", "Two")],
        ..Pandoc::default()
    };
    let nav = native(&doc).part("nav.xhtml");
    assert_eq!(empty_anchors(&nav), 0, "{nav}");
    assert!(
        nav.contains("<a href=\"text/ch002.xhtml#two\">Two</a>"),
        "{nav}"
    );

    let blank = Pandoc {
        blocks: vec![heading("", ""), para("Text.")],
        ..Pandoc::default()
    };
    let nav = native(&blank).part("nav.xhtml");
    assert!(
        nav.contains("<a href=\"text/ch001.xhtml\">report</a>"),
        "{nav}"
    );
}

#[test]
fn native_round_trip_adds_no_heading() {
    let doc = titled(
        "My Book",
        vec![para("Intro."), heading("", "One"), para("Body.")],
    );
    let book = native(&doc);
    let nav = book.part("nav.xhtml");
    assert!(
        nav.contains("<a href=\"text/ch001.xhtml\">My Book</a>"),
        "{nav}"
    );
    assert!(
        nav.contains("<a href=\"text/ch002.xhtml#one\">One</a>"),
        "{nav}"
    );
    assert!(!book.part("text/ch001.xhtml").contains("<h1"));

    let Some(weavon_core::Reader::Binary(reader)) = super::reader("epub") else {
        panic!("EPUB reader missing");
    };
    let mut options = ReaderOptions::default();
    options.extensions = FormatSpec::parse("epub").extensions().unwrap();
    options.native_features = true;
    let mut context = Context::pure();
    context.set_compat_mode(CompatMode::Native);
    let back = reader.read(&book.zip, &options, &mut context).unwrap();
    let mut headings = Vec::new();
    weavon_ast::walk::query_blocks(&back.blocks, |block| {
        if let Block::Header(b) = block {
            headings.push(weavon_core::shared::stringify(&b.2).into_string());
        }
    });
    assert_eq!(headings, ["One"]);
}

#[test]
fn native_mode_gives_the_notes_section_a_free_identifier() {
    let note = Inline::Note(vec![para("A note.")]);
    let doc = titled(
        "Notes",
        vec![
            heading("footnotes", "Footnotes"),
            Block::Para(vec![
                Inline::span(
                    Attr::new("footnotes-1", Vec::new(), Vec::new()),
                    vec![Inline::Str("Claim.".into())],
                ),
                note,
            ]),
        ],
    );
    let chapter = native(&doc).part("text/ch001.xhtml");
    assert!(
        chapter.contains("<section id=\"footnotes\" class=\"level1\">"),
        "{chapter}"
    );
    assert!(
        chapter.contains("<section id=\"footnotes-2\" class=\"footnotes"),
        "{chapter}"
    );

    let compat = write(&doc, CompatMode::Pandoc3_14, None, None);
    let mut zip = Archive::open(&compat.zip, ArchiveLimits::default()).unwrap();
    let chapter = String::from_utf8(zip.read("EPUB/text/ch001.xhtml").unwrap().unwrap()).unwrap();
    assert_eq!(chapter.matches("id=\"footnotes\"").count(), 2, "{chapter}");
}
