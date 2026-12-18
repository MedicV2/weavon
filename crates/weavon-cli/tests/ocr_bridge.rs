//! The `--ocr` bridge of `weavon extract`. The OCR command reads a one-page
//! PDF of each scanned page, its output can be Pandoc JSON, HTML, Markdown
//! or plain text, and `--ocr-max-pages` limits the runs.

#![allow(
    clippy::expect_used,
    reason = "a failed step stops the test with a panic"
)]

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use weavon::{Context, ReaderOptions, SCANNED_PAGE_DIAGNOSTIC_CODE};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
const RECORD_DIR_VAR: &str = "WEAVON_TEST_OCR_RECORD";
static NEXT: AtomicUsize = AtomicUsize::new(0);

#[test]
fn fake_ocr_command() {
    let Some(folder) = std::env::var_os(RECORD_DIR_VAR) else {
        return;
    };
    let page = std::env::var("WEAVON_OCR_PAGE").expect("the page number");
    let mut input = Vec::new();
    std::io::stdin()
        .read_to_end(&mut input)
        .expect("read the page");
    fs::write(
        PathBuf::from(folder).join(format!("page-{page}.pdf")),
        input,
    )
    .expect("keep the page");
    let mut stdout = std::io::stdout();
    write!(
        stdout,
        "\n\nText of page {page}\non two lines.\n\nA second paragraph.\n\x0c"
    )
    .expect("print the text");
    stdout.flush().expect("print the text");
    std::process::exit(0);
}

fn fake_ocr() -> String {
    let test = std::env::current_exe().expect("the test program");
    format!(
        "'{}' --exact fake_ocr_command --nocapture --test-threads=1",
        test.display()
    )
}

struct Work(PathBuf);

impl Work {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "weavon-ocr-bridge-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(root.join("record")).expect("make the test folder");
        Self(root)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), bytes).expect("write a test input");
    }

    fn extract(&self, args: &[&str]) -> Output {
        Command::new(WEAVON)
            .current_dir(&self.0)
            .env(RECORD_DIR_VAR, self.0.join("record"))
            .arg("extract")
            .args(args)
            .output()
            .expect("run weavon")
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.extract(&[args, &["--format=json"]].concat());
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("JSON output")
    }

    fn recorded(&self) -> Vec<(usize, Vec<u8>)> {
        let mut pages: Vec<(usize, Vec<u8>)> = fs::read_dir(self.0.join("record"))
            .expect("read the record folder")
            .map(|entry| {
                let path = entry.expect("a recorded page").path();
                let name = path.file_stem().and_then(|stem| stem.to_str());
                let number = name
                    .and_then(|name| name.strip_prefix("page-")?.parse().ok())
                    .expect("a page number");
                (number, fs::read(&path).expect("read a recorded page"))
            })
            .collect();
        pages.sort();
        pages
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scanned_pdf(pages: usize) -> Vec<u8> {
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 3 + 3 * i)).collect();
    let mut bodies = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {pages} /MediaBox [0 0 612 792] >>",
            kids.join(" ")
        )
        .into_bytes(),
    ];
    let content = b"q 612 0 0 792 0 0 cm /Im1 Do Q";
    for page in 1..=pages {
        let id = 3 + 3 * (page - 1);
        bodies.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im1 {} 0 R >> >> /Contents {} 0 R >>",
                id + 2,
                id + 1
            )
            .into_bytes(),
        );
        bodies.push(stream("", content));
        let image: Vec<u8> = format!("image of page {page};")
            .into_bytes()
            .into_iter()
            .cycle()
            .take(64 * 64)
            .collect();
        bodies.push(stream(
            "/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent 8 ",
            &image,
        ));
    }
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in bodies.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let start = pdf.len();
    let size = bodies.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n").as_bytes(),
    );
    pdf
}

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< {entries}/Length {} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn ocr_bridge_sends_a_one_page_pdf_of_each_scanned_page() {
    let work = Work::new();
    let full = scanned_pdf(10);
    work.put("scan.pdf", &full);
    let data = work.json(&["scan.pdf", "--ocr", &fake_ocr()]);
    assert_eq!(data["diagnostics"], json!([]));
    let pages = work.recorded();
    assert_eq!(
        pages.iter().map(|(number, _)| *number).collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );
    for (number, pdf) in &pages {
        assert!(pdf.starts_with(b"%PDF-1.4\n"), "page {number}");
        assert!(pdf.ends_with(b"%%EOF\n"), "page {number}");
        assert!(
            pdf.len() < full.len() / 2,
            "page {number}: {} of {} bytes",
            pdf.len(),
            full.len()
        );
        assert_eq!(weavon_pdf::pdf_page_count(pdf).expect("a PDF file"), 1);
        for other in 1..=10 {
            let image = format!("image of page {other};");
            assert_eq!(contains(pdf, &image), other == *number, "page {number}");
        }
        let mut context = Context::pure();
        weavon::read_pdf(pdf, &ReaderOptions::default(), &mut context).expect("read the page");
        let codes: Vec<_> = context
            .diagnostics()
            .iter()
            .map(|d| d.code.as_str())
            .collect();
        assert_eq!(codes, [SCANNED_PAGE_DIAGNOSTIC_CODE], "page {number}");
    }
}

#[test]
fn ocr_bridge_reads_plain_text_as_paragraphs() {
    let work = Work::new();
    work.put("scan.pdf", scanned_pdf(1));
    let data = work.json(&["scan.pdf", "--ocr", &fake_ocr()]);
    let markdown = data["markdown"].as_str().expect("Markdown text");
    assert!(
        markdown.contains("\n\nText of page 1 on two lines.\n\nA second paragraph.\n"),
        "{markdown:?}"
    );
    assert!(!markdown.contains('\x0c'), "{markdown:?}");
}

#[test]
fn ocr_bridge_keeps_headings_and_tables_of_each_output_format() {
    let work = Work::new();
    work.put("scan.pdf", scanned_pdf(1));
    work.put(
        "page.md",
        "# Quarterly report\n\n| Region | Total |\n|--------|------:|\n| North  | 1,200 |\n| South  |   950 |\n",
    );
    for format in ["markdown", "json", "html"] {
        for eol in ["lf", "crlf"] {
            let command = format!("'{WEAVON}' page.md -f markdown -t {format} --eol={eol}");
            let data = work.json(&["scan.pdf", "--ocr", &command]);
            let headings: Vec<_> = data["headings"]
                .as_array()
                .expect("headings")
                .iter()
                .map(|heading| (heading["level"].clone(), heading["text"].clone()))
                .collect();
            assert_eq!(
                headings,
                [(json!(1), json!("Quarterly report"))],
                "{format} {eol}"
            );
            assert_eq!(
                data["tables"],
                json!([{
                    "headers": [["Region", "Total"]],
                    "rows": [["North", "1,200"], ["South", "950"]],
                }]),
                "{format} {eol}"
            );
        }
    }
}

#[test]
fn ocr_bridge_reads_plain_text_with_crlf_line_endings() {
    let work = Work::new();
    work.put("scan.pdf", scanned_pdf(1));
    work.put(
        "page.txt",
        "Text of page 1\non two lines.\n\nA second paragraph.\n",
    );
    let command = format!("'{WEAVON}' page.txt -f markdown -t plain --eol=crlf");
    let data = work.json(&["scan.pdf", "--ocr", &command]);
    assert_eq!(
        data["markdown"],
        json!("Text of page 1 on two lines.\n\nA second paragraph.\n")
    );
}

#[test]
fn ocr_bridge_reads_output_that_is_not_pandoc_json_as_markdown() {
    let work = Work::new();
    work.put("scan.pdf", scanned_pdf(1));
    work.put("page.txt", "{\"text\": \"Page text\"}\n");
    let command = format!("'{WEAVON}' page.txt -f markdown -t plain");
    let data = work.json(&["scan.pdf", "--ocr", &command]);
    assert_eq!(data["diagnostics"], json!([]));
    let markdown = data["markdown"].as_str().expect("Markdown text");
    assert!(markdown.contains("Page text"), "{markdown:?}");
}

#[test]
fn ocr_bridge_max_pages_limits_the_runs() {
    let work = Work::new();
    work.put("scan.pdf", scanned_pdf(10));
    let output = work.extract(&[
        "scan.pdf",
        "--ocr",
        &fake_ocr(),
        "--ocr-max-pages=2",
        "--format=json",
    ]);
    assert!(output.status.success());
    let numbers: Vec<_> = work.recorded().into_iter().map(|(n, _)| n).collect();
    assert_eq!(numbers, [1, 2]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--ocr-max-pages=2 skipped OCR on 8 scanned pages."),
        "{stderr}"
    );
    let data: Value = serde_json::from_slice(&output.stdout).expect("JSON output");
    let scanned = data["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["code"] == SCANNED_PAGE_DIAGNOSTIC_CODE)
        .count();
    assert_eq!(scanned, 8);

    let alone = work.extract(&["scan.pdf", "--ocr-max-pages", "2"]);
    assert!(!alone.status.success());
    assert!(String::from_utf8_lossy(&alone.stderr).contains("Use --ocr-max-pages with --ocr."));
}

#[test]
fn error_codes_for_a_scan_without_ocr() {
    let work = Work::new();
    work.put("scan.pdf", scanned_pdf(1));
    for command in ["extract", "convert"] {
        for flag in ["--json", "--error-format=json"] {
            let output = Command::new(WEAVON)
                .current_dir(&work.0)
                .args([command, "scan.pdf", flag])
                .output()
                .expect("run weavon");
            assert!(!output.status.success(), "{command} {output:?}");
            assert!(output.stdout.is_empty());
            let error: Value = serde_json::from_slice(&output.stderr).expect("JSON error");
            assert_eq!(error["schema_version"], 1);
            assert_eq!(error["code"], "E_OCR_PACK_MISSING");
            assert_eq!(error["fix"], "weavon setup --models ocr");
        }
    }
}

#[cfg(unix)]
#[test]
fn weavon_ocr_batches_only_selected_scans_and_retries_older_programs() {
    use std::os::unix::fs::PermissionsExt;

    let work = Work::new();
    work.put("scan.pdf", scanned_pdf(4));
    let program = work.0.join("weavon-ocr");
    work.put(
        "weavon-ocr",
        r#"#!/bin/sh
if [ "$1" = --batch ]; then
    echo batch >> calls
    cat > frames
    test -f legacy && exit 2
    for word in First Second; do
        printf '{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"%s"}]}]}\n' "$word"
    done
else
    cat > "page-$WEAVON_OCR_PAGE"
    echo "$WEAVON_OCR_PAGE" >> calls
    echo "Legacy $WEAVON_OCR_PAGE"
fi
"#,
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("make executable");
    let args = [
        "scan.pdf",
        "--ocr",
        program.to_str().expect("path"),
        "--ocr-max-pages=2",
    ];
    let json = work.json(&args);
    assert_eq!(json["markdown"], "First\n\nSecond\n");
    let calls = || fs::read_to_string(work.0.join("calls")).expect("calls");
    assert_eq!(calls(), "batch\n");
    let batch = fs::read(work.0.join("frames")).expect("batch input");
    let mut frames = &batch[..];
    for number in 1..=2 {
        let (len, rest) = frames.split_first_chunk::<4>().expect("frame size");
        let (pdf, rest) = rest.split_at(u32::from_le_bytes(*len) as usize);
        assert_eq!(weavon_pdf::pdf_page_count(pdf).expect("one page"), 1);
        assert!(contains(pdf, &format!("image of page {number};")));
        frames = rest;
    }
    assert!(frames.is_empty());
    work.put("legacy", "");
    assert_eq!(work.json(&args)["markdown"], "Legacy 1\n\nLegacy 2\n");
    assert_eq!(calls(), "batch\nbatch\n1\n2\n");
    work.put("scan.pdf", scanned_pdf(1));
    assert_eq!(work.json(&args)["markdown"], "Legacy 1\n");
    assert_eq!(calls(), "batch\nbatch\n1\n2\n1\n");
}
