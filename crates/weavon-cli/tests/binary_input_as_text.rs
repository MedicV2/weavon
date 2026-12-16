//! End-to-end tests ensuring binary inputs are rejected when read by text
//! readers in convert mode, compat mode, and native subcommands.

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
            "weavon-bin-text-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write_bytes(&self, rel: &str, bytes: &[u8]) {
        let full = self.path(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, bytes).expect("write bytes");
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Output {
    code: i32,
    stdout: Vec<u8>,
    stderr: String,
}

fn run(dir: &Path, args: &[&str], stdin_bytes: Option<&[u8]>) -> Output {
    let mut cmd = Command::new(WEAVON);
    cmd.args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn weavon");
    if let Some(bytes) = stdin_bytes
        && let Some(stdin) = child.stdin.take()
    {
        child_stdin::write(stdin, bytes);
    }
    let out = child.wait_with_output().expect("wait for weavon");
    Output {
        code: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn expected_binary_stderr(name: &str) -> String {
    format!("{}\n", weavon::input_not_text_error(name))
}

fn generate_binary_doc(dir: &Path, fmt: &str, filename: &str) {
    let out = run(
        dir,
        &["-f", "markdown", "-t", fmt, "-o", filename],
        Some(b"# B\n\ntext b\n"),
    );
    assert_eq!(out.code, 0, "generate {filename}: {}", out.stderr);
}

#[test]
fn two_input_case_matches_pandoc_for_all_binary_formats() {
    let work = Work::new("two-input");
    work.write_bytes("a.md", b"# A\n\ntext a\n");
    for (fmt, name) in [
        ("docx", "b.docx"),
        ("odt", "b.odt"),
        ("epub", "b.epub"),
        ("pptx", "b.pptx"),
    ] {
        generate_binary_doc(&work.0, fmt, name);
    }
    work.write_bytes("b.xlsx", b"PK\x03\x04\x14\x00\x00\x00\x08\x00\xff\x00");
    work.write_bytes(
        "b.pdf",
        b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<<>>\nendobj\n%%EOF\n",
    );
    work.write_bytes("b.doc", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1\x00\x00");
    work.write_bytes("b.djvu", b"AT&TFORM\x00\x00\x00\x10DJVU\xff\x00");

    for name in [
        "b.docx", "b.odt", "b.epub", "b.pptx", "b.xlsx", "b.pdf", "b.doc", "b.djvu",
    ] {
        let out = run(&work.0, &["a.md", name, "-t", "markdown"], None);
        assert_eq!(out.code, 95, "{name}: {}", out.stderr);
        assert!(out.stdout.is_empty(), "{name}: non-empty stdout");
        assert_eq!(out.stderr, expected_binary_stderr(name), "{name}");
    }
}

#[test]
fn mixed_inputs_refused() {
    let work = Work::new("mixed");
    work.write_bytes("notes.md", b"# Text\n");
    generate_binary_doc(&work.0, "docx", "report.docx");

    let unpack = "couldn't unpack docx container: \
                  Did not find end of central directory signature\n";
    let not_text = &expected_binary_stderr("report.docx");
    for mode in [&["--compat=pandoc"][..], &[][..]] {
        for (inputs, code, stderr) in [
            (["report.docx", "notes.md"], 63, unpack),
            (["notes.md", "report.docx"], 95, not_text),
        ] {
            let args = [mode, &inputs[..], &["-o", "out.html"]].concat();
            let out = run(&work.0, &args, None);
            assert_eq!(out.code, code, "{args:?}: {}", out.stderr);
            assert_eq!(out.stderr, stderr, "{args:?}");
            assert!(out.stdout.is_empty(), "{args:?}");
            assert!(!work.path("out.html").exists(), "{args:?}");
        }
    }
}

#[test]
fn text_readers_stdin_file_scope_and_defaults_reject_binary_data() {
    let work = Work::new("readers-flags");
    work.write_bytes("a.md", b"# A\n\ntext a\n");
    generate_binary_doc(&work.0, "docx", "b.docx");
    let docx_bytes = fs::read(work.path("b.docx")).expect("read b.docx");

    // All text readers reject binary input with exit 95 and empty stdout.
    for reader in [
        "markdown", "html", "latex", "rst", "org", "csv", "json", "native",
    ] {
        let out = run(&work.0, &["-f", reader, "b.docx", "-t", "markdown"], None);
        assert_eq!(out.code, 95, "reader={reader}: {}", out.stderr);
        assert!(out.stdout.is_empty(), "reader={reader}");
        assert_eq!(out.stderr, expected_binary_stderr("b.docx"));
    }

    // Explicit -f markdown from stdin and compat-mode stdin without -f.
    for args in [
        &["-f", "markdown", "-t", "markdown"][..],
        &["--compat=pandoc", "-t", "markdown"][..],
    ] {
        let out = run(&work.0, args, Some(&docx_bytes));
        assert_eq!(out.code, 95, "{args:?}: {}", out.stderr);
        assert!(out.stdout.is_empty(), "{args:?}");
        assert_eq!(out.stderr, expected_binary_stderr(""));
    }

    // --file-scope
    let scoped = run(
        &work.0,
        &["--file-scope", "a.md", "b.docx", "-t", "markdown"],
        None,
    );
    assert_eq!(scoped.code, 95, "{}", scoped.stderr);
    assert!(scoped.stdout.is_empty());
    assert_eq!(scoped.stderr, expected_binary_stderr("b.docx"));

    // -d defaults file with input-files
    work.write_bytes(
        "defaults.yaml",
        b"input-files:\n  - a.md\n  - b.docx\nto: markdown\n",
    );
    let defaults = run(&work.0, &["-d", "defaults.yaml"], None);
    assert_eq!(defaults.code, 95, "{}", defaults.stderr);
    assert!(defaults.stdout.is_empty());
    assert_eq!(defaults.stderr, expected_binary_stderr("b.docx"));
}

#[test]
fn native_subcommands_reject_binary_inputs_as_text() {
    let work = Work::new("subcommands");
    work.write_bytes("a.md", b"# A\n\ntext a\n");
    generate_binary_doc(&work.0, "docx", "b.docx");
    work.write_bytes(
        "b.pdf",
        b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<<>>\nendobj\n%%EOF\n",
    );
    work.write_bytes("plain.zip", b"PK\x03\x04\x14\x00\x00\x00\x08\x00\xff\x00");
    work.write_bytes("data.csv", b"name\nAlice\n");
    work.write_bytes(
        "weavon.yaml",
        b"output-dir: book_out\nchapters: [a.md, plain.zip]\n",
    );
    work.write_bytes("src_dir/fake.md", &fs::read(work.path("b.docx")).unwrap());
    work.write_bytes("inc.md", b"# Inc\n\n!include b.docx\n");

    for (label, args) in [
        ("inspect", &["inspect", "-f", "markdown", "b.docx"][..]),
        ("inspect zip", &["inspect", "plain.zip"][..]),
        ("lint", &["lint", "-f", "markdown", "b.docx"][..]),
        ("diff", &["diff", "-f", "markdown", "a.md", "b.docx"][..]),
        (
            "audit",
            &["audit", "-f", "markdown", "b.docx", "-t", "html"][..],
        ),
        ("extract", &["extract", "-f", "markdown", "b.docx"][..]),
        ("chunk", &["chunk", "-f", "markdown", "b.docx"][..]),
        ("redact", &["redact", "-f", "markdown", "b.docx"][..]),
        (
            "merge pdf tpl",
            &[
                "merge",
                "b.pdf",
                "--data",
                "data.csv",
                "--output-dir",
                "merge_out",
            ][..],
        ),
        ("build book", &["build", "--config", "weavon.yaml"][..]),
        (
            "x_include",
            &["-f", "markdown+x_include", "inc.md", "-t", "markdown"][..],
        ),
    ] {
        let out = run(&work.0, args, None);
        assert_eq!(out.code, 95, "{label}: stderr={}", out.stderr);
        assert!(out.stdout.is_empty(), "{label}: non-empty stdout");
        assert!(
            out.stderr.contains("received binary data from "),
            "{label}: stderr={}",
            out.stderr
        );
    }

    // Directory build fails instead of writing raw binary bytes into output HTML.
    let dir_build = run(
        &work.0,
        &["build", "src_dir", "--output-dir", "dir_out"],
        None,
    );
    assert_ne!(dir_build.code, 0, "dir build should fail on binary .md");
    assert!(
        !work.path("dir_out/fake.html").exists(),
        "binary bytes must not be written to fake.html"
    );
}
