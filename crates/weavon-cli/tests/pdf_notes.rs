//! Tests of the `pdf-notes` option of the embedded PDF engine (#197).

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a failed step stops the test with a panic"
)]

mod child_stdin;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
const INPUT: &str = "Body text.[^1]\n\n[^1]: The note text.\n";

struct Converted {
    text: String,
    stderr: String,
}

fn run(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(WEAVON)
        .args(args)
        .env_remove("XDG_DATA_HOME")
        .env("WEAVON_NO_SYSTEM_FONTS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn weavon");
    child_stdin::write(child.stdin.take().unwrap(), input);
    child.wait_with_output().expect("wait for weavon")
}

/// Converts `input` to an embedded PDF with `args`, then reads the text of
/// the PDF back.
fn convert(name: &str, args: &[&str], input: &str) -> Converted {
    let path: PathBuf = std::env::temp_dir().join(format!(
        "weavon-pdf-notes-{name}-{}.pdf",
        std::process::id()
    ));
    let target = path.to_str().unwrap();
    let mut all = vec![
        "-f",
        "markdown",
        "-t",
        "pdf",
        "--pdf-engine=embedded",
        "-o",
        target,
    ];
    all.extend_from_slice(args);
    let output = run(&all, input.as_bytes());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{name}: {stderr}");
    let read = run(&["-f", "pdf", "-t", "plain", target], b"");
    let _ = fs::remove_file(&path);
    assert!(read.status.success(), "{name}: the PDF reads back");
    Converted {
        text: String::from_utf8(read.stdout).unwrap(),
        stderr,
    }
}

fn has_end_section(text: &str) -> bool {
    text.lines().any(|line| line.trim() == "Notes")
}

#[test]
fn notes_go_to_the_foot_of_the_page_by_default() {
    let run = convert("default", &[], INPUT);
    assert!(run.text.contains("Body text."), "{}", run.text);
    assert!(run.text.contains("The note text."), "{}", run.text);
    assert!(!has_end_section(&run.text), "{}", run.text);
    assert!(
        !run.stderr.contains("W_PDF_NOTES_INVALID"),
        "{}",
        run.stderr
    );
}

#[test]
fn pdf_notes_endnotes_restores_the_end_section() {
    let variable = convert("variable", &["-V", "pdf-notes=endnotes"], INPUT);
    assert!(has_end_section(&variable.text), "{}", variable.text);
    assert!(variable.text.contains("The note text."));

    let yaml = format!("---\npdf-notes: endnotes\n---\n\n{INPUT}");
    let metadata = convert("yaml", &[], &yaml);
    assert!(has_end_section(&metadata.text), "{}", metadata.text);

    let overridden = convert("override", &["-V", "pdf-notes=footnotes"], &yaml);
    assert!(!has_end_section(&overridden.text), "{}", overridden.text);
}

#[test]
fn an_invalid_pdf_notes_value_warns_once() {
    let run = convert("invalid", &["-V", "pdf-notes=sidenotes"], INPUT);
    assert_eq!(
        run.stderr.matches("W_PDF_NOTES_INVALID").count(),
        1,
        "{}",
        run.stderr
    );
    assert!(run.stderr.contains("sidenotes"), "{}", run.stderr);
    assert!(!has_end_section(&run.text), "{}", run.text);
}
