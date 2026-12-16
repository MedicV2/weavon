//! Check font selection and diagnostics for Word to PDF conversions.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, reason = "test fixtures")]

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use weavon_archive::zip::ArchiveWriter;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

/// The eleven fonts of the runs. The theme gives the twelfth, Calibri, as
/// the body font.
const RUN_FONTS: [&str; 11] = [
    "Cambria",
    "Arial",
    "Times New Roman",
    "Courier New",
    "Georgia",
    "Segoe UI",
    "Aptos",
    "Tahoma",
    "Verdana",
    "Garamond",
    "Book Antiqua",
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("weavon-office-fonts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data/fonts")).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn docx(pages: u32, fonts: &[&str]) -> Vec<u8> {
    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    let runs: String = fonts
        .iter()
        .map(|font| {
            format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/></w:rPr><w:t xml:space="preserve">{font}. </w:t></w:r>"#)
        })
        .collect();
    let parts = [
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_owned()),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_owned()),
        ("word/document.xml", format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:document {W}><w:body><w:p><w:r><w:t xml:space="preserve">Body text. </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>Bold text.</w:t></w:r></w:p><w:p>{runs}</w:p></w:body></w:document>"#)),
        ("word/styles.xml", format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#)),
        ("word/theme/theme1.xml", r#"<?xml version="1.0" encoding="UTF-8"?><a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#.to_owned()),
        ("docProps/app.xml", format!(r#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Pages>{pages}</Pages></Properties>"#)),
    ];
    let mut zip = ArchiveWriter::new();
    for (name, text) in parts {
        zip.write_deflated(name, text.as_bytes()).unwrap();
    }
    zip.finish().unwrap()
}

fn convert(dir: &Path, pages: u32, extra: &[&str]) -> (Output, Vec<u8>) {
    fs::write(dir.join("in.docx"), docx(pages, &RUN_FONTS)).unwrap();
    let output = Command::new(WEAVON)
        .current_dir(dir)
        .args(["in.docx", "-o", "out.pdf", "--data-dir", "data"])
        .args(extra)
        .output()
        .unwrap();
    let pdf = fs::read(dir.join("out.pdf")).unwrap_or_default();
    (output, pdf)
}

fn diagnostics(output: &Output, code: &str) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.contains(code))
        .map(str::to_owned)
        .collect()
}

/// Installs two bundled core fonts under the file names of the Carlito
/// faces, so that the PDF shows which file each face came from.
fn install_carlito(dir: &Path) {
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../weavon-data/data/fonts");
    let target = dir.join("data/fonts");
    fs::copy(
        fonts.join("cousine-regular.ttf"),
        target.join("Carlito-Regular.ttf"),
    )
    .unwrap();
    fs::copy(
        fonts.join("arimo-bold.ttf"),
        target.join("Carlito-Bold.ttf"),
    )
    .unwrap();
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn a_docx_on_standard_input_produces_a_pdf() {
    let dir = TempDir::new("stdin");
    let mut child = Command::new(WEAVON)
        .current_dir(&dir.0)
        .args(["-f", "docx", "-", "-o", "out.pdf", "--data-dir", "data"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&docx(1, &[]))
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        fs::read(dir.0.join("out.pdf"))
            .unwrap()
            .starts_with(b"%PDF")
    );
    assert!(
        diagnostics(&output, "W_FONT_SUBSTITUTED")
            .iter()
            .any(|line| line.contains("Calibri"))
    );
}

#[test]
fn a_matching_office_font_and_a_changed_page_count_pass_fail_if_warnings() {
    let dir = TempDir::new("matching");
    install_carlito(&dir.0);
    fs::write(dir.0.join("in.docx"), docx(7, &[])).unwrap();
    let output = Command::new(WEAVON)
        .current_dir(&dir.0)
        .args([
            "in.docx",
            "-o",
            "out.pdf",
            "--data-dir",
            "data",
            "--fail-if-warnings",
            "--diagnostics=json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        diagnostics(&output, "W_FONT_SUBSTITUTED").is_empty(),
        "{output:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("W_PAGE_COUNT_DRIFT") && stderr.contains("info"),
        "{stderr}"
    );
    assert!(contains(
        &fs::read(dir.0.join("out.pdf")).unwrap(),
        "Cousine"
    ));
}

#[test]
fn names_each_font() {
    let dir = TempDir::new("names");
    let (output, pdf) = convert(&dir.0, 1, &[]);
    assert!(output.status.success(), "{output:?}");
    assert!(pdf.starts_with(b"%PDF"));
    let found = diagnostics(&output, "W_FONT_SUBSTITUTED");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(found.len(), 12, "{stderr}");
    for font in std::iter::once("Calibri").chain(RUN_FONTS) {
        let line = format!("The PDF uses Arimo in place of the font {font}.");
        assert!(
            found.iter().any(|warning| warning.contains(&line)),
            "{font}: {stderr}"
        );
    }
    assert!(
        stderr.contains(
            "Run `weavon setup --fonts office` to use Carlito, an open font in place of Calibri."
        ),
        "{stderr}"
    );
    assert!(
        diagnostics(&output, "W_PAGE_COUNT_DRIFT").is_empty(),
        "{stderr}"
    );
}

#[test]
fn check_names_each_font() {
    let dir = TempDir::new("check");
    fs::write(dir.0.join("in.docx"), docx(1, &RUN_FONTS)).unwrap();
    let check = |fail_on: &[&str]| {
        Command::new(WEAVON)
            .current_dir(&dir.0)
            .args(["check", "--format", "json", "--data-dir", "data", "in.docx"])
            .args(fail_on)
            .output()
            .unwrap()
    };
    let output = check(&["--fail-on", "warning"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let findings: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let messages: Vec<&str> = findings
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["code"] == "W_FONT_SUBSTITUTED")
        .map(|finding| finding["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 12, "{findings}");
    for font in std::iter::once("Calibri").chain(RUN_FONTS) {
        let message = format!("The PDF uses Arimo in place of the font {font}.");
        assert!(messages.contains(&message.as_str()), "{font}: {messages:?}");
    }
    let default = check(&[]);
    assert_eq!(default.status.code(), Some(0), "{default:?}");
    assert_eq!(default.stdout, output.stdout);
}

#[test]
fn a_page_count_that_differs_from_word_gives_an_info_message() {
    let dir = TempDir::new("pages");
    let (output, _) = convert(&dir.0, 7, &["--diagnostics=human"]);
    let drift = diagnostics(&output, "W_PAGE_COUNT_DRIFT");
    assert_eq!(drift.len(), 1, "{output:?}");
    assert!(
        drift[0].contains("The PDF has 1 page. Word stored 7 pages for this file."),
        "{drift:?}"
    );
}

#[test]
fn an_installed_open_font_becomes_the_body_font_with_its_bold_face() {
    let dir = TempDir::new("installed");
    install_carlito(&dir.0);
    let (output, pdf) = convert(&dir.0, 1, &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        !stderr.contains("The PDF uses Carlito in place of the font Calibri."),
        "{stderr}"
    );
    assert!(
        stderr.contains("The PDF uses Carlito in place of the font Cambria."),
        "{stderr}"
    );
    assert!(contains(&pdf, "Cousine"), "no Regular face");
    assert!(contains(&pdf, "Arimo-Bold"), "no Bold face");
}

#[test]
fn a_chosen_main_font_and_the_sandbox_keep_their_font() {
    let dir = TempDir::new("chosen");
    install_carlito(&dir.0);
    let (output, pdf) = convert(&dir.0, 1, &["-V", "mainfont=Arimo"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("The PDF uses Arimo in place of the font Calibri."),
        "{stderr}"
    );
    assert!(
        !contains(&pdf, "Cousine"),
        "the open font replaced mainfont"
    );

    let (output, pdf) = convert(&dir.0, 1, &["--sandbox"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("The PDF uses Arimo in place of the font Calibri."),
        "{stderr}"
    );
    assert!(!stderr.contains("weavon setup --fonts office"), "{stderr}");
    assert!(!contains(&pdf, "Cousine"), "the sandbox read a font file");
}
