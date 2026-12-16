//! Regression tests covering CLI ergonomics, `init`, `build`, `preview`,
//! `merge`, embedded PDF `--css`, and setup/doctor/completions/git-setup/diff fixes.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed program start or file read stops the test"
)]

mod child_stdin;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

// Minimal valid 1x1 red PNG.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

struct Work(PathBuf);

impl Work {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("weavon-ergo-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, text: &str) {
        let full = self.path(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, text).expect("write text");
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

struct RunOutput {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_in(dir: &Path, args: &[&str]) -> RunOutput {
    run_in_with(dir, args, None, |_| {})
}

/// The trust folder of a run in `dir`: `.state` in the work folder that
/// holds `dir`, so the `Drop` of the work folder removes it.
fn trust_state(dir: &Path) -> PathBuf {
    let temp = std::env::temp_dir();
    dir.ancestors()
        .find(|folder| folder.parent() == Some(temp.as_path()))
        .unwrap_or(dir)
        .join(".state")
}

fn run_in_with(
    dir: &Path,
    args: &[&str],
    stdin_data: Option<&[u8]>,
    configure: impl FnOnce(&mut Command),
) -> RunOutput {
    let mut cmd = Command::new(WEAVON);
    cmd.current_dir(dir)
        .args(args)
        .env_remove("WEAVON_COMPAT")
        .env("XDG_STATE_HOME", trust_state(dir))
        .env("LOCALAPPDATA", trust_state(dir))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    configure(&mut cmd);
    let mut child = cmd.spawn().expect("spawn weavon");
    if let Some(bytes) = stdin_data {
        child_stdin::write(child.stdin.take().expect("stdin"), bytes);
    }
    let output = child.wait_with_output().expect("wait weavon");
    RunOutput {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[test]
fn init_and_parent_config_do_not_hijack_explicit_output_extensions() {
    let work = Work::new("init-output-ext");
    let init = run_in(&work.0, &["init"]);
    assert_eq!(init.code, 0, "{}", init.stderr);
    let starter = fs::read_to_string(work.path("weavon.yaml")).expect("read starter");
    assert!(
        !starter.lines().any(|l| l.starts_with("to:")),
        "starter weavon.yaml must not set top-level to: {starter}"
    );

    let sub = work.path("nested/sub");
    fs::create_dir_all(&sub).expect("mkdir sub");
    work.write("nested/sub/notes.md", "# Title\n\nHello **world**.\n");

    for (out, magic) in [
        ("notes.docx", &b"PK\x03\x04"[..]),
        ("notes.epub", &b"PK\x03\x04"[..]),
        ("notes.odt", &b"PK\x03\x04"[..]),
        ("notes.pdf", &b"%PDF-"[..]),
    ] {
        let res = run_in(&sub, &["notes.md", "-o", out]);
        assert_eq!(res.code, 0, "{out}: {}", res.stderr);
        let bytes = fs::read(sub.join(out)).expect("read output");
        assert!(
            bytes.starts_with(magic),
            "{out} did not start with expected magic bytes: {:?}",
            &bytes[..bytes.len().min(16)]
        );
    }
    let tex = run_in(&sub, &["notes.md", "-o", "notes.tex"]);
    assert_eq!(tex.code, 0, "{}", tex.stderr);
    let tex_text = fs::read_to_string(sub.join("notes.tex")).expect("read tex");
    assert!(
        tex_text.contains("\\section") && !tex_text.contains("<h1"),
        "expected LaTeX output, got: {tex_text}"
    );

    // Even when a weavon.yaml explicitly sets `to: html`, `-o notes.docx` must win,
    // while stdout (no `-o`) still respects `to: html`.
    work.write("explicit/weavon.yaml", "to: html\n");
    work.write("explicit/doc.md", "# Explicit\n\nBody.\n");
    let explicit_dir = work.path("explicit");
    let docx = run_in(&explicit_dir, &["doc.md", "-o", "doc.docx"]);
    assert_eq!(docx.code, 0, "{}", docx.stderr);
    assert!(
        fs::read(explicit_dir.join("doc.docx"))
            .unwrap()
            .starts_with(b"PK\x03\x04")
    );
    let stdout_html = run_in(&explicit_dir, &["doc.md"]);
    assert_eq!(stdout_html.code, 0, "{}", stdout_html.stderr);
    assert!(stdout_html.stdout.contains("<h1"), "{}", stdout_html.stdout);

    // A parent multi-target book weavon.yaml must not hijack or emit trust warnings
    // on unrelated one-off conversions in a child folder.
    work.write(
        "bookparent/weavon.yaml",
        "\
title: Parent Book
from: markdown+x_include
bibliography: refs.bib
chapters: [ch1.md]
targets:
  html: {}
",
    );
    work.write("bookparent/sub/oneoff.md", "# One-off\n\nText.\n");
    let oneoff = run_in(
        &work.path("bookparent/sub"),
        &["oneoff.md", "-o", "oneoff.docx"],
    );
    assert_eq!(oneoff.code, 0, "{}", oneoff.stderr);
    assert!(
        !oneoff.stderr.contains("weavon trust"),
        "parent book weavon.yaml must not spam trust warnings: {}",
        oneoff.stderr
    );
    assert!(
        fs::read(work.path("bookparent/sub/oneoff.docx"))
            .unwrap()
            .starts_with(b"PK\x03\x04")
    );
}

#[test]
fn starter_templates_are_clean_consistent_and_build_without_trust() {
    let work = Work::new("starter-templates");

    let resume_dir = work.path("resume");
    let resume_init = run_in(
        &work.0,
        &[
            "init",
            "--template",
            "resume",
            "--dir",
            resume_dir.to_str().unwrap(),
        ],
    );
    assert_eq!(resume_init.code, 0, "{}", resume_init.stderr);
    assert!(
        resume_init
            .stdout
            .ends_with("Build with:\n  weavon build\n"),
        "{}",
        resume_init.stdout
    );
    let resume_build = run_in(&resume_dir, &["build"]);
    assert_eq!(resume_build.code, 0, "{}", resume_build.stderr);
    let resume_text = run_in(
        &resume_dir,
        &["-s", "-f", "pdf", "-t", "plain", "dist/resume.pdf"],
    );
    assert_eq!(resume_text.code, 0, "{}", resume_text.stderr);
    assert_eq!(
        resume_text.stdout.matches("Jordan Taylor").count(),
        1,
        "resume should show name once:\n{}",
        resume_text.stdout
    );

    let report_dir = work.path("report");
    assert_eq!(
        run_in(
            &work.0,
            &[
                "init",
                "--template",
                "report",
                "--dir",
                report_dir.to_str().unwrap()
            ]
        )
        .code,
        0
    );
    let report_build = run_in(&report_dir, &["build"]);
    assert_eq!(report_build.code, 0, "{}", report_build.stderr);

    let invoice_dir = work.path("invoice");
    assert_eq!(
        run_in(
            &work.0,
            &[
                "init",
                "--template",
                "invoice",
                "--dir",
                invoice_dir.to_str().unwrap()
            ]
        )
        .code,
        0
    );
    let invoice_build = run_in(&invoice_dir, &["build"]);
    assert_eq!(invoice_build.code, 0, "{}", invoice_build.stderr);
    assert!(
        !invoice_build.stderr.contains("WARNING"),
        "{}",
        invoice_build.stderr
    );
    let inv_text = run_in(
        &invoice_dir,
        &["-s", "-f", "pdf", "-t", "plain", "dist/invoice.pdf"],
    );
    assert_eq!(inv_text.code, 0, "{}", inv_text.stderr);
    assert_eq!(
        inv_text.stdout.matches("Northwind Studio LLC").count(),
        1,
        "{}",
        inv_text.stdout
    );
    assert!(
        !inv_text.stdout.contains("$6,150.00"),
        "stale hardcoded summary total must not exist:\n{}",
        inv_text.stdout
    );
    // Editing items.csv changes the rendered total cleanly with zero stale discrepancy.
    fs::write(
        invoice_dir.join("items.csv"),
        "Item,Hours,Rate,Amount\nConsulting,10,$200,$2000\nTotal Due,10,-,$2000\n",
    )
    .unwrap();
    let rebuilt = run_in(&invoice_dir, &["build", "--no-cache"]);
    assert_eq!(rebuilt.code, 0, "{}", rebuilt.stderr);
    let inv_text2 = run_in(
        &invoice_dir,
        &["-s", "-f", "pdf", "-t", "plain", "dist/invoice.pdf"],
    );
    assert!(inv_text2.stdout.contains("$2000"), "{}", inv_text2.stdout);
    assert!(!inv_text2.stdout.contains("$6150"), "{}", inv_text2.stdout);

    // Slides: single title slide (no duplicate consecutive "Quarterly Architecture Review").
    let slides_dir = work.path("slides");
    assert_eq!(
        run_in(
            &work.0,
            &[
                "init",
                "--template",
                "slides",
                "--dir",
                slides_dir.to_str().unwrap()
            ]
        )
        .code,
        0
    );
    let slides_build = run_in(&slides_dir, &["build"]);
    assert_eq!(slides_build.code, 0, "{}", slides_build.stderr);
    let slides_text = run_in(
        &slides_dir,
        &["-s", "-f", "pdf", "-t", "plain", "dist/slides.pdf"],
    );
    assert_eq!(
        slides_text
            .stdout
            .matches("Quarterly Architecture Review")
            .count(),
        1,
        "{}",
        slides_text.stdout
    );
}

#[test]
fn main_cli_css_flag_wires_into_embedded_pdf_and_pdf_standard_aliases_work() {
    let work = Work::new("pdf-css-and-standards");
    work.write("doc.md", "# Styled\n\nParagraph text.\n");
    work.write("page.css", "@page { size: 400pt 600pt; margin: 72pt; }\n");
    work.write("extra.css", "h1 { color: #112233; }\n");

    let styled = run_in(
        &work.0,
        &[
            "doc.md",
            "-c",
            "page.css",
            "--css",
            "extra.css",
            "-o",
            "styled.pdf",
        ],
    );
    assert_eq!(styled.code, 0, "{}", styled.stderr);
    let raw_styled = fs::read(work.path("styled.pdf")).expect("read styled.pdf");
    let raw_text = String::from_utf8_lossy(&raw_styled);
    assert!(
        raw_text.contains("/MediaBox [0 0 400 600]"),
        "expected CSS @page size 400x600 in MediaBox"
    );

    // Sandbox allows explicit CLI --css, while still working offline/sandboxed.
    let sandboxed = run_in(
        &work.0,
        &["--sandbox", "doc.md", "--css", "page.css", "-o", "sb.pdf"],
    );
    assert_eq!(sandboxed.code, 0, "{}", sandboxed.stderr);
    assert!(
        String::from_utf8_lossy(&fs::read(work.path("sb.pdf")).unwrap())
            .contains("/MediaBox [0 0 400 600]")
    );

    // Both short (a-2u, a-2b, ua-1) and prefixed (pdfa-2u, pdfa-2b, pdfua-1) forms work.
    let pdfa2b = run_in(
        &work.0,
        &["doc.md", "--pdf-standard=pdfa-2b", "-o", "std-pdfa2b.pdf"],
    );
    assert_eq!(pdfa2b.code, 0, "pdfa-2b: {}", pdfa2b.stderr);

    for (std_flag, check_flag) in [
        ("pdfa-2u", "a-2u"),
        ("a-2u", "pdfa-2u"),
        ("a-2u", "pdfa-2b"),
        ("a-2u", "a-2b"),
        ("pdfua-1", "ua-1"),
        ("ua-1", "pdfua-1"),
        ("pdfa-2u,pdfua-1", "all"),
    ] {
        let out_name = format!(
            "std-{}-{}.pdf",
            std_flag.replace(',', "_"),
            check_flag.replace(',', "_")
        );
        let res = run_in(
            &work.0,
            &[
                "doc.md",
                &format!("--pdf-standard={std_flag}"),
                &format!("--pdf-check={check_flag}"),
                "-o",
                &out_name,
            ],
        );
        assert_eq!(
            res.code, 0,
            "standard={std_flag} check={check_flag}: {}",
            res.stderr
        );
    }

    // --help, --help-all, and `help convert` document --css and -V pdf-css.
    for args in [
        &["--help"][..],
        &["--help-all"][..],
        &["help", "convert"][..],
    ] {
        let h = run_in(&work.0, args);
        assert_eq!(h.code, 0, "{}", h.stderr);
        assert!(h.stdout.contains("--css"), "{args:?}:\n{}", h.stdout);
        assert!(h.stdout.contains("pdf-css"), "{args:?}:\n{}", h.stdout);
    }
}

#[test]
fn build_book_flags_relative_images_link_rewriting_clean_flags_and_no_self_collision() {
    let work = Work::new("build-ergonomics");

    // 1. Book build accepts --toc=false, -M, -V, --css, --number-sections=false without --target all.
    work.write(
        "book/weavon.yaml",
        "\
title: Test Book
toc: true
number-sections: true
chapters: [sub/ch1.md, sub/ch2.md]
targets:
  html: {}
",
    );
    work.write_bytes("book/sub/pic.png", TINY_PNG);
    work.write("book/extra.css", "body { background: #fafafa; }\n");
    work.write(
        "book/sub/ch1.md",
        "# Chapter One\n\n![Pic](pic.png)\n\nSee [next](ch2.md).\n",
    );
    work.write("book/sub/ch2.md", "# Chapter Two\n\nDone.\n");

    let book_dir = work.path("book");
    work.write("book/dist/index.html", "OLD_STALE_OUTPUT");
    let res = run_in(
        &book_dir,
        &[
            "build",
            "--config",
            "weavon.yaml",
            "--toc=false",
            "--number-sections=false",
            "-M",
            "subtitle=Overridden",
            "-V",
            "custom=1",
            "--css",
            "extra.css",
            "--clean-output",
            "--force",
        ],
    );
    assert_eq!(res.code, 0, "{}", res.stderr);
    let html = fs::read_to_string(book_dir.join("dist/index.html")).expect("book html");
    assert!(
        !html.contains("OLD_STALE_OUTPUT"),
        "--clean-output should replace prior output files"
    );
    assert!(
        !html.contains("<nav id=\"book-toc\""),
        "--toc=false must suppress book TOC"
    );
    assert!(
        html.contains("#fafafa"),
        "CLI --css must apply to book HTML"
    );
    assert!(
        book_dir.join("dist/sub/pic.png").is_file(),
        "book HTML build must copy referenced local images into output dir"
    );
    assert!(
        !html.contains("href=\"ch2.md\"") && html.contains("href=\"#chapter-two\""),
        "book HTML build must rewrite local chapter .md links to anchors: {html}"
    );

    // 2. Folder build resolves relative images against each input file's directory,
    //    copies assets into output dir, rewrites local .md links to .html, and
    //    supports --clean-markup without deleting output files.
    work.write_bytes("docs/nested/logo.png", TINY_PNG);
    work.write(
        "docs/nested/index.md",
        "# Index\n\n![Logo](logo.png)\n\nRead [Guide](guide.md#intro).\n",
    );
    work.write("docs/nested/guide.md", "# Guide\n\nHello.\n");
    let folder_res = run_in(
        &work.0,
        &["build", "docs", "--output-dir", "site", "-t", "html"],
    );
    assert_eq!(folder_res.code, 0, "{}", folder_res.stderr);
    assert!(
        work.path("site/nested/logo.png").is_file(),
        "folder build must copy relative image from input file dir into output dir"
    );
    let index_html = fs::read_to_string(work.path("site/nested/index.html")).expect("index.html");
    assert!(
        index_html.contains("href=\"guide.html#intro\""),
        "folder build must rewrite local .md links to .html: {index_html}"
    );

    let clean_markup_res = run_in(
        &work.0,
        &[
            "build",
            "docs",
            "--output-dir",
            "llm-out",
            "-t",
            "llm-markdown",
            "--clean-markup",
        ],
    );
    assert_eq!(clean_markup_res.code, 0, "{}", clean_markup_res.stderr);
    assert!(work.path("llm-out/nested/index.md").is_file());

    // 3. Running `weavon build . --output-dir .` twice skips generated HTML outputs cleanly.
    work.write("inplace/note.md", "# Inplace\n\nBody.\n");
    let inplace_dir = work.path("inplace");
    let pass1 = run_in(&inplace_dir, &["build", ".", "--output-dir", "."]);
    assert_eq!(pass1.code, 0, "{}", pass1.stderr);
    assert!(inplace_dir.join("note.html").is_file());
    let pass2 = run_in(&inplace_dir, &["build", ".", "--output-dir", "."]);
    assert_eq!(
        pass2.code, 0,
        "second `weavon build .` must skip generated output files: {}",
        pass2.stderr
    );
}

#[test]
fn preview_serves_local_images_blocks_traversal_and_escapes_and_injects_css() {
    let work = Work::new("preview-assets");
    work.write("outside_secret.txt", "TOP_SECRET_VALUE\n");
    work.write_bytes("site/dot.png", TINY_PNG);
    work.write("site/doc.md", "# Live Doc\n\n![Dot](dot.png)\n");

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            work.path("outside_secret.txt"),
            work.path("site/escape.txt"),
        )
        .expect("create escape symlink");
    }

    let mut child = Command::new(WEAVON)
        .current_dir(work.path("site"))
        .args(["preview", "doc.md", "--port", "0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn preview");

    let stderr = child.stderr.take().expect("stderr");
    let mut reader = BufReader::new(stderr);
    let mut url = String::new();
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        if let Some(found) = line
            .split_whitespace()
            .find(|tok| tok.starts_with("http://"))
        {
            url = found.trim_end_matches('/').to_owned();
            break;
        }
        line.clear();
    }
    assert!(!url.is_empty(), "preview did not print URL");
    let addr = url.strip_prefix("http://").expect("http://");

    let http_get = |path: &str| -> (u16, String, Vec<u8>) {
        let mut stream = TcpStream::connect(addr).expect("connect preview");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).expect("send req");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("read resp");
        let split = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("http header split");
        let header = String::from_utf8_lossy(&buf[..split]).into_owned();
        let status = header
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (status, header, buf[split + 4..].to_vec())
    };

    // 1. Local image served with 200 and image/png.
    let (status, headers, body) = http_get("/dot.png");
    assert_eq!(status, 200, "{headers}");
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("content-type: image/png"),
        "{headers}"
    );
    assert_eq!(body, TINY_PNG);

    // 2. Traversal and symlink escape blocked with 403.
    for blocked in ["/../outside_secret.txt", "/%2e%2e/outside_secret.txt"] {
        let (st, _, b) = http_get(blocked);
        assert_eq!(st, 403, "{blocked} should be 403");
        assert!(!String::from_utf8_lossy(&b).contains("TOP_SECRET_VALUE"));
    }
    #[cfg(unix)]
    {
        let (st, _, b) = http_get("/escape.txt");
        assert_eq!(st, 403, "symlink escape should be 403");
        assert!(!String::from_utf8_lossy(&b).contains("TOP_SECRET_VALUE"));
    }

    // 3. /content has img-src 'self' data: CSP, readable default CSS, and data-source-line.
    let (cst, cheaders, cbody) = http_get("/content");
    assert_eq!(cst, 200, "{cheaders}");
    assert!(
        cheaders.contains("img-src 'self' data:"),
        "CSP must allow self images: {cheaders}"
    );
    let ctext = String::from_utf8_lossy(&cbody);
    assert!(ctext.contains("<style>"), "default CSS missing: {ctext}");
    assert!(
        ctext.contains("data-source-line"),
        "source-line attributes missing: {ctext}"
    );

    // 4. Shell HTML uses WebSocket with EventSource fallback only (no duplicate subscriptions).
    let (sst, _, sbody) = http_get("/");
    assert_eq!(sst, 200);
    let stext = String::from_utf8_lossy(&sbody);
    assert!(
        stext.contains("const startSse=") && stext.contains("ws.onerror=()=>{if(!opened)"),
        "preview shell should isolate EventSource as WebSocket fallback: {stext}"
    );

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn merge_ergonomics_dry_run_standalone_strict_dotfile_conflict_and_keep_going() {
    let work = Work::new("merge-ergo");
    work.write("tpl.md", "# Hi {{name}}\n\nMissing: {{ghost}}\n");
    work.write("data.csv", "id,name\n1,Alice\n");

    // 1. --dry-run validates --from eagerly.
    let bad_from = run_in(
        &work.0,
        &[
            "merge",
            "tpl.md",
            "--data",
            "data.csv",
            "--from",
            "no-such-reader",
            "--output-dir",
            "out1",
            "--dry-run",
        ],
    );
    assert_ne!(bad_from.code, 0, "dry-run must reject unknown --from");

    // 2. HTML omits standalone wrapper without -s, includes weavon generator with -s,
    //    and warns on undefined placeholders by default.
    let frag = run_in(
        &work.0,
        &[
            "merge",
            "tpl.md",
            "--data",
            "data.csv",
            "--output-dir",
            "out-frag",
            "--filename",
            "{{id}}.html",
        ],
    );
    assert_eq!(frag.code, 0, "{}", frag.stderr);
    assert!(
        frag.stderr.contains("undefined placeholder") && frag.stderr.contains("ghost"),
        "{}",
        frag.stderr
    );
    let frag_html = fs::read_to_string(work.path("out-frag/1.html")).unwrap();
    assert!(!frag_html.contains("<!DOCTYPE html>"), "{frag_html}");

    let standalone = run_in(
        &work.0,
        &[
            "merge",
            "tpl.md",
            "--data",
            "data.csv",
            "--output-dir",
            "out-sa",
            "--filename",
            "{{id}}.html",
            "-s",
        ],
    );
    assert_eq!(standalone.code, 0, "{}", standalone.stderr);
    let sa_html = fs::read_to_string(work.path("out-sa/1.html")).unwrap();
    assert!(
        sa_html.contains(&format!("content=\"weavon {}\"", weavon::WEAVON_VERSION)),
        "{sa_html}"
    );

    // 3. --strict fails on undefined placeholders (including in --dry-run).
    let strict = run_in(
        &work.0,
        &[
            "merge",
            "tpl.md",
            "--data",
            "data.csv",
            "--output-dir",
            "out-strict",
            "--filename",
            "{{id}}.html",
            "--strict",
            "--dry-run",
        ],
    );
    assert_ne!(strict.code, 0, "strict must fail on undefined placeholder");
    assert!(strict.stderr.contains("ghost"), "{}", strict.stderr);

    // 4. Rejects empty-stem dotfile filenames like `.pdf`, and --keep-going continues valid rows.
    work.write("clean.md", "# Hello {{name}}\n");
    work.write("rows.csv", "id,name\n,EmptyId\n2,Bob\n");
    let dotfile = run_in(
        &work.0,
        &[
            "merge",
            "clean.md",
            "--data",
            "rows.csv",
            "--output-dir",
            "out-dot",
            "--filename",
            "{{id}}.pdf",
        ],
    );
    assert_ne!(dotfile.code, 0, "empty-stem .pdf filename must be rejected");
    assert!(!work.path("out-dot/.pdf").exists());

    let keep_going = run_in(
        &work.0,
        &[
            "merge",
            "clean.md",
            "--data",
            "rows.csv",
            "--output-dir",
            "out-kg",
            "--filename",
            "{{id}}.pdf",
            "--keep-going",
        ],
    );
    assert_ne!(keep_going.code, 0);
    assert!(
        work.path("out-kg/2.pdf").is_file(),
        "--keep-going must still render valid rows"
    );

    // 5. Warns when explicit -t conflicts with filename extension.
    let conflict = run_in(
        &work.0,
        &[
            "merge",
            "clean.md",
            "--data",
            "data.csv",
            "--output-dir",
            "out-conflict",
            "--filename",
            "{{id}}.html",
            "-t",
            "pdf",
        ],
    );
    assert_eq!(conflict.code, 0, "{}", conflict.stderr);
    assert!(
        conflict
            .stderr
            .contains("conflicts with filename extension"),
        "{}",
        conflict.stderr
    );
}

#[test]
fn cli_polish_math_svg_sniffing_broken_pipe_diagnostics_completions_doctor_setup_git_diff() {
    let work = Work::new("cli-polish");

    // 1. --math-method=svg works in native mode and error lists svg.
    let math = run_in_with(
        &work.0,
        &["-f", "markdown", "-t", "html", "--math-method=svg"],
        Some(b"$x^2 + 1$\n"),
        |_| {},
    );
    assert_eq!(math.code, 0, "{}", math.stderr);
    assert!(math.stdout.contains("<svg"), "{}", math.stdout);

    let bad_math = run_in_with(
        &work.0,
        &["-f", "markdown", "-t", "html", "--math-method=bogus"],
        Some(b"hi\n"),
        |_| {},
    );
    assert_ne!(bad_math.code, 0);
    assert!(bad_math.stderr.contains("svg"), "{}", bad_math.stderr);

    // 2. Extensionless file content-sniffing in native mode without warning.
    work.write("noext_html", "<h1>Sniffed Title</h1><p>Body.</p>\n");
    let sniff = run_in(&work.0, &["noext_html", "-t", "plain"]);
    assert_eq!(sniff.code, 0, "{}", sniff.stderr);
    assert!(sniff.stdout.contains("Sniffed Title"), "{}", sniff.stdout);
    assert!(
        !sniff.stderr.contains("Could not deduce format"),
        "{}",
        sniff.stderr
    );

    // 3. BrokenPipe exits 0 silently.
    #[cfg(unix)]
    {
        let big = "# Heading\n\n".repeat(4000);
        work.write("big.md", &big);
        let mut child = Command::new(WEAVON)
            .current_dir(&work.0)
            .args(["big.md", "-t", "html"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn weavon for broken pipe");
        let mut out = child.stdout.take().unwrap();
        let mut one = [0u8; 16];
        let _ = out.read(&mut one);
        drop(out);
        let output = child.wait_with_output().expect("wait");
        assert!(
            output.status.success(),
            "BrokenPipe should exit 0, stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "BrokenPipe should be silent: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    // 4. `pandoc --compat=native --version` prints `weavon ...`.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let ver = run_in_with(&work.0, &["--compat=native", "--version"], None, |cmd| {
            cmd.arg0("pandoc");
        });
        assert_eq!(ver.code, 0, "{}", ver.stderr);
        assert!(ver.stdout.starts_with("weavon "), "{}", ver.stdout);
    }

    // 5. `--diagnostics=json -t htlm` populates structured `"suggestion": "html"` and `"help"`.
    let diag = run_in_with(
        &work.0,
        &["--diagnostics=json", "-t", "htlm"],
        Some(b"hi\n"),
        |_| {},
    );
    assert_ne!(diag.code, 0);
    let parsed: serde_json::Value =
        serde_json::from_str(&diag.stderr).expect("valid diagnostic JSON");
    assert_eq!(parsed[0]["suggestion"], "html", "{parsed}");
    assert!(
        parsed[0]["help"].as_str().unwrap_or("").contains("html"),
        "{parsed}"
    );

    // 6. Completions include `convert` across all 4 shells.
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let comp = run_in(&work.0, &["completions", shell]);
        assert_eq!(comp.code, 0, "{shell}: {}", comp.stderr);
        assert!(
            comp.stdout.contains("convert"),
            "{shell} completions missing 'convert'"
        );
    }

    // 7. Doctor reports 194 highlighting languages (excluding internal helper).
    let doc = run_in(&work.0, &["doctor"]);
    assert_eq!(doc.code, 0, "{}", doc.stderr);
    assert!(
        doc.stdout.contains("highlight syntaxes: 194"),
        "doctor should report 194 languages:\n{}",
        doc.stdout
    );

    // 8. Plain `weavon setup` prints font-pack install commands.
    let setup = run_in(&work.0, &["setup"]);
    assert_eq!(setup.code, 0, "{}", setup.stderr);
    assert!(
        setup.stdout.contains("weavon setup --fonts list")
            && setup.stdout.contains("weavon setup --fonts cjk")
            && setup.stdout.contains("weavon setup --fonts all"),
        "{}",
        setup.stdout
    );

    // 9. `weavon git-setup` prints confirmation and writes resolved executable when not on PATH.
    let repo = work.path("repo");
    fs::create_dir_all(&repo).unwrap();
    assert!(
        Command::new("git")
            .current_dir(&repo)
            .args(["init", "-q"])
            .status()
            .expect("git init")
            .success()
    );
    let stripped_path = std::env::join_paths(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|dir| !dir.join("weavon").is_file() && !dir.join("weavon.exe").is_file()),
    )
    .expect("join PATH without weavon");
    let gs = run_in_with(&repo, &["git-setup"], None, |cmd| {
        cmd.env("PATH", &stripped_path);
    });
    assert_eq!(gs.code, 0, "{}", gs.stderr);
    assert!(
        !gs.stdout.trim().is_empty(),
        "git-setup should print a concise confirmation message"
    );
    let tc = Command::new("git")
        .current_dir(&repo)
        .args(["config", "--local", "--get", "diff.weavon.textconv"])
        .output()
        .expect("git config");
    let tc_str = String::from_utf8_lossy(&tc.stdout);
    assert!(
        tc_str.contains(WEAVON) && tc_str.ends_with(" extract --format markdown --\n"),
        "textconv should resolve current_exe when weavon is not on PATH: {tc_str:?}"
    );

    // 10. `weavon diff --exit-code` returns 1 on differences (including metadata-only)
    //     and 0 on identical docs.
    work.write("a.md", "Hello world.\n");
    work.write("b.md", "Hello rust.\n");
    let diff_same = run_in(&work.0, &["diff", "--exit-code", "a.md", "a.md"]);
    assert_eq!(diff_same.code, 0, "{}", diff_same.stderr);
    let diff_changed = run_in(&work.0, &["diff", "--exit-code", "a.md", "b.md"]);
    assert_eq!(diff_changed.code, 1, "{}", diff_changed.stderr);

    work.write(
        "meta1.md",
        "---\ntitle: First Title\nauthor: Alice\n---\n\nSame body.\n",
    );
    work.write(
        "meta2.md",
        "---\ntitle: Second Title\nauthor: Alice\n---\n\nSame body.\n",
    );
    let diff_meta_same = run_in(&work.0, &["diff", "--exit-code", "meta1.md", "meta1.md"]);
    assert_eq!(diff_meta_same.code, 0, "{}", diff_meta_same.stderr);
    let diff_meta_changed = run_in(&work.0, &["diff", "--exit-code", "meta1.md", "meta2.md"]);
    assert_eq!(
        diff_meta_changed.code, 1,
        "metadata-only difference must return exit code 1: {}",
        diff_meta_changed.stderr
    );
}

#[test]
fn inplace_build_protects_authored_html_with_and_without_clean_output() {
    let work = Work::new("inplace-protect-authored");
    let authored = "<html><body><h1>Hand-Authored Guide</h1></body></html>\n";
    work.write("site/guide.md", "# Generated From Markdown\n\nBody.\n");
    work.write("site/guide.html", authored);
    let site_dir = work.path("site");

    // Without --clean-output: must refuse to overwrite authored guide.html.
    let res1 = run_in(&site_dir, &["build", ".", "--output-dir", "."]);
    assert_ne!(
        res1.code, 0,
        "in-place build must refuse to overwrite authored guide.html"
    );
    assert_eq!(
        fs::read_to_string(site_dir.join("guide.html")).unwrap(),
        authored,
        "authored guide.html must remain untouched"
    );

    // With --clean-output: must NOT delete or overwrite authored guide.html.
    let res2 = run_in(
        &site_dir,
        &["build", ".", "--output-dir", ".", "--clean-output"],
    );
    assert_ne!(
        res2.code, 0,
        "in-place build --clean-output must refuse to delete/overwrite authored guide.html"
    );
    assert_eq!(
        fs::read_to_string(site_dir.join("guide.html")).unwrap(),
        authored,
        "authored guide.html must remain untouched under --clean-output"
    );

    // If a Weavon-generated HTML file is later hand-edited, it becomes protected.
    work.write("gen/note.md", "# Note\n\nBody.\n");
    let gen_dir = work.path("gen");
    let p1 = run_in(&gen_dir, &["build", ".", "--output-dir", "."]);
    assert_eq!(p1.code, 0, "{}", p1.stderr);
    let p2 = run_in(&gen_dir, &["build", ".", "--output-dir", "."]);
    assert_eq!(p2.code, 0, "{}", p2.stderr);
    let custom_edit = "<h1>Manually Edited</h1>\n";
    fs::write(gen_dir.join("note.html"), custom_edit).unwrap();
    let p3 = run_in(
        &gen_dir,
        &["build", ".", "--output-dir", ".", "--clean-output"],
    );
    assert_ne!(
        p3.code, 0,
        "hand-edited output must be protected on subsequent builds"
    );
    assert_eq!(
        fs::read_to_string(gen_dir.join("note.html")).unwrap(),
        custom_edit
    );
}

#[test]
fn build_reserves_copied_assets_against_planned_outputs_and_worker_collisions() {
    let work = Work::new("asset-reservations");

    // 1. Two documents referencing the SAME image file succeed cleanly in parallel.
    work.write_bytes("shared/logo.png", TINY_PNG);
    work.write("shared/a.md", "# A\n\n![Logo](logo.png)\n");
    work.write("shared/b.md", "# B\n\n![Logo](logo.png)\n");
    let ok = run_in(
        &work.0,
        &[
            "build",
            "shared",
            "--output-dir",
            "out-shared",
            "--jobs",
            "2",
        ],
    );
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    assert!(work.path("out-shared/logo.png").is_file());

    // 2. An asset reference whose destination collides with a planned generated index (`llms.txt`)
    //    must fail instead of overwriting `llms.txt`.
    work.write("idx/llms.txt", "ASSET_PAYLOAD");
    work.write("idx/doc.md", "# Doc\n\n![Fake](llms.txt)\n");
    let collide_idx = run_in(
        &work.0,
        &["build", "idx", "--output-dir", "out-idx", "--emit-llms-txt"],
    );
    assert_ne!(
        collide_idx.code, 0,
        "copied asset must not overwrite planned llms.txt"
    );

    // 3. Two distinct fallback assets mapping to `assets/pic.png` must collide instead of racing.
    work.write_bytes("fallback/dir1/pic.png", TINY_PNG);
    let mut alt_png = TINY_PNG.to_vec();
    alt_png.extend_from_slice(b"EXTRA");
    work.write_bytes("fallback/dir2/pic.png", &alt_png);
    work.write("fallback/docs/a.md", "# A\n\n![P1](../dir1/pic.png)\n");
    work.write("fallback/docs/b.md", "# B\n\n![P2](../dir2/pic.png)\n");
    let collide_assets = run_in(
        &work.0,
        &[
            "build",
            "fallback/docs",
            "--resource-path",
            "fallback",
            "--output-dir",
            "out-fallback",
            "--jobs",
            "2",
        ],
    );
    assert_ne!(
        collide_assets.code, 0,
        "two distinct assets copying to the same fallback destination must fail"
    );
}

#[test]
fn book_html_link_rewriting_prefers_exact_path_and_matches_deduplicated_heading_ids() {
    let work = Work::new("book-link-dedup");
    work.write(
        "weavon.yaml",
        "\
title: Multi Part Book
chapters:
  - part1/intro.md
  - part2/intro.md
targets:
  html: {}
",
    );
    work.write(
        "part1/intro.md",
        "# Overview\n\n## Details\n\nRead [Part 2](part2/intro.md) and [Part 2 Details](part2/intro.md#details).\n",
    );
    work.write(
        "part2/intro.md",
        "# Overview\n\n## Details\n\nBack to [Part 1](part1/intro.md#details).\n",
    );
    let res = run_in(&work.0, &["build", "--config", "weavon.yaml"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    let html = fs::read_to_string(work.path("dist/index.html")).expect("book html");
    assert!(
        html.contains("id=\"overview\"") && html.contains("id=\"overview-1\""),
        "expected deduplicated h1 IDs in HTML: {html}"
    );
    assert!(
        html.contains("id=\"details\"") && html.contains("id=\"details-1\""),
        "expected deduplicated h2 IDs in HTML: {html}"
    );
    assert!(
        html.contains("href=\"#overview-1\""),
        "part2/intro.md must match exact path and deduplicated heading id #overview-1: {html}"
    );
    assert!(
        html.contains("href=\"#details-1\""),
        "part2/intro.md#details must resolve to deduplicated heading id #details-1: {html}"
    );
    assert!(
        html.contains("href=\"#details\""),
        "part1/intro.md#details must resolve to #details: {html}"
    );
}

#[test]
fn pdf_check_a2b_and_a2u_run_distinct_checks() {
    let work = Work::new("pdf-check-a2b-distinct");
    work.write(
        "doc.md",
        "---\ntitle: A2B Test\n---\n\n# Hello\n\nBody text.\n",
    );

    // Automatic `--pdf-standard=a-2b --pdf-check` runs PdfA2b and succeeds.
    let auto_2b = run_in(
        &work.0,
        &[
            "doc.md",
            "--pdf-standard=a-2b",
            "--pdf-check",
            "-o",
            "a2b.pdf",
        ],
    );
    assert_eq!(auto_2b.code, 0, "auto a-2b check: {}", auto_2b.stderr);
    assert!(
        auto_2b.stderr.contains("pdfa-2b"),
        "expected pdfa-2b report, got:\n{}",
        auto_2b.stderr
    );
    assert!(
        !auto_2b.stderr.contains("pdfa.fonts_to_unicode"),
        "pdfa-2b check must not run ToUnicode requirement:\n{}",
        auto_2b.stderr
    );

    // Explicit `--pdf-check=a-2b` on the a-2b PDF succeeds.
    let explicit_2b = run_in(&work.0, &["--pdf-check=a-2b", "a2b.pdf"]);
    assert_eq!(
        explicit_2b.code, 0,
        "explicit a-2b check failed: {}",
        explicit_2b.stderr
    );

    // Explicit `--pdf-check=a-2u` on the SAME a-2b PDF MUST fail (distinct check: requires conformance=U).
    let explicit_2u = run_in(&work.0, &["--pdf-check=a-2u", "a2b.pdf"]);
    assert_ne!(
        explicit_2u.code, 0,
        "a-2b PDF must fail stricter a-2u check:\nstdout={}\nstderr={}",
        explicit_2u.stdout, explicit_2u.stderr
    );
    assert!(
        explicit_2u.stderr.contains("pdfa-2u"),
        "expected pdfa-2u failure report, got:\n{}",
        explicit_2u.stderr
    );
}

#[cfg(unix)]
#[test]
fn embedded_pdf_css_rejects_symlinks_and_fifos_and_extensionless_fifo_is_not_double_read() {
    let work = Work::new("css-fifo-sandbox-and-sniff");
    work.write("doc.md", "# Test\n\nBody.\n");
    work.write("outside.css", "@page { size: 300pt 400pt; }\n");

    // 1. `--sandbox` rejects symlink `--css` (O_NOFOLLOW).
    let sym_css = work.path("link.css");
    std::os::unix::fs::symlink(work.path("outside.css"), &sym_css).unwrap();
    let r_sym = run_in(
        &work.0,
        &["--sandbox", "doc.md", "--css", "link.css", "-o", "sym.pdf"],
    );
    assert_ne!(
        r_sym.code, 0,
        "--sandbox must reject symlink --css:\n{}",
        r_sym.stderr
    );

    // 2. `--sandbox` (and non-sandbox) rejects FIFO `--css` immediately without blocking.
    let fifo_css = work.path("pipe.css");
    assert!(
        Command::new("mkfifo")
            .arg(&fifo_css)
            .status()
            .expect("mkfifo")
            .success()
    );
    let r_fifo_sb = run_in(
        &work.0,
        &["--sandbox", "doc.md", "--css", "pipe.css", "-o", "fifo.pdf"],
    );
    assert_ne!(
        r_fifo_sb.code, 0,
        "--sandbox must reject FIFO --css without blocking"
    );
    let r_fifo = run_in(&work.0, &["doc.md", "--css", "pipe.css", "-o", "fifo2.pdf"]);
    assert_ne!(
        r_fifo.code, 0,
        "FIFO --css must be rejected without blocking"
    );

    // 3. Extensionless FIFO input is NOT double-read by content sniffing.
    let input_fifo = work.path("stream_input");
    assert!(
        Command::new("mkfifo")
            .arg(&input_fifo)
            .status()
            .expect("mkfifo")
            .success()
    );
    let fifo_for_writer = input_fifo.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let _ = ready_tx.send(());
        fs::write(&fifo_for_writer, "# Hello From FIFO\n\nPipe body.\n").expect("write fifo");
    });
    let _ = ready_rx.recv();
    std::thread::sleep(Duration::from_millis(25));
    let r_pipe = run_in(&work.0, &[input_fifo.to_str().unwrap(), "-t", "html"]);
    writer.join().expect("fifo writer thread");
    assert_eq!(r_pipe.code, 0, "{}", r_pipe.stderr);
    assert!(
        r_pipe.stdout.contains("Hello From FIFO") && r_pipe.stdout.contains("Pipe body."),
        "extensionless FIFO must not be drained by format sniffing: stdout={:?}",
        r_pipe.stdout
    );
}

#[test]
fn mcp_rejects_empty_token() {
    let work = Work::new("mcp-empty-token");
    for args in [
        &["mcp", "--token", ""][..],
        &["mcp", "--token="][..],
        &["mcp", "--token", "   "][..],
    ] {
        let res = run_in(&work.0, args);
        assert_ne!(res.code, 0, "{args:?} must fail");
        assert!(
            res.stderr.contains("--token cannot be empty"),
            "{args:?} stderr: {}",
            res.stderr
        );
    }
}

#[test]
fn inplace_build_manifest_protects_edited_html_preserves_casing_and_works_in_sandbox() {
    let work = Work::new("inplace-manifest-sol-fixes");

    // 1. Generated HTML edited while preserving `<meta name="generator" content="weavon ...">`
    //    must still be protected on the next build with and without `--clean-output`.
    work.write("edit/note.md", "# Note\n\nOriginal paragraph.\n");
    let edit_dir = work.path("edit");
    let r1 = run_in(
        &edit_dir,
        &["build", ".", "--output-dir", ".", "--standalone"],
    );
    assert_eq!(r1.code, 0, "{}", r1.stderr);
    let generated_html = fs::read_to_string(edit_dir.join("note.html")).unwrap();
    assert!(
        generated_html.contains("<meta name=\"generator\" content=\"weavon "),
        "expected generator meta tag in generated HTML: {generated_html}"
    );
    let edited_html = generated_html.replace("Original paragraph.", "Hand edited paragraph.");
    fs::write(edit_dir.join("note.html"), &edited_html).unwrap();

    let r2 = run_in(
        &edit_dir,
        &["build", ".", "--output-dir", ".", "--standalone"],
    );
    assert_ne!(
        r2.code, 0,
        "edited HTML keeping generator meta tag must be protected without --clean-output"
    );
    assert_eq!(
        fs::read_to_string(edit_dir.join("note.html")).unwrap(),
        edited_html
    );

    let r3 = run_in(
        &edit_dir,
        &[
            "build",
            ".",
            "--output-dir",
            ".",
            "--standalone",
            "--clean-output",
        ],
    );
    assert_ne!(
        r3.code, 0,
        "edited HTML keeping generator meta tag must be protected under --clean-output"
    );
    assert_eq!(
        fs::read_to_string(edit_dir.join("note.html")).unwrap(),
        edited_html
    );

    // 2. Mixed-case filenames preserve original casing in `.weavon-generated` across partial rebuilds.
    work.write("cased/GuideDoc.md", "# Guide\n\nBody.\n");
    work.write("cased/OtherDoc.md", "# Other\n\nBody.\n");
    let cased_dir = work.path("cased");
    let c1 = run_in(&cased_dir, &["build", ".", "--output-dir", "."]);
    assert_eq!(c1.code, 0, "{}", c1.stderr);
    let manifest1 = fs::read_to_string(cased_dir.join(".weavon-generated")).unwrap();
    assert!(
        manifest1.contains("\tGuideDoc.html"),
        "manifest must preserve exact relative path casing: {manifest1}"
    );
    let c2 = run_in(&cased_dir, &["build", "OtherDoc.md", "--output-dir", "."]);
    assert_eq!(c2.code, 0, "{}", c2.stderr);
    let manifest2 = fs::read_to_string(cased_dir.join(".weavon-generated")).unwrap();
    assert!(
        manifest2.contains("\tGuideDoc.html"),
        "partial rebuild must retain mixed-case GuideDoc.html in manifest: {manifest2}"
    );
    let c3 = run_in(&cased_dir, &["build", ".", "--output-dir", "."]);
    assert_eq!(c3.code, 0, "{}", c3.stderr);

    // 3. Repeated in-place `--sandbox` DOCX and HTML builds read and write `.weavon-generated`.
    work.write("sb-docx/GuideDoc.md", "# Sandbox DOCX\n\nBody.\n");
    let sb_docx = work.path("sb-docx");
    let s1 = run_in(
        &sb_docx,
        &["build", ".", "--output-dir", ".", "--sandbox", "-t", "docx"],
    );
    assert_eq!(s1.code, 0, "{}", s1.stderr);
    assert!(sb_docx.join(".weavon-generated").is_file());
    let s2 = run_in(
        &sb_docx,
        &["build", ".", "--output-dir", ".", "--sandbox", "-t", "docx"],
    );
    assert_eq!(
        s2.code, 0,
        "repeated in-place sandbox DOCX build must succeed: {}",
        s2.stderr
    );

    work.write("sb-html/GuideDoc.md", "# Sandbox HTML\n\nBody.\n");
    let sb_html = work.path("sb-html");
    let h1 = run_in(&sb_html, &["build", ".", "--output-dir", ".", "--sandbox"]);
    assert_eq!(h1.code, 0, "{}", h1.stderr);
    assert!(sb_html.join(".weavon-generated").is_file());
    let h2 = run_in(&sb_html, &["build", ".", "--output-dir", ".", "--sandbox"]);
    assert_eq!(
        h2.code, 0,
        "repeated in-place sandbox HTML build must succeed: {}",
        h2.stderr
    );
}

#[test]
fn pdf_check_mixed_a2b_ua1_validates_without_requiring_a2u() {
    let work = Work::new("pdf-check-a2b-ua1");
    work.write(
        "doc.md",
        "---\ntitle: Mixed Standard\nlang: en\n---\n\n# Heading\n\nBody text.\n",
    );

    let generated = run_in(
        &work.0,
        &[
            "doc.md",
            "--pdf-standard=a-2b,ua-1",
            "--pdf-check",
            "-o",
            "out.pdf",
        ],
    );
    assert_eq!(
        generated.code, 0,
        "--pdf-standard=a-2b,ua-1 --pdf-check must pass: {}",
        generated.stderr
    );

    let check = run_in(
        &work.0,
        &["--pdf-check=a-2b,ua-1", "--diagnostics=json", "out.pdf"],
    );
    assert_eq!(
        check.code, 0,
        "--pdf-check=a-2b,ua-1 must pass on a PDF/A-2b + PDF/UA-1 file: {}",
        check.stderr
    );
    assert!(
        check.stdout.contains("\"standard\": \"pdfa-2b,pdfua-1\""),
        "expected merged standard label in JSON report: {}",
        check.stdout
    );
    assert!(
        check.stdout.contains("\"standard\": \"pdfa-2b\"")
            && check.stdout.contains("\"standard\": \"pdfua-1\""),
        "expected both pdfa-2b and pdfua-1 checks: {}",
        check.stdout
    );
    assert!(
        !check.stdout.contains("\"standard\": \"pdfa-2u\""),
        "mixed a-2b,ua-1 check must not run pdfa-2u checks: {}",
        check.stdout
    );

    // Confirm the same PDF/A-2b file fails an explicit PDF/A-2u check.
    let a2u = run_in(&work.0, &["--pdf-check=a-2u", "out.pdf"]);
    assert_ne!(
        a2u.code, 0,
        "PDF/A-2b file should not satisfy strict PDF/A-2u conformance"
    );
}

#[test]
fn commonmark_and_gfm_preserve_tabs_flag() {
    let work = Work::new("commonmark-preserve-tabs");
    work.write("tabs.md", "```\n\tindented\n```\n");

    let cm_preserved = run_in(
        &work.0,
        &[
            "-f",
            "commonmark",
            "--preserve-tabs",
            "-t",
            "html",
            "tabs.md",
        ],
    );
    assert_eq!(cm_preserved.code, 0, "{}", cm_preserved.stderr);
    assert!(
        cm_preserved.stdout.contains("\tindented"),
        "commonmark --preserve-tabs must keep literal tab: {:?}",
        cm_preserved.stdout
    );

    let gfm_preserved = run_in(
        &work.0,
        &["-f", "gfm", "--preserve-tabs", "-t", "html", "tabs.md"],
    );
    assert_eq!(gfm_preserved.code, 0, "{}", gfm_preserved.stderr);
    assert!(
        gfm_preserved.stdout.contains("\tindented"),
        "gfm --preserve-tabs must keep literal tab: {:?}",
        gfm_preserved.stdout
    );

    let cm_expanded = run_in(&work.0, &["-f", "commonmark", "-t", "html", "tabs.md"]);
    assert_eq!(cm_expanded.code, 0, "{}", cm_expanded.stderr);
    assert!(
        !cm_expanded.stdout.contains('\t') && cm_expanded.stdout.contains("    indented"),
        "commonmark without --preserve-tabs should expand tab to spaces: {:?}",
        cm_expanded.stdout
    );
}

#[test]
fn book_html_links_distinguish_case_sensitive_fragment_ids() {
    let work = Work::new("book-case-sensitive-ids");
    work.write(
        "weavon.yaml",
        "\
title: Case Sensitive Book
chapters:
  - ch1.md
  - ch2.md
targets:
  html: {}
",
    );
    work.write(
        "ch1.md",
        "# One\n\n## Upper {#Intro}\n\n## Lower {#intro}\n\nSee [Upper](ch2.md#Intro) and [Lower](ch2.md#intro).\n",
    );
    work.write(
        "ch2.md",
        "# Two\n\n## Upper {#Intro}\n\n## Lower {#intro}\n",
    );
    let res = run_in(&work.0, &["build", "--config", "weavon.yaml"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    let html = fs::read_to_string(work.path("dist/index.html")).expect("book html");
    assert!(
        html.contains("href=\"#Intro-1\""),
        "uppercase #Intro link must point to #Intro-1: {html}"
    );
    assert!(
        html.contains("href=\"#intro-1\""),
        "lowercase #intro link must point to #intro-1: {html}"
    );
}
