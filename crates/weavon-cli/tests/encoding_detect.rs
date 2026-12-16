//! Native mode detects the encoding of each text input and of each
//! `x_include` file. Compat mode keeps the Latin-1 fallback of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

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

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

struct Work(PathBuf);

impl Work {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weavon-encoding-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.0.join(name), bytes).expect("write file");
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq)]
struct Output {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Output {
    let mut command = Command::new(WEAVON);
    command
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn weavon");
    if let Some(bytes) = stdin
        && let Some(pipe) = child.stdin.take()
    {
        child_stdin::write(pipe, bytes);
    }
    let output = child.wait_with_output().expect("wait for weavon");
    Output {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn utf16(mark: &[u8], text: &str, unit: fn(u16) -> [u8; 2]) -> Vec<u8> {
    let mut bytes = mark.to_vec();
    for code_unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit(code_unit));
    }
    bytes
}

fn utf32(mark: &[u8], text: &str, unit: fn(u32) -> [u8; 4]) -> Vec<u8> {
    let mut bytes = mark.to_vec();
    for c in text.chars() {
        bytes.extend_from_slice(&unit(u32::from(c)));
    }
    bytes
}

fn encodings(text: &str) -> [(&'static str, Vec<u8>); 7] {
    let mut utf8 = b"\xEF\xBB\xBF".to_vec();
    utf8.extend_from_slice(text.as_bytes());
    [
        ("UTF-8 with a mark", utf8),
        ("UTF-16LE", utf16(b"\xFF\xFE", text, u16::to_le_bytes)),
        ("UTF-16BE", utf16(b"\xFE\xFF", text, u16::to_be_bytes)),
        (
            "UTF-32LE",
            utf32(b"\xFF\xFE\x00\x00", text, u32::to_le_bytes),
        ),
        (
            "UTF-32BE",
            utf32(b"\x00\x00\xFE\xFF", text, u32::to_be_bytes),
        ),
        (
            "UTF-16LE without a mark",
            utf16(b"", text, u16::to_le_bytes),
        ),
        (
            "UTF-16BE without a mark",
            utf16(b"", text, u16::to_be_bytes),
        ),
    ]
}

const MARKDOWN: &str = "# Zo\u{eb}\n\n\u{1f600} \u{20000} \u{201C}x\u{201D}\n";
const CSV: &str = "Name,Note\nZo\u{eb},\u{1f600}\u{20000}\n";

const WINDOWS_1252_BYTES: &[u8] = b"\x93Caf\xE9\x94 \x80 \x85 \x91x\x92 \x96 \x97 \x99";
const WINDOWS_1252_TEXT: &str =
    "\u{201C}Caf\u{e9}\u{201D} \u{20AC} \u{2026} \u{2018}x\u{2019} \u{2013} \u{2014} \u{2122}";

fn windows_1252_warning(name: &str) -> String {
    format!("{name} is not valid UTF-8, so Weavon read it as Windows-1252.")
}

mod encoding_detect {
    use super::*;

    #[test]
    fn markdown_input_reads_each_encoding() {
        let work = Work::new("markdown");
        work.write("doc.md", MARKDOWN.as_bytes());
        let expected = run(&work.0, &["doc.md", "-t", "html"], None);
        assert_eq!(expected.code, 0, "{}", expected.stderr);
        assert!(
            expected.stdout.contains("Zo\u{eb}</h1>")
                && expected
                    .stdout
                    .contains("<p>\u{1f600} \u{20000} \u{201C}x\u{201D}</p>"),
            "{}",
            expected.stdout
        );
        for (encoding, bytes) in encodings(MARKDOWN) {
            work.write("doc.md", &bytes);
            assert_eq!(
                run(&work.0, &["doc.md", "-t", "html"], None),
                expected,
                "{encoding}"
            );
            let piped = run(&work.0, &["-f", "markdown", "-t", "html"], Some(&bytes));
            assert_eq!(piped, expected, "standard input in {encoding}");
        }
    }

    #[test]
    fn markdown_input_that_is_not_utf8_reads_as_windows_1252() {
        let work = Work::new("markdown-1252");
        let mut bytes = WINDOWS_1252_BYTES.to_vec();
        bytes.push(b'\n');
        work.write("doc.md", &bytes);
        let out = run(&work.0, &["doc.md", "-t", "plain", "--eol=lf"], None);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(out.stdout, format!("{WINDOWS_1252_TEXT}\n"));
        assert!(
            out.stderr.contains(&windows_1252_warning("doc.md")),
            "{}",
            out.stderr
        );
        let strict = run(
            &work.0,
            &["doc.md", "-t", "plain", "--fail-if-warnings"],
            None,
        );
        assert_ne!(strict.code, 0, "{}", strict.stderr);
    }

    #[test]
    fn subcommands_and_book_builds_show_the_windows_1252_warning() {
        let work = Work::new("subcommands-1252");
        let mut bytes = b"# T\n\n".to_vec();
        bytes.extend_from_slice(WINDOWS_1252_BYTES);
        bytes.push(b'\n');
        work.write("ch.md", &bytes);
        work.write("weavon.yaml", b"output-dir: out\nchapters: [ch.md]\n");
        for args in [
            &["build", "--config", "weavon.yaml"][..],
            &["inspect", "ch.md"],
            &["chunk", "ch.md"],
        ] {
            let out = run(&work.0, args, None);
            assert_eq!(out.code, 0, "{args:?}: {}", out.stderr);
            assert_eq!(
                out.stderr.matches(&windows_1252_warning("ch.md")).count(),
                1,
                "{args:?}: {}",
                out.stderr
            );
        }
    }

    #[test]
    fn quiet_and_log_keep_one_windows_1252_warning() {
        let work = Work::new("quiet-1252");
        work.write("doc.md", WINDOWS_1252_BYTES);
        let warning = windows_1252_warning("doc.md");
        for format in ["human", "json", "sarif"] {
            let diagnostics = format!("--diagnostics={format}");
            let args = ["doc.md", "-t", "plain", diagnostics.as_str()];
            let loud = run(&work.0, &args, None);
            assert_eq!(loud.code, 0, "{format}: {}", loud.stderr);
            assert_eq!(
                loud.stderr.matches(&warning).count(),
                1,
                "{format}: {}",
                loud.stderr
            );
            let quiet = run(&work.0, &[&args[..], &["--quiet"]].concat(), None);
            assert_eq!(quiet.code, 0, "{format}: {}", quiet.stderr);
            assert!(
                !quiet.stderr.contains("W_NOT_UTF8_ENCODED") && !quiet.stderr.contains(&warning),
                "{format}: {}",
                quiet.stderr
            );
            if format == "json" {
                assert_eq!(quiet.stderr.trim_end(), "[]");
            }
        }

        let out = run(&work.0, &["doc.md", "-t", "plain", "--log=log.json"], None);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(out.stderr.matches(&warning).count(), 1, "{}", out.stderr);
        assert!(!out.stderr.contains("latin1"), "{}", out.stderr);
        let log = fs::read_to_string(work.0.join("log.json")).expect("read log.json");
        assert!(
            log.contains("\"type\": \"NotUTF8Encoded\"") && log.contains("\"source\": \"doc.md\""),
            "{log}"
        );
    }

    #[test]
    fn redact_keeps_the_windows_1252_warning_out_of_a_json_report_on_stderr() {
        let work = Work::new("redact-1252");
        work.write("doc.md", WINDOWS_1252_BYTES);
        let is_json = |text: &str| serde_json::from_str::<serde_json::Value>(text).is_ok();
        let out = run(&work.0, &["redact", "doc.md", "--report=json"], None);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert!(is_json(&out.stderr), "{}", out.stderr);
        for args in [
            &["redact", "doc.md", "--report=json", "-o", "out.md"][..],
            &["redact", "doc.md", "--report=json", "--dry-run"],
        ] {
            let out = run(&work.0, args, None);
            assert_eq!(out.code, 0, "{args:?}: {}", out.stderr);
            assert!(is_json(&out.stdout), "{args:?}: {}", out.stdout);
            assert_eq!(
                out.stderr.matches(&windows_1252_warning("doc.md")).count(),
                1,
                "{args:?}: {}",
                out.stderr
            );
        }
    }

    #[test]
    fn standard_input_in_utf16_or_utf32_gets_its_format_from_its_text() {
        let work = Work::new("sniff");
        let html = "<!DOCTYPE html><p>hi</p>";
        let json = r#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"hi"}]}]}"#;
        for (label, bytes) in [
            ("UTF-16LE HTML", utf16(b"", html, u16::to_le_bytes)),
            (
                "UTF-32BE HTML",
                utf32(b"\x00\x00\xFE\xFF", html, u32::to_be_bytes),
            ),
            (
                "UTF-32BE JSON",
                utf32(b"\x00\x00\xFE\xFF", json, u32::to_be_bytes),
            ),
        ] {
            let out = run(&work.0, &["-t", "plain", "--eol=lf"], Some(&bytes));
            assert_eq!(
                (out.code, out.stdout.as_str()),
                (0, "hi\n"),
                "{label}: {}",
                out.stderr
            );
        }
    }

    #[test]
    fn csv_input_reads_each_encoding() {
        let work = Work::new("csv");
        work.write("data.csv", CSV.as_bytes());
        let expected = run(&work.0, &["data.csv", "-t", "html"], None);
        assert_eq!(expected.code, 0, "{}", expected.stderr);
        assert!(
            expected.stdout.contains("<td>\u{1f600}\u{20000}</td>"),
            "{}",
            expected.stdout
        );
        for (encoding, bytes) in encodings(CSV) {
            work.write("data.csv", &bytes);
            assert_eq!(
                run(&work.0, &["data.csv", "-t", "html"], None),
                expected,
                "{encoding}"
            );
        }
        let mut bytes = b"Name,Note\nA,".to_vec();
        bytes.extend_from_slice(WINDOWS_1252_BYTES);
        work.write("data.csv", &bytes);
        let out = run(&work.0, &["data.csv", "-t", "html"], None);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert!(
            out.stdout
                .contains(&format!("<td>{WINDOWS_1252_TEXT}</td>")),
            "{}",
            out.stdout
        );
        assert!(
            out.stderr.contains(&windows_1252_warning("data.csv")),
            "{}",
            out.stderr
        );
    }

    #[test]
    fn csv_and_tsv_includes_read_each_encoding() {
        let tsv = CSV.replace(',', "\t");
        let args = ["-f", "markdown+x_include", "-t", "html", "doc.md"];
        let work = Work::new("include");
        work.write("doc.md", b"!include t.csv\n\n!include t.tsv\n");
        work.write("t.csv", CSV.as_bytes());
        work.write("t.tsv", tsv.as_bytes());
        let expected = run(&work.0, &args, None);
        assert_eq!(expected.code, 0, "{}", expected.stderr);
        assert_eq!(
            expected
                .stdout
                .matches("<td>\u{1f600}\u{20000}</td>")
                .count(),
            2,
            "{}",
            expected.stdout
        );
        for ((encoding, csv), (_, tsv)) in encodings(CSV).into_iter().zip(encodings(&tsv)) {
            work.write("t.csv", &csv);
            work.write("t.tsv", &tsv);
            assert_eq!(run(&work.0, &args, None), expected, "{encoding}");
        }

        let mut csv = b"Name,Note\nA,".to_vec();
        csv.extend_from_slice(WINDOWS_1252_BYTES);
        let mut tsv = b"Name\tNote\nA\t".to_vec();
        tsv.extend_from_slice(WINDOWS_1252_BYTES);
        work.write("t.csv", &csv);
        work.write("t.tsv", &tsv);
        let out = run(&work.0, &args, None);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(
            out.stdout
                .matches(&format!("<td>{WINDOWS_1252_TEXT}</td>"))
                .count(),
            2,
            "{}",
            out.stdout
        );
        for name in ["t.csv", "t.tsv"] {
            assert!(
                out.stderr.contains(&windows_1252_warning(name)),
                "{}",
                out.stderr
            );
        }
    }

    #[test]
    fn malformed_text_after_a_byte_order_mark_is_an_error() {
        let cases: [(&[u8], &str); 5] = [
            (
                b"\xFF\xFEh\x00i",
                "the UTF-16LE text ends inside a character at byte offset 4",
            ),
            (
                b"\xFE\xFF\x00a\xD8\x00\x00b",
                "the UTF-16BE text has the unpaired surrogate D800 at byte offset 4",
            ),
            (
                b"\xFF\xFE\x00\x00a\x00\x00\x00\x00\x00\x11\x00",
                "the UTF-32LE text has the invalid code point 110000 at byte offset 8",
            ),
            (
                b"\xFF\xFE\x00\x00a\x00\x00",
                "the UTF-32LE text ends inside a character at byte offset 4",
            ),
            (
                b"\xEF\xBB\xBFcaf\xE9 x",
                "the UTF-8 text has the invalid byte E9 at byte offset 6",
            ),
        ];
        let work = Work::new("malformed");
        work.write("doc.md", b"!include bad.md\n");
        for (bytes, problem) in cases {
            work.write("bad.md", bytes);
            let out = run(&work.0, &["bad.md", "-t", "html"], None);
            assert_eq!(out.code, 64, "{problem}: {}", out.stderr);
            assert!(out.stdout.is_empty(), "{problem}");
            assert!(
                out.stderr.contains(&format!("bad.md: {problem}")),
                "{problem}: {}",
                out.stderr
            );

            let out = run(
                &work.0,
                &["-f", "markdown+x_include", "-t", "html", "doc.md"],
                None,
            );
            assert_eq!(out.code, 4, "{problem}: {}", out.stderr);
            assert!(
                out.stderr.contains(&format!("bad.md: {problem}")),
                "{problem}: {}",
                out.stderr
            );
        }
    }

    /// The expected bytes and exit codes come from black-box runs of the
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> binary.
    #[test]
    fn compat_mode_keeps_the_latin1_fallback_and_the_utf8_errors() {
        let work = Work::new("compat");
        work.write("latin.md", b"caf\xE9 \x93q\x94\n");
        work.write("u16.md", b"\xFF\xFEh\x00i\x00\n\x00");
        work.write("h.html", b"caf\xE9\n");
        type Case<'a> = (&'a [&'a str], Option<&'a [u8]>, Output);
        let cases: [Case; 4] = [
            (
                &["--compat=pandoc", "latin.md", "-t", "native", "--eol=lf"],
                None,
                Output {
                    code: 0,
                    stdout: "[ Para [ Str \"caf\\233\" , Space , Str \"\\147q\\148\" ] ]\n".into(),
                    stderr: "[WARNING] latin.md is not UTF-8 encoded: falling back to latin1.\n"
                        .into(),
                },
            ),
            (
                &["--compat=pandoc", "u16.md", "-t", "native", "--eol=lf"],
                None,
                Output {
                    code: 0,
                    stdout:
                        "[ Para [ Str \"\\255\\254h\\NULi\\NUL\" , SoftBreak , Str \"\\NUL\" ]\n]\n"
                            .into(),
                    stderr: "[WARNING] u16.md is not UTF-8 encoded: falling back to latin1.\n"
                        .into(),
                },
            ),
            (
                &["--compat=pandoc", "-s", "-H", "h.html", "-t", "html"],
                Some(b"hi\n"),
                Output {
                    code: 92,
                    stdout: String::new(),
                    stderr: "UTF-8 decoding error in 'h.html' at byte offset 4 ( a).\n\
                             The input must be a UTF-8 encoded text.\n"
                        .into(),
                },
            ),
            (
                &["--compat=pandoc", "-f", "json", "-t", "native"],
                Some(b"{\"x\":\"\xE9\"}"),
                Output {
                    code: 64,
                    stdout: String::new(),
                    stderr: "[WARNING] input is not UTF-8 encoded: falling back to latin1.\n\
                             JSON parse error: Error in $: JSON missing pandoc-api-version.\n"
                        .into(),
                },
            ),
        ];
        for (args, stdin, expected) in cases {
            assert_eq!(run(&work.0, args, stdin), expected, "{args:?}");
        }
    }
}
