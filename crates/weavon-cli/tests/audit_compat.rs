//! Regression tests for the writer defects of the v0.3.0 audit, in Pandoc
//! compat mode: spans with an identifier (Typst, AsciiDoc, Org, ODT),
//! small capitals (FB2), HTML attributes (MediaWiki, Textile), nested lists
//! (Textile), notes in table captions (CommonMark and Markdown), titles
//! (Texinfo), notes (DokuWiki) and figures (TEI).
//!
//! `tools/math-parity/make_audit_golden.py` writes the expected results with
//! the declared oracle into `tests/data/audit/golden.json`.

#![allow(
    clippy::expect_used,
    reason = "a broken fixture or a failed conversion stops the test"
)]

mod child_stdin;

use std::process::{Command, Stdio};

use serde_json::Value;

#[test]
fn audited_writers_match_pandoc() {
    let golden: Value = serde_json::from_str(include_str!("data/audit/golden.json"))
        .expect("the golden file is JSON");
    let cases = golden["cases"].as_array().expect("cases");
    let mut failures = Vec::new();
    for case in cases {
        let name = case["name"].as_str().expect("name");
        let args: Vec<&str> = case["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(|arg| arg.as_str().expect("an argument"))
            .collect();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_weavon"));
        cmd.args(["-f", "markdown"]).args(&args);
        // The recorded golden outputs were captured on Unix with LF line endings.
        if cfg!(windows) {
            cmd.arg("--eol=lf");
        }
        let mut child = cmd
            // ADR 28: the expected results are the results of Pandoc 3.14.
            .env("WEAVON_COMPAT", "pandoc-3.14")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the program starts");
        child_stdin::write(
            child.stdin.take().expect("standard input"),
            case["input"].as_str().expect("input").as_bytes(),
        );
        let output = child.wait_with_output().expect("the program ends");
        let expected = &case["expected"];
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if i64::from(output.status.code().unwrap_or(-1)) != expected["code"].as_i64().unwrap_or(0)
            || stdout != expected["stdout"].as_str().unwrap_or_default()
            || stderr != expected["stderr"].as_str().unwrap_or_default()
        {
            failures.push(format!(
                "{name}:\n--- pandoc\n{}{}\n--- weavon\n{stdout}{stderr}",
                expected["stdout"].as_str().unwrap_or_default(),
                expected["stderr"].as_str().unwrap_or_default(),
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Converts `input` from Markdown in native mode and returns the output.
fn native(args: &[&str], input: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(["-f", "markdown"])
        .args(args)
        .env("WEAVON_COMPAT", "native")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the program starts");
    child_stdin::write(
        child.stdin.take().expect("standard input"),
        input.as_bytes(),
    );
    let output = child.wait_with_output().expect("the program ends");
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

#[test]
fn native_mode_keeps_the_span_anchors() {
    // Native mode keeps the label on the span in Typst and writes an
    // AsciiDoc anchor for an empty span; compat mode follows Pandoc.
    assert_eq!(
        native(&["-t", "typst"], "a [y]{#x} b\n"),
        "a \u{200b}y<x> b\n"
    );
    assert_eq!(native(&["-t", "asciidoc"], "c []{#e} d\n"), "c [[e]] d\n");
    // Native mode keeps the Org anchor of an empty span with classes or
    // attributes; Pandoc drops it.
    assert_eq!(
        native(&["-t", "org"], "a []{#e .c} b []{#f k=v} c\n"),
        "a <<e>> b <<f>> c\n"
    );
}
