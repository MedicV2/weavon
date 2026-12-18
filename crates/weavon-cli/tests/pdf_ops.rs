//! Tests of the PDF subcommands and the structure of assembled PDF/UA files.

#![allow(clippy::unwrap_used, reason = "a fixture error must stop the test")]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use weavon::byte_source::SliceSource;
use weavon::shared::sha256_hex;
use weavon_cos::{CosDoc, CosLimits, extract_pages, merge_documents};
use weavon_pdf::{ComplianceStandard, check_pdf_compliance};

struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("weavon-pdf-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let work = Self(dir);
        work.write("input.md", b"---\ntitle: Tagged pages\nlang: en\n---\n\n# Heading\n\nRead [the link](https://example.org/).\n");
        work.ok(&[
            "input.md",
            "--pdf-engine=embedded",
            "--pdf-standard=pdfua-1",
            "--pdf-check=pdfua-1",
            "-o",
            "input.pdf",
        ]);
        work
    }

    fn write(&self, name: &str, data: &[u8]) {
        fs::write(self.0.join(name), data).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_weavon"))
            .current_dir(&self.0)
            .env_remove("WEAVON_COMPAT")
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let result = self.run(args);
        assert!(
            result.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn fails(&self, args: &[&str]) -> String {
        let result = self.run(args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty());
        String::from_utf8(result.stderr)
            .unwrap()
            .replace("\r\n", "\n")
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn pdf_info_reports_the_revision_and_never_writes() {
    let work = Work::new("info");
    let bytes = work.read("input.pdf");
    let hash = sha256_hex(&bytes);
    let expected = format!(
        "PDF 1.7\nPages: 1\nBytes: {}\nSHA-256: {hash}\n",
        bytes.len()
    );
    assert_eq!(work.ok(&["pdf", "info", "input.pdf"]), expected);
    assert_eq!(
        work.ok(&["pdf", "info", "input.pdf", "--expect-sha256", &hash]),
        expected
    );
    assert_eq!(
        work.ok(&[
            "pdf",
            "info",
            "input.pdf",
            &format!("--expect-sha256={hash}")
        ]),
        expected
    );
    let stale = [
        "pdf",
        "info",
        "input.pdf",
        "--expect-sha256",
        &"0".repeat(64),
    ];
    assert_eq!(
        error(&work, &stale, 4),
        "The SHA-256 digest does not match the file.\n"
    );
    work.fails(&["pdf", "info", "input.pdf", "--in-place"]);
    work.fails(&["pdf", "info", "input.pdf", "-o", "copy.pdf"]);
    assert_eq!(
        error(&work, &["pdf", "info", "input.md"], 4),
        "The file has no PDF header.\n"
    );
    work.write("bad.pdf", b"%PDF-1.7\nstartxref\n0\n%%EOF\n");
    work.fails(&["pdf", "info", "bad.pdf"]);
    work.fails(&["pdf", "info", "."]);
    work.fails(&["pdf", "invalid", "input.pdf"]);
    assert!(!work.0.join("copy.pdf").exists());
    assert_eq!(bytes, work.read("input.pdf"));
    assert!(work.ok(&["--help"]).contains("    pdf "));
    assert!(work.ok(&["help", "pdf"]).contains("weavon pdf info FILE"));
    assert_eq!(work.ok(&["help", "pdf"]), work.ok(&["pdf", "--help"]));
    work.write("pdf", b"Ordinary input\n");
    assert_eq!(
        work.ok(&["--compat=pandoc", "-f", "markdown", "-t", "plain", "pdf"]),
        "Ordinary input\n"
    );
}

fn strict() -> CosLimits {
    CosLimits {
        max_repair_len: 0,
        ..CosLimits::default()
    }
}

fn check_ua(bytes: &[u8]) {
    let report = check_pdf_compliance(bytes, ComplianceStandard::PdfUa1);
    assert!(report.passed, "{}", report.format_human());
}

#[test]
fn real_pdfua_pages_pass_after_merge_reorder_and_extraction() {
    let work = Work::new("ua");
    let bytes = work.read("input.pdf");
    check_ua(&bytes);
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, strict()).unwrap();
    let mut merged = Vec::new();
    merge_documents(&[&doc, &doc], &strict(), &mut merged).unwrap();
    check_ua(&merged);
    let source = SliceSource(merged);
    let doc = CosDoc::open(&source, strict()).unwrap();
    for range in ["2,1", "2"] {
        let mut result = Vec::new();
        extract_pages(&doc, &range.parse().unwrap(), &mut result).unwrap();
        check_ua(&result);
    }
}

#[cfg(feature = "pdf-edit")]
#[test]
fn edits_preserve_bytes_and_require_a_current_revision_to_replace() {
    let work = Work::new("edits");
    let bytes = work.read("input.pdf");
    let hash = sha256_hex(&bytes);
    for extra in [
        &["--in-place"][..],
        &["--in-place", "--expect-sha256", &"0".repeat(64)],
        &["--in-place", "--expect-sha256", &hash, "-o", "other.pdf"],
        &["--expect-sha256", "bad"],
        &["-o", "input.pdf"],
        &["--pages", "2"],
    ] {
        let mut args = vec!["pdf", "rotate", "input.pdf", "90"];
        args.extend(extra);
        work.fails(&args);
        assert_eq!(work.read("input.pdf"), bytes);
        assert!(!work.0.join("other.pdf").exists());
        assert!(!work.0.join("input.edited.pdf").exists());
    }
    work.fails(&["pdf", "rotate", "input.pdf", "45"]);
    work.fails(&["pdf", "crop", "input.pdf", "0", "0", "0", "0"]);
    work.fails(&["pdf", "set-info", "input.pdf", "Bad", "name"]);
    work.ok(&["pdf", "rotate", "input.pdf", "90", "--pages", "1"]);
    assert_eq!(work.read("input.pdf"), bytes);
    let rotated = work.read("input.edited.pdf");
    assert!(rotated.starts_with(&bytes));
    let source = SliceSource(&rotated);
    let doc = CosDoc::open(&source, strict()).unwrap();
    assert_eq!(doc.pages().unwrap()[0].dict.get_int(b"Rotate"), Some(90));
    work.fails(&["pdf", "rotate", "input.pdf", "180"]);
    assert_eq!(work.read("input.edited.pdf"), rotated);
    work.ok(&[
        "pdf",
        "crop",
        "input.pdf",
        "10",
        "20",
        "200",
        "300",
        "-o",
        "crop.pdf",
    ]);
    let source = SliceSource(work.read("crop.pdf"));
    let doc = CosDoc::open(&source, strict()).unwrap();
    let pages = doc.pages().unwrap();
    let rect = pages[0].get(b"CropBox").unwrap().as_array().unwrap();
    assert_eq!(
        rect.iter()
            .filter_map(weavon_cos::Object::as_int)
            .collect::<Vec<_>>(),
        [10, 20, 200, 300]
    );
    let args = [
        "pdf",
        "set-info",
        "input.pdf",
        "Title",
        "Café",
        "--in-place",
        "--expect-sha256",
        &hash,
    ];
    work.ok(&args);
    let updated = work.read("input.pdf");
    assert!(updated.starts_with(&bytes));
    assert_eq!(work.read(&format!("input.{hash}.undo")), bytes);
    let source = SliceSource(&updated);
    let doc = CosDoc::open(&source, strict()).unwrap();
    let info = doc.get_object(doc.info().unwrap()).unwrap();
    assert_eq!(
        info.dict()
            .unwrap()
            .get(b"Title")
            .unwrap()
            .as_string()
            .unwrap()
            .to_text(),
        "Café"
    );
    work.fails(&args);
    assert_eq!(work.read("input.pdf"), updated);
    assert!(
        !fs::read_dir(&work.0).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp"))
    );
}

#[cfg(all(unix, feature = "pdf-edit"))]
#[test]
fn edits_preserve_permissions_and_keep_the_undo_copy_private() {
    use std::os::unix::fs::PermissionsExt;

    let work = Work::new("permissions");
    let input = work.0.join("input.pdf");
    let hash = sha256_hex(&work.read("input.pdf"));
    let undo = input.with_extension(format!("{hash}.undo"));
    fs::set_permissions(&input, fs::Permissions::from_mode(0o644)).unwrap();

    work.ok(&["pdf", "set-info", "input.pdf", "Title", "New"]);
    work.ok(&[
        "pdf",
        "set-info",
        "input.pdf",
        "Title",
        "New",
        "-o",
        "out.pdf",
    ]);
    for name in ["input.edited.pdf", "out.pdf"] {
        let permissions = work.0.join(name).metadata().unwrap().permissions();
        assert_eq!(permissions.mode() & 0o7777, 0o644, "{name}");
    }

    work.ok(&[
        "pdf",
        "set-info",
        "input.pdf",
        "Title",
        "Changed",
        "--in-place",
        "--expect-sha256",
        &hash,
    ]);

    assert_eq!(
        undo.metadata().unwrap().permissions().mode() & 0o7777,
        0o600
    );
    assert_eq!(
        input.metadata().unwrap().permissions().mode() & 0o7777,
        0o644
    );
}

#[cfg(feature = "pdf-edit")]
#[test]
fn an_in_place_edit_stops_while_another_edit_holds_the_lock() {
    let work = Work::new("lock");
    let bytes = work.read("input.pdf");
    let hash = sha256_hex(&bytes);
    let args = [
        "pdf",
        "set-info",
        "input.pdf",
        "Title",
        "Locked",
        "--in-place",
        "--expect-sha256",
        &hash,
    ];
    let lock = work.0.join(".input.pdf.weavon.lock");
    let undo = work.0.join(format!("input.{hash}.undo"));
    work.write(".input.pdf.weavon.lock", b"held");
    let error = work.fails(&args);
    assert!(error.contains(".input.pdf.weavon.lock"), "{error}");
    assert_eq!(work.read("input.pdf"), bytes);
    assert_eq!(work.read(".input.pdf.weavon.lock"), b"held");
    assert!(!undo.exists());
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&undo).unwrap();
    work.fails(&args);
    assert!(!lock.exists());
    assert_eq!(work.read("input.pdf"), bytes);
    fs::remove_dir(&undo).unwrap();
    work.ok(&args);
    assert!(!lock.exists());
    assert_eq!(fs::read(&undo).unwrap(), bytes);
    assert!(work.read("input.pdf").starts_with(&bytes));
    assert!(
        !fs::read_dir(&work.0).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp"))
    );
}

#[cfg(feature = "pdf-edit")]
#[test]
fn page_operations_keep_tags_and_follow_the_requested_order() {
    let work = Work::new("pages");
    work.ok(&["pdf", "rotate", "input.pdf", "180", "-o", "other.pdf"]);
    work.ok(&["pdf", "merge", "input.pdf", "other.pdf", "-o", "pair.pdf"]);
    work.fails(&["pdf", "reorder", "pair.pdf", "2", "-o", "bad.pdf"]);
    work.fails(&["pdf", "extract", "pair.pdf", "3", "-o", "bad.pdf"]);
    assert!(!work.0.join("bad.pdf").exists());
    work.ok(&["pdf", "reorder", "pair.pdf", "2,1", "-o", "reordered.pdf"]);
    work.ok(&["pdf", "extract", "reordered.pdf", "1", "-o", "single.pdf"]);
    for (name, count, rotation) in [
        ("pair.pdf", 2, 0),
        ("reordered.pdf", 2, 180),
        ("single.pdf", 1, 180),
    ] {
        let bytes = work.read(name);
        check_ua(&bytes);
        let source = SliceSource(bytes);
        let doc = CosDoc::open(&source, strict()).unwrap();
        let pages = doc.pages().unwrap();
        assert_eq!(pages.len(), count);
        assert_eq!(pages[0].dict.get_int(b"Rotate").unwrap_or(0), rotation);
    }
    let mut damaged = work.read("input.pdf");
    let end = damaged.windows(9).rposition(|w| w == b"startxref").unwrap();
    damaged.truncate(end);
    work.write("damaged.pdf", &damaged);
    work.ok(&["pdf", "repair", "damaged.pdf", "-o", "fixed.pdf"]);
    check_ua(&work.read("fixed.pdf"));
    assert_eq!(work.read("damaged.pdf"), damaged);
}

#[cfg(feature = "pdf-edit")]
#[test]
fn reorder_appends_an_update_that_lists_the_same_pages() {
    let work = Work::new("reorder");
    work.ok(&["pdf", "merge", "input.pdf", "input.pdf", "-o", "pair.pdf"]);
    let pair = work.read("pair.pdf");
    work.ok(&["pdf", "reorder", "pair.pdf", "2,1", "-o", "swapped.pdf"]);
    let swapped = work.read("swapped.pdf");
    assert!(swapped.starts_with(&pair));
    check_ua(&swapped);
    let pages = |bytes: &[u8]| {
        let source = SliceSource(bytes);
        let doc = CosDoc::open(&source, strict()).unwrap();
        let refs: Vec<_> = doc.pages().unwrap().iter().map(|page| page.r).collect();
        refs
    };
    let mut order = pages(&pair);
    order.reverse();
    assert_eq!(pages(&swapped), order);
    work.fails(&["pdf", "reorder", "pair.pdf", "2", "-o", "bad.pdf"]);
    assert!(!work.0.join("bad.pdf").exists());
}

#[cfg(feature = "pdf-edit")]
#[test]
fn a_stamp_keeps_a_pdfua_file_valid_and_poppler_reads_its_text() {
    let work = Work::new("stamp-ua");
    check_ua(&work.read("input.pdf"));
    for position in ["center", "diagonal", "footer"] {
        let args = [
            "pdf",
            "stamp",
            "input.pdf",
            "--text",
            "Draft 7",
            "--position",
            position,
            "--opacity",
            "0.5",
            "-o",
            "stamped.pdf",
        ];
        work.ok(&args);
        check_ua(&work.read("stamped.pdf"));
        let poppler = |tool: &str| {
            Command::new(tool)
                .current_dir(&work.0)
                .args(["stamped.pdf", "-"])
                .output()
                .ok()
                .filter(|run| run.status.success())
                .map(|run| String::from_utf8_lossy(&run.stdout).into_owned())
        };
        if let Some(text) = poppler("pdftotext") {
            let letters: String = text.split_whitespace().collect();
            assert!(letters.contains("Draft7"), "{text:?}");
        }
        fs::remove_file(work.0.join("stamped.pdf")).unwrap();
    }
    let args = [
        "pdf",
        "stamp",
        "input.pdf",
        "--text",
        "Draft 中",
        "-o",
        "stamped.pdf",
    ];
    assert_eq!(
        error(&work, &args, 4),
        "The stamp font has no glyph for '中'.\n"
    );
}

#[cfg(feature = "pdf-edit")]
const LOCKED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../weavon-pdf/tests/fixtures/encrypted/aes-128.pdf"
);

fn error(work: &Work, args: &[&str], code: i32) -> String {
    let result = work.run(args);
    assert_eq!(result.status.code(), Some(code), "{args:?}");
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(!stderr.contains("Error producing PDF"), "{stderr}");
    stderr.replace("\r\n", "\n")
}

#[cfg(feature = "pdf-edit")]
#[test]
fn pdf_failures_are_plain_sentences_that_name_the_cause() {
    let work = Work::new("errors");
    work.write("locked.pdf", &fs::read(LOCKED).unwrap());
    work.write("junk.pdf", b"junk");
    let edits: [&[&str]; 11] = [
        &["rotate", "locked.pdf", "90"],
        &["crop", "locked.pdf", "0", "0", "10", "10"],
        &["set-info", "locked.pdf", "Title", "Text"],
        &["extract", "locked.pdf", "1"],
        &["reorder", "locked.pdf", "1"],
        &["merge", "input.pdf", "locked.pdf"],
        &["repair", "locked.pdf"],
        &["fill", "locked.pdf", "--flatten"],
        &["stamp", "locked.pdf", "--text", "Draft"],
        &["optimize", "locked.pdf"],
        &["redact", "locked.pdf", "--term", "Heading"],
    ];
    let locked = "Cannot open locked.pdf because the PDF is encrypted.\n";
    for edit in edits {
        let args = [&["pdf"], edit, &["-o", "out.pdf"]].concat();
        assert_eq!(error(&work, &args, 4), locked, "{args:?}");
    }
    assert_eq!(error(&work, &["pdf", "forms", "locked.pdf"], 4), locked);
    assert_eq!(
        error(
            &work,
            &["pdf", "verify-redaction", "locked.pdf", "--term", "a"],
            4
        ),
        "Cannot check locked.pdf because the PDF is encrypted.\n"
    );
    assert_eq!(
        error(
            &work,
            &["pdf", "rotate", "junk.pdf", "90", "-o", "out.pdf"],
            4
        ),
        "Cannot open junk.pdf because the PDF is malformed at byte 0 \
         (the first 1024 bytes have no %PDF-x.y header).\n"
    );
    assert_eq!(
        error(
            &work,
            &["pdf", "extract", "input.pdf", "0", "-o", "out.pdf"],
            6
        ),
        "The page list has page 0, and pages start at 1.\n"
    );
    let past = error(
        &work,
        &["pdf", "extract", "input.pdf", "3", "-o", "out.pdf"],
        4,
    );
    assert!(
        past.starts_with("The page list does not fit the document ("),
        "{past}"
    );
    let folder = error(
        &work,
        &["pdf", "rotate", "input.pdf", "90", "-o", "no/out.pdf"],
        1,
    );
    assert!(
        folder.starts_with("no/out.pdf: withBinaryFile: "),
        "{folder}"
    );
    assert!(!work.0.join("out.pdf").exists());
}

#[cfg(unix)]
#[test]
fn info_refuses_a_symbolic_link() {
    let work = Work::new("symlink");
    std::os::unix::fs::symlink("input.pdf", work.0.join("link.pdf")).unwrap();
    work.fails(&["pdf", "info", "link.pdf"]);
    #[cfg(feature = "pdf-edit")]
    work.fails(&["pdf", "rotate", "input.pdf", "90", "-o", "link.pdf"]);
}
