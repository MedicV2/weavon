//! Named refusals of three hostile package inputs. These are an XML part that
//! uses an external entity, a ZIP archive that is cut off before its
//! end-of-central-directory record, and a password-protected Office file (an
//! OLE compound file). Native mode names the cause and exits with 64. Compat
//! mode keeps the message and the exit code of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed command or temp file operation stops the test"
)]

mod child_stdin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use weavon_archive::zip::ArchiveWriter;

mod eol;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

struct Work(PathBuf);

impl Work {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weavon-hostile-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> String {
        fs::write(self.0.join(name), bytes).expect("write input");
        name.to_owned()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn weavon(dir: &Path, args: &[&str]) -> Run {
    let out = Command::new(WEAVON)
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .stdin(Stdio::null())
        .output()
        .expect("run weavon");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

const SENTENCE: &str = "The copper lantern marks the harbor.";

fn docx(document: &str) -> Vec<u8> {
    docx_with(document, &[])
}

fn docx_with(document: &str, extra: &[(&str, &str)]) -> Vec<u8> {
    let parts = [
        (
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", document),
    ];
    package(parts.iter().chain(extra))
}

fn package<'a>(parts: impl IntoIterator<Item = &'a (&'a str, &'a str)>) -> Vec<u8> {
    let mut zip = ArchiveWriter::new();
    for (name, text) in parts {
        zip.write_deflated(name, text.as_bytes())
            .expect("write part");
    }
    zip.finish().expect("finish package")
}

fn document(doctype: &str, extra_text: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>{doctype}<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{SENTENCE}</w:t></w:r></w:p><w:p><w:r><w:t>{extra_text}</w:t></w:r></w:p></w:body></w:document>"#
    )
}

const EXTERNAL_DTD: &str =
    r#"<!DOCTYPE w:document [<!ENTITY lol "lol"><!ENTITY xxe SYSTEM "file:///etc/hosts">]>"#;

fn compound_file(streams: &[&str]) -> Vec<u8> {
    const MINOR_VERSION: usize = 0x18;
    const MINI_SECTOR_SHIFT: usize = 0x20;
    const NUMBER_OF_FAT_SECTORS: usize = 0x2C;
    const FIRST_DIRECTORY_SECTOR: usize = 0x30;
    const MINI_STREAM_CUTOFF: usize = 0x38;
    const FIRST_MINI_FAT_SECTOR: usize = 0x3C;
    const NUMBER_OF_MINI_FAT_SECTORS: usize = 0x40;
    const FIRST_DIFAT_SECTOR: usize = 0x44;
    const NUMBER_OF_DIFAT_SECTORS: usize = 0x48;
    const DIFAT: usize = 0x4C;
    const FREE: u32 = 0xFFFF_FFFF;
    const END_OF_CHAIN: u32 = 0xFFFF_FFFE;
    const FAT_SECTOR: u32 = 0xFFFF_FFFD;
    let mut file = vec![0u8; 512 * 3];
    file[..8].copy_from_slice(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1");
    let header: [(usize, u32); 8] = [
        (NUMBER_OF_FAT_SECTORS, 1),
        (FIRST_DIRECTORY_SECTOR, 1),
        (MINI_STREAM_CUTOFF, 0x1000),
        (FIRST_MINI_FAT_SECTOR, END_OF_CHAIN),
        (FIRST_DIFAT_SECTOR, END_OF_CHAIN),
        (DIFAT, 0),
        (NUMBER_OF_MINI_FAT_SECTORS, 0),
        (NUMBER_OF_DIFAT_SECTORS, 0),
    ];
    file[MINOR_VERSION..MINOR_VERSION + 8].copy_from_slice(&[0x3E, 0, 3, 0, 0xFE, 0xFF, 9, 0]);
    file[MINI_SECTOR_SHIFT..MINI_SECTOR_SHIFT + 2].copy_from_slice(&[6, 0]);
    for (at, value) in header {
        file[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for slot in 1..109 {
        let at = DIFAT + slot * 4;
        file[at..at + 4].copy_from_slice(&FREE.to_le_bytes());
    }
    let fat = 512;
    for (index, value) in [FAT_SECTOR, END_OF_CHAIN].into_iter().enumerate() {
        file[fat + index * 4..fat + index * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    for index in 2..128 {
        file[fat + index * 4..fat + index * 4 + 4].copy_from_slice(&FREE.to_le_bytes());
    }
    let names = std::iter::once(("Root Entry", 5u8)).chain(streams.iter().map(|name| (*name, 2)));
    for (index, (name, kind)) in names.enumerate() {
        let entry = 1024 + index * 128;
        let utf16: Vec<u8> = name
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        file[entry..entry + utf16.len()].copy_from_slice(&utf16);
        file[entry + 64..entry + 66].copy_from_slice(&(utf16.len() as u16).to_le_bytes());
        file[entry + 66] = kind;
        // The root holds the first stream as its child, and each stream holds
        // the next one as its right sibling.
        let next = if index < streams.len() {
            index as u32 + 1
        } else {
            FREE
        };
        let (left, right, child) = if index == 0 {
            (FREE, FREE, next)
        } else {
            (FREE, next, FREE)
        };
        for (at, id) in [(0x44, left), (0x48, right), (0x4C, child)] {
            file[entry + at..entry + at + 4].copy_from_slice(&id.to_le_bytes());
        }
    }
    file
}

fn assert_native_refusal(run: &Run, needles: &[&str]) {
    assert_eq!(run.code, 64, "{}", run.stderr);
    assert!(run.stdout.is_empty(), "stdout: {}", run.stdout);
    for needle in needles {
        assert!(
            run.stderr.contains(needle),
            "{needle:?} not in {:?}",
            run.stderr
        );
    }
}

fn assert_compat(run: &Run, code: i32, stderr: &str) {
    assert_eq!((run.code, run.stderr.as_str()), (code, stderr));
    assert!(run.stdout.is_empty(), "stdout: {}", run.stdout);
}

#[test]
fn a_used_external_entity_is_refused_by_name() {
    let work = Work::new("xxe");
    let input = work.write("b5.docx", &docx(&document(EXTERNAL_DTD, "&lol;&xxe;")));

    let native = weavon(&work.0, &[&input, "-t", "plain"]);
    assert_native_refusal(
        &native,
        &["DOCX", "external entity &xxe;", "file:///etc/hosts"],
    );

    let compat = weavon(&work.0, &["--compat=pandoc-3.14", &input, "-t", "plain"]);
    assert_compat(&compat, 63, "couldn't parse docx file: DocxError\n");
}

#[test]
fn an_unused_external_entity_declaration_still_converts() {
    let work = Work::new("xxe-unused");
    let input = work.write("unused.docx", &docx(&document(EXTERNAL_DTD, "&lol;")));
    for mode in [None, Some("--compat=pandoc-3.14")] {
        let mut args = vec![input.as_str(), "-t", "plain"];
        args.extend(mode);
        let run = weavon(&work.0, &args);
        assert_eq!(run.code, 0, "{mode:?}: {}", run.stderr);
        assert_eq!(
            run.stdout,
            eol::native(&format!("{SENTENCE}\n\nlol\n")),
            "{mode:?}"
        );
    }
}

#[test]
fn the_first_declaration_of_an_entity_binds_it_in_native_mode() {
    let work = Work::new("first-binds");
    let external = r#"<!ENTITY xxe SYSTEM "file:///etc/hosts">"#;
    let internal = r#"<!ENTITY xxe "SAFE">"#;
    let external_first = work.write(
        "external-first.docx",
        &docx(&document(
            &format!("<!DOCTYPE w:document [{external}{internal}]>"),
            "&xxe;",
        )),
    );
    let internal_first = work.write(
        "internal-first.docx",
        &docx(&document(
            &format!("<!DOCTYPE w:document [{internal}{external}]>"),
            "&xxe;",
        )),
    );
    let converted = eol::native(&format!("{SENTENCE}\n\nSAFE\n"));

    let native = weavon(&work.0, &[&external_first, "-t", "plain"]);
    assert_native_refusal(
        &native,
        &["DOCX", "external entity &xxe;", "file:///etc/hosts"],
    );
    let native = weavon(&work.0, &[&internal_first, "-t", "plain"]);
    assert_eq!(
        (native.code, native.stdout.as_str()),
        (0, converted.as_str())
    );

    for input in [&external_first, &internal_first] {
        let compat = weavon(&work.0, &["--compat=pandoc-3.14", input, "-t", "plain"]);
        assert_eq!(
            (compat.code, compat.stdout.as_str()),
            (0, converted.as_str()),
            "{input}: {}",
            compat.stderr
        );
    }
}

#[test]
fn a_used_external_parameter_entity_is_refused_by_name() {
    let work = Work::new("parameter");
    let declaration = r#"<!ENTITY % pe SYSTEM "file:///etc/hosts">"#;
    let used = work.write(
        "used.docx",
        &docx(&document(
            &format!("<!DOCTYPE w:document [{declaration} %pe;]>"),
            "ok",
        )),
    );
    let native = weavon(&work.0, &[&used, "-t", "plain"]);
    assert_native_refusal(
        &native,
        &["DOCX", "external entity %pe;", "file:///etc/hosts"],
    );
    let converted = eol::native(&format!("{SENTENCE}\n\nok\n"));
    let compat = weavon(&work.0, &["--compat=pandoc-3.14", &used, "-t", "plain"]);
    assert_eq!(
        (compat.code, compat.stdout.as_str()),
        (0, converted.as_str())
    );

    let unused = work.write(
        "unused.docx",
        &docx(&document(
            &format!("<!DOCTYPE w:document [{declaration}]>"),
            "ok",
        )),
    );
    let external_subset = work.write(
        "subset.docx",
        &docx(&document(
            r#"<!DOCTYPE w:document SYSTEM "file:///etc/hosts">"#,
            "ok",
        )),
    );
    for input in [&unused, &external_subset] {
        let run = weavon(&work.0, &[input, "-t", "plain"]);
        assert_eq!(
            (run.code, run.stdout.as_str()),
            (0, converted.as_str()),
            "{input}"
        );
    }
}

#[test]
fn the_html_reader_skips_an_internal_dtd_subset_in_native_mode() {
    let work = Work::new("html-subset");
    let input = work.write(
        "subset.html",
        b"<!DOCTYPE html [<!ENTITY xxe SYSTEM \"file:///etc/hosts\">]>\n<p>&xxe; text</p>\n",
    );
    let native = weavon(&work.0, &["-f", "html", &input, "-t", "plain"]);
    assert_eq!(
        (native.code, native.stdout.as_str()),
        (0, eol::native("&xxe; text\n").as_str())
    );
    let compat = weavon(
        &work.0,
        &["--compat=pandoc-3.14", "-f", "html", &input, "-t", "plain"],
    );
    assert_eq!(
        (compat.code, compat.stdout.as_str()),
        (0, eol::native("]>\n\n&xxe; text\n").as_str())
    );
}

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const RELS_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// A DOCX with styles, numbering, notes and comments, where the part `hostile`
/// declares the external entity `xxe` and uses it.
fn docx_with_secondary_parts(hostile: &str) -> Vec<u8> {
    let rel = |id: &str, kind: &str, target: &str| {
        format!(r#"<Relationship Id="{id}" Type="{R_NS}/{kind}" Target="{target}"/>"#)
    };
    let link = r#"<w:hyperlink r:id="rIdLink"><w:r><w:t>link</w:t></w:r></w:hyperlink>"#;
    let parts: Vec<(&str, String)> = vec![
        (
            "word/document.xml",
            format!(
                r#"<w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:body><w:p><w:r><w:t>{SENTENCE}</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r><w:commentRangeStart w:id="0"/><w:r><w:t>noted</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r></w:p></w:body></w:document>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="{RELS_NS}">{}{}{}{}{}</Relationships>"#,
                rel("rId1", "styles", "styles.xml"),
                rel("rId2", "numbering", "numbering.xml"),
                rel("rId3", "footnotes", "footnotes.xml"),
                rel("rId4", "endnotes", "endnotes.xml"),
                rel("rId5", "comments", "comments.xml"),
            ),
        ),
        (
            "word/styles.xml",
            format!(
                r#"<w:styles xmlns:w="{W_NS}"><w:style w:type="paragraph" w:styleId="Normal"/></w:styles>"#
            ),
        ),
        (
            "word/numbering.xml",
            format!(r#"<w:numbering xmlns:w="{W_NS}"/>"#),
        ),
        (
            "word/footnotes.xml",
            format!(
                r#"<w:footnotes xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:footnote w:id="1"><w:p>{link}</w:p></w:footnote></w:footnotes>"#
            ),
        ),
        (
            "word/_rels/footnotes.xml.rels",
            format!(
                r#"<Relationships xmlns="{RELS_NS}"><Relationship Id="rIdLink" Type="{R_NS}/hyperlink" Target="https://example.org/" TargetMode="External"/></Relationships>"#
            ),
        ),
        (
            "word/endnotes.xml",
            format!(
                r#"<w:endnotes xmlns:w="{W_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>end</w:t></w:r></w:p></w:endnote></w:endnotes>"#
            ),
        ),
        (
            "word/comments.xml",
            format!(
                r#"<w:comments xmlns:w="{W_NS}"><w:comment w:id="0" w:author="A"><w:p><w:r><w:t>remark</w:t></w:r></w:p></w:comment></w:comments>"#
            ),
        ),
    ];
    let parts: Vec<(&str, String)> = parts
        .into_iter()
        .map(|(name, xml)| {
            let xml = if name == hostile {
                let (head, tail) = xml.split_at(xml.find(' ').expect("the root has attributes"));
                format!(
                    r#"<!DOCTYPE x [<!ENTITY xxe SYSTEM "file:///etc/hosts">]>{head} xmlns:x="urn:x" x:a="&xxe;"{tail}"#
                )
            } else {
                xml
            };
            (name, format!(r#"<?xml version="1.0" encoding="UTF-8"?>{xml}"#))
        })
        .collect();
    let types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#;
    let root = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="{RELS_NS}"><Relationship Id="rId1" Type="{R_NS}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let all: Vec<(&str, &str)> = [
        ("[Content_Types].xml", types),
        ("_rels/.rels", root.as_str()),
    ]
    .into_iter()
    .chain(parts.iter().map(|(name, xml)| (*name, xml.as_str())))
    .collect();
    package(&all)
}

const SECONDARY_PARTS: [&str; 7] = [
    "word/_rels/document.xml.rels",
    "word/styles.xml",
    "word/numbering.xml",
    "word/footnotes.xml",
    "word/_rels/footnotes.xml.rels",
    "word/endnotes.xml",
    "word/comments.xml",
];

#[test]
fn a_used_external_entity_in_each_secondary_docx_part_is_refused_by_name() {
    let work = Work::new("secondary");
    let clean = work.write("clean.docx", &docx_with_secondary_parts(""));
    let run = weavon(&work.0, &[&clean, "-t", "plain"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    for (index, part) in SECONDARY_PARTS.iter().enumerate() {
        let input = work.write(
            &format!("part{index}.docx"),
            &docx_with_secondary_parts(part),
        );
        let native = weavon(&work.0, &[&input, "-t", "plain"]);
        assert_native_refusal(
            &native,
            &["DOCX", "external entity &xxe;", "file:///etc/hosts"],
        );
        let compat = weavon(&work.0, &["--compat=pandoc-3.14", &input, "-t", "plain"]);
        assert_eq!(compat.code, 0, "{part}: {}", compat.stderr);
        assert!(
            compat.stdout.starts_with(SENTENCE),
            "{part}: {}",
            compat.stdout
        );
    }
}

const XML_READERS: [(&str, &str, &str); 4] = [
    (
        "fb2",
        "FB2",
        r#"<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><body><section><p>&xxe;</p></section></body></FictionBook>"#,
    ),
    (
        "jats",
        "JATS",
        "<article><body><p>&xxe;</p></body></article>",
    ),
    (
        "docbook",
        "DocBook",
        "<article><para>&xxe;</para></article>",
    ),
    (
        "opml",
        "OPML",
        r#"<opml version="2.0"><head><title>&xxe;</title></head><body><outline text="a"/></body></opml>"#,
    ),
];

#[test]
fn each_xml_reader_refuses_a_used_external_entity_by_name() {
    let work = Work::new("xml-readers");
    let dtd = r#"<!DOCTYPE x [<!ENTITY xxe SYSTEM "file:///etc/hosts">]>"#;
    for (format, name, body) in XML_READERS {
        let input = work.write(&format!("in.{format}"), format!("{dtd}{body}").as_bytes());
        let native = weavon(&work.0, &["-f", format, &input, "-t", "plain"]);
        assert_native_refusal(
            &native,
            &[&format!("The {name} file uses the external entity &xxe;")],
        );
        let compat = weavon(
            &work.0,
            &["--compat=pandoc-3.14", "-f", format, &input, "-t", "plain"],
        );
        assert_eq!(compat.code, 44, "{format}: {}", compat.stderr);
        assert!(
            compat.stderr.starts_with("Invalid XML:\n")
                && compat.stderr.ends_with(": Unresolved entity &xxe;\n"),
            "{format}: {}",
            compat.stderr
        );
    }
}

#[test]
fn a_malformed_external_identifier_is_not_called_an_external_entity() {
    let work = Work::new("systemx");
    let doctype = r#"<!DOCTYPE w:document [<!ENTITY xxe SYSTEMX "file:///etc/hosts">]>"#;
    let input = work.write("systemx.docx", &docx(&document(doctype, "&xxe;")));
    for mode in [None, Some("--compat=pandoc-3.14")] {
        let mut args = vec![input.as_str(), "-t", "plain"];
        args.extend(mode);
        let run = weavon(&work.0, &args);
        assert_compat(&run, 63, "couldn't parse docx file: DocxError\n");
    }
}

#[test]
fn each_reference_document_gets_the_named_refusal() {
    let work = Work::new("reference");
    let input = work.write("in.md", b"# Slide\n");
    let encrypted = compound_file(&["EncryptionInfo", "EncryptedPackage"]);
    let truncated = cut_off(&docx(&document("", "")));
    for format in ["docx", "odt", "pptx"] {
        let upper = format.to_ascii_uppercase();
        let output = format!("out.{format}");
        for (reference, bytes, cause, pandoc) in [
            (
                format!("locked.{format}"),
                &encrypted,
                "is encrypted with a password",
                "Did not find end of central directory signature",
            ),
            (
                format!("cut.{format}"),
                &truncated,
                "is cut off",
                "not enough bytes",
            ),
        ] {
            work.write(&reference, bytes);
            let args = [
                "-t",
                format,
                "-o",
                &output,
                "--reference-doc",
                &reference,
                &input,
            ];
            let native = weavon(&work.0, &args);
            assert_native_refusal(
                &native,
                &[&format!(
                    "Could not parse reference-doc {reference:?}: The {upper} file {cause}"
                )],
            );
            let compat = weavon(&work.0, &[&["--compat=pandoc-3.14"], &args[..]].concat());
            assert_compat(
                &compat,
                64,
                &format!("Could not parse reference-doc {reference:?}: {pandoc}\n"),
            );
        }
    }
}

#[test]
fn an_xml_part_of_a_reference_document_refuses_an_external_entity() {
    let work = Work::new("reference-xml");
    let input = work.write("in.md", b"text\n");
    let styles = r#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY xxe SYSTEM "file:///etc/hosts">]><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" w:x="&xxe;"/>"#;
    let docx = work.write(
        "ref.docx",
        &docx_with(&document("", ""), &[("word/styles.xml", styles)]),
    );
    let odt_styles = r#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY xxe SYSTEM "file:///etc/hosts">]><office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"><office:styles a="&xxe;"/></office:document-styles>"#;
    let odt = work.write(
        "ref.odt",
        &package(&[
            ("mimetype", "application/vnd.oasis.opendocument.text"),
            ("styles.xml", odt_styles),
        ]),
    );
    for (format, reference, part) in [
        ("docx", &docx, "word/styles.xml"),
        ("odt", &odt, "styles.xml"),
    ] {
        let output = format!("out.{format}");
        let args = [
            "-t",
            format,
            "-o",
            &output,
            "--reference-doc",
            reference,
            &input,
        ];
        let native = weavon(&work.0, &args);
        assert_native_refusal(
            &native,
            &[&format!(
                "The {} reference file uses the external entity &xxe;",
                format.to_ascii_uppercase()
            )],
        );
        let compat = weavon(&work.0, &[&["--compat=pandoc-3.14"], &args[..]].concat());
        assert_eq!(compat.code, 44, "{format}: {}", compat.stderr);
        assert!(
            compat
                .stderr
                .starts_with(&format!("Invalid XML in '{part}':\n"))
                && compat.stderr.ends_with(": Unresolved entity &xxe;\n"),
            "{format}: {}",
            compat.stderr
        );
    }
}

fn cut_off(bytes: &[u8]) -> Vec<u8> {
    bytes[..bytes.len() - 64].to_vec()
}

const UNPACK_PREFIXES: [(&str, &str, i32); 5] = [
    ("docx", "couldn't unpack docx container: ", 63),
    ("odt", "Could not unzip ODT: ", 64),
    ("epub", "Couldn't extract ePub file: ", 64),
    ("pptx", "Failed to unpack PPTX archive: ", 64),
    ("xlsx", "Failed to unpack XLSX archive: ", 64),
];

#[test]
fn a_cut_off_archive_is_refused_by_name_in_each_zip_reader() {
    let work = Work::new("cut");
    let truncated = cut_off(&docx(&document("", "")));
    for (format, prefix, code) in UNPACK_PREFIXES {
        let input = work.write(&format!("cut.{format}"), &truncated);
        let native = weavon(&work.0, &["-f", format, &input, "-t", "plain"]);
        assert_native_refusal(
            &native,
            &[
                &format.to_ascii_uppercase(),
                "cut off",
                "end-of-central-directory record",
            ],
        );
        let compat = weavon(
            &work.0,
            &["--compat=pandoc-3.14", "-f", format, &input, "-t", "plain"],
        );
        assert_compat(&compat, code, &format!("{prefix}not enough bytes\n"));
    }
}

#[test]
fn bytes_that_are_not_an_archive_are_not_called_cut_off() {
    let work = Work::new("not-zip");
    let input = work.write("random.docx", &[b'x'; 100]);
    let native = weavon(&work.0, &[&input, "-t", "plain"]);
    assert_eq!(native.code, 63, "{}", native.stderr);
    assert!(!native.stderr.contains("cut off"), "{}", native.stderr);
    let whole = work.write("whole.docx", &docx(&document("", "")));
    let run = weavon(&work.0, &[&whole, "-t", "plain"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.starts_with(SENTENCE), "{}", run.stdout);
}

#[test]
fn a_password_protected_office_file_is_refused_by_name_in_each_zip_reader() {
    let work = Work::new("encrypted");
    let encrypted = compound_file(&["EncryptionInfo", "EncryptedPackage"]);
    for (format, prefix, code) in UNPACK_PREFIXES {
        let input = work.write(&format!("locked.{format}"), &encrypted);
        let native = weavon(&work.0, &["-f", format, &input, "-t", "plain"]);
        assert_native_refusal(
            &native,
            &[
                &format.to_ascii_uppercase(),
                "encrypted with a password",
                "save it with no password",
            ],
        );
        let compat = weavon(
            &work.0,
            &["--compat=pandoc-3.14", "-f", format, &input, "-t", "plain"],
        );
        assert_compat(
            &compat,
            code,
            &format!("{prefix}Did not find end of central directory signature\n"),
        );
    }
    let docx = weavon(&work.0, &["locked.docx", "-t", "plain"]);
    assert!(docx.stderr.contains("Microsoft Word"), "{}", docx.stderr);
}

#[test]
fn a_compound_file_with_an_archive_at_its_end_is_refused_as_a_compound_file() {
    let work = Work::new("compound-zip");
    for (streams, refusal) in [
        (
            &["EncryptionInfo", "EncryptedPackage"][..],
            "encrypted with a password",
        ),
        (&["WordDocument", "1Table"][..], "legacy binary Office file"),
    ] {
        let mut bytes = compound_file(streams);
        bytes.extend(docx(&document("", "")));
        for (format, prefix, code) in UNPACK_PREFIXES {
            let input = work.write(&format!("hidden.{format}"), &bytes);
            let native = weavon(&work.0, &["-f", format, &input, "-t", "plain"]);
            assert_native_refusal(&native, &[&format.to_ascii_uppercase(), refusal]);
            let compat = weavon(
                &work.0,
                &["--compat=pandoc-3.14", "-f", format, &input, "-t", "plain"],
            );
            assert_compat(
                &compat,
                code,
                &format!("{prefix}Did not find end of central directory signature\n"),
            );
        }
    }
}

#[test]
fn a_legacy_binary_office_file_is_not_called_encrypted() {
    let work = Work::new("legacy");
    let input = work.write("legacy.docx", &compound_file(&["WordDocument", "1Table"]));
    let native = weavon(&work.0, &[&input, "-t", "plain"]);
    assert_native_refusal(&native, &["DOCX", "legacy binary Office file"]);
    assert!(!native.stderr.contains("password"), "{}", native.stderr);
    let compat = weavon(&work.0, &["--compat=pandoc-3.14", &input, "-t", "plain"]);
    assert_compat(
        &compat,
        63,
        "couldn't unpack docx container: Did not find end of central directory signature\n",
    );
}

fn mcp_convert_by_extension(dir: &Path, path: &str) -> String {
    mcp_convert(dir, &format!(r#"{{"path":"{path}","to":"plain"}}"#))
}

fn mcp_convert(dir: &Path, arguments: &str) -> String {
    let call = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"convert","arguments":{arguments}}}}}"#
    );
    let mut child = Command::new(WEAVON)
        .args(["mcp", "--root", "."])
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        // Without SYSTEMROOT, Windows cannot start the socket library that
        // the conversion process uses.
        .envs(std::env::var_os("SYSTEMROOT").map(|root| ("SYSTEMROOT", root)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("run weavon mcp");
    child_stdin::write(
        child.stdin.take().expect("stdin is piped"),
        format!("{call}\n").as_bytes(),
    );
    let out = child.wait_with_output().expect("weavon mcp ends");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn weavon_mcp_names_the_three_refusals() {
    let work = Work::new("mcp");
    let encrypted = compound_file(&["EncryptionInfo", "EncryptedPackage"]);
    for (format, _, _) in UNPACK_PREFIXES {
        let input = work.write(&format!("locked.{format}"), &encrypted);
        let reply = mcp_convert_by_extension(&work.0, &input);
        assert!(reply.contains(r#""isError":true"#), "{reply}");
        assert!(reply.contains("encrypted with a password"), "{reply}");
    }
    let cut = work.write("cut.docx", &cut_off(&docx(&document("", "lol"))));
    assert!(mcp_convert_by_extension(&work.0, &cut).contains("is cut off"));
    let entity = work.write("entity.docx", &docx(&document(EXTERNAL_DTD, "&xxe;")));
    assert!(mcp_convert_by_extension(&work.0, &entity).contains("external entity &xxe;"));
}

const LEGACY_FILES: [(&str, &str); 4] = [
    ("old.doc", "Microsoft Word"),
    ("old.xls", "Microsoft Excel"),
    ("old.ppt", "Microsoft PowerPoint"),
    ("old", "Microsoft Office"),
];

#[test]
fn a_legacy_office_file_gets_the_legacy_refusal_by_name_in_native_mode() {
    let work = Work::new("legacy-name");
    let binary = compound_file(&["WordDocument", "1Table"]);
    for (name, program) in LEGACY_FILES {
        let input = work.write(name, &binary);
        let native = weavon(&work.0, &[&input, "-t", "plain"]);
        assert_native_refusal(&native, &["legacy binary Office file", program]);
    }
    let locked = work.write(
        "locked.doc",
        &compound_file(&["EncryptionInfo", "EncryptedPackage"]),
    );
    let native = weavon(&work.0, &[&locked, "-t", "plain"]);
    assert_native_refusal(&native, &["encrypted with a password", "Microsoft Word"]);
    let input = work.write("old.doc", &binary);
    let compat = weavon(&work.0, &["--compat=pandoc-3.14", &input, "-t", "plain"]);
    assert_compat(
        &compat,
        21,
        "Unknown input format 'doc'\nPandoc can convert from DOCX, but not from DOC.\nTry using Word to save your DOC file as DOCX, and convert that with pandoc.\n",
    );
}

#[test]
fn a_doc_file_that_holds_html_converts_in_native_mode() {
    let work = Work::new("html-doc");
    let input = work.write(
        "page.doc",
        b"<html><body><p>Saved as a web page.</p></body></html>",
    );
    let native = weavon(&work.0, &[&input, "-t", "plain"]);
    assert_eq!(
        (native.code, native.stdout.as_str()),
        (0, eol::native("Saved as a web page.\n").as_str()),
        "{}",
        native.stderr
    );
}

#[test]
fn weavon_mcp_picks_the_format_as_the_command_line_does() {
    let work = Work::new("mcp-format");
    let text = work.write("text.docx", b"# Heading in a text file\n\nBody.\n");
    let junk = work.write("junk.docx", &[0, 1, 2, 3].repeat(20));
    for input in [&text, &junk] {
        let reply = mcp_convert_by_extension(&work.0, input);
        assert!(reply.contains(r#""isError":true"#), "{reply}");
        assert!(reply.contains("couldn't unpack docx container"), "{reply}");
    }
    let explicit = mcp_convert(
        &work.0,
        &format!(r#"{{"path":"{text}","from":"markdown","to":"plain"}}"#),
    );
    assert!(explicit.contains("Heading in a text file"), "{explicit}");
    assert!(!explicit.contains(r#""isError":true"#), "{explicit}");
    let binary = compound_file(&["WordDocument", "1Table"]);
    for (name, program) in LEGACY_FILES {
        let input = work.write(name, &binary);
        let reply = mcp_convert_by_extension(&work.0, &input);
        assert!(reply.contains(r#""isError":true"#), "{reply}");
        assert!(reply.contains("legacy binary Office file"), "{reply}");
        assert!(reply.contains(program), "{reply}");
    }
}
