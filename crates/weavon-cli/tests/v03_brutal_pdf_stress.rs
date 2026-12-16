//! End-to-end brutal stress tests for v0.3.0 embedded PDF, multilingual CJK/RTL/Math
//! font discovery, merged-header tables with footnotes, hostile CSS Paged Media,
//! Mermaid/charts/CriticMarkup, PDF assembly/standards, redaction `--verify`, and mail merge.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a failed step stops the test with a panic"
)]

mod child_stdin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("weavon-v03-brutal-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_weavon(args: &[&str], stdin_bytes: Option<&[u8]>) -> Output {
    let mut cmd = Command::new(WEAVON);
    cmd.args(args)
        .env_remove("XDG_DATA_HOME")
        // Keep the missing-glyph assertions independent of installed fonts.
        .env("WEAVON_NO_SYSTEM_FONTS", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().expect("spawn weavon");
    if let Some(bytes) = stdin_bytes {
        child_stdin::write(child.stdin.take().unwrap(), bytes);
    }
    child.wait_with_output().expect("wait for weavon")
}

#[test]
fn merged_header_table_with_footnotes_renders_valid_embedded_pdf_roundtrip() {
    let td = TempDir::new("merged-tbl-pdf");
    let pdf_path = td.path("merged.pdf");

    // Complex Pandoc JSON AST: 2-row header with rowspan=2 & colspan=2, body rowspan=2 & colspan=2,
    // footer colspan=3, plus footnotes inside caption, header, body, and footer cells.
    let ast = r#"{
        "pandoc-api-version": [1, 23, 1],
        "meta": {"title": {"t": "MetaInlines", "c": [{"t": "Str", "c": "Financial Report"}]}},
        "blocks": [
            {"t": "Header", "c": [1, ["fin", [], []], [{"t": "Str", "c": "Quarterly Summary"}]]},
            {"t": "Table", "c": [
                ["tbl-fin", [], []],
                [null, [{"t": "Plain", "c": [
                    {"t": "Str", "c": "Revenue"},
                    {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "CaptionNoteAudited"}]}]}
                ]}]],
                [
                    [{"t": "AlignLeft"}, {"t": "ColWidth", "c": 0.25}],
                    [{"t": "AlignRight"}, {"t": "ColWidth", "c": 0.25}],
                    [{"t": "AlignRight"}, {"t": "ColWidth", "c": 0.25}],
                    [{"t": "AlignRight"}, {"t": "ColWidth", "c": 0.25}]
                ],
                [["", [], []], [
                    [["", [], []], [
                        [["", [], []], {"t": "AlignDefault"}, 2, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "Region"}]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 2, [{"t": "Plain", "c": [
                            {"t": "Str", "c": "FY2025"},
                            {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "HeaderNoteMerged"}]}]}
                        ]}]],
                        [["", [], []], {"t": "AlignDefault"}, 2, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "Total"}]}]]
                    ]],
                    [["", [], []], [
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "H1"}]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "H2"}]}]]
                    ]]
                ]],
                [[["", [], []], 1, [], [
                    [["", [], []], [
                        [["", [], []], {"t": "AlignDefault"}, 2, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "EMEA"}]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [
                            {"t": "Str", "c": "120M"},
                            {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "BodyNoteEmea"}]}]}
                        ]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "140M"}]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "260M"}]}]]
                    ]],
                    [["", [], []], [
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "125M"}]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "150M"}]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "275M"}]}]]
                    ]]
                ]]],
                [["", [], []], [
                    [["", [], []], [
                        [["", [], []], {"t": "AlignDefault"}, 1, 3, [{"t": "Plain", "c": [{"t": "Str", "c": "GrandTotal"}]}]],
                        [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [
                            {"t": "Str", "c": "535M"},
                            {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "FooterNoteTotal"}]}]}
                        ]}]]
                    ]]
                ]]
            ]}
        ]
    }"#;

    let pdf_str = pdf_path.to_str().unwrap();
    let out = run_weavon(
        &[
            "-f",
            "json",
            "-t",
            "pdf",
            "--pdf-engine=embedded",
            "-o",
            pdf_str,
        ],
        Some(ast.as_bytes()),
    );
    assert!(
        out.status.success(),
        "embedded PDF failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pdf_bytes = fs::read(&pdf_path).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let ext = run_weavon(&["-f", "pdf", "-t", "plain", pdf_str], None);
    assert!(ext.status.success(), "PDF round-trip read failed");
    let text = String::from_utf8(ext.stdout).unwrap();
    for expected in [
        "Quarterly Summary",
        "Region",
        "FY2025",
        "H1",
        "H2",
        "EMEA",
        "120M",
        "535M",
        "CaptionNoteAudited",
        "HeaderNoteMerged",
        "BodyNoteEmea",
        "FooterNoteTotal",
    ] {
        assert!(
            text.contains(expected),
            "missing {expected} in PDF text:\n{text}"
        );
    }
}

#[test]
fn multilingual_korean_cjk_rtl_math_pdf_warns_without_packs_and_renders_when_present() {
    let td = TempDir::new("multilang-pdf");
    let empty_data = td.path("empty-data");
    fs::create_dir_all(&empty_data).unwrap();
    let doc = "# 한국어\n\n안녕하세요 세계!\n\n日本語 こんにちは\n\n中文 你好世界\n\nالعربية مرحبا\n\nעברית שלום\n\nMath: $a \\less b \\greater c \\cdot d$.\n";
    let pdf_warn = td.path("warn.pdf");

    let out = run_weavon(
        &[
            "--data-dir",
            empty_data.to_str().unwrap(),
            "-f",
            "markdown",
            "-t",
            "pdf",
            "--pdf-engine=embedded",
            "-o",
            pdf_warn.to_str().unwrap(),
        ],
        Some(doc.as_bytes()),
    );
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("W_PDF_GLYPH_MISSING"),
        "missing CJK/Arabic fonts must emit W_PDF_GLYPH_MISSING, got: {stderr}"
    );

    // Hebrew and Latin+Math render even with only bundled fonts
    let ext = run_weavon(
        &["-f", "pdf", "-t", "plain", pdf_warn.to_str().unwrap()],
        None,
    );
    assert!(ext.status.success());
    let text = String::from_utf8(ext.stdout).unwrap();
    assert!(text.contains("שלום"), "bundled Hebrew must extract: {text}");
    assert!(
        text.contains("a < b > c"),
        "math operators must extract: {text}"
    );

    // When a system Korean font is available (e.g. macOS AppleGothic.ttf), verify
    // font-pack auto-discovery produces zero missing-glyph warnings and lossless Hangul round-trip.
    let mac_korean = Path::new("/System/Library/Fonts/Supplemental/AppleGothic.ttf");
    if mac_korean.exists() {
        let pack_data = td.path("pack-data");
        fs::create_dir_all(pack_data.join("fonts")).unwrap();
        // Write plain bytes rather than `fs::copy` so macOS APFS `UF_COMPRESSED`
        // flags are not cloned onto the temporary test file.
        let korean_bytes = fs::read(mac_korean).unwrap();
        fs::write(
            pack_data.join("fonts/NanumGothic-Regular.ttf"),
            korean_bytes,
        )
        .unwrap();
        let ko_pdf = td.path("korean.pdf");
        let ko_doc =
            "# 한국어 제목\n\n안녕하세요 세계! 가나다라마바사 $x \\less y \\greater z \\cdot w$.\n";
        let out_ko = run_weavon(
            &[
                "--data-dir",
                pack_data.to_str().unwrap(),
                "-f",
                "markdown",
                "-t",
                "pdf",
                "--pdf-engine=embedded",
                "-o",
                ko_pdf.to_str().unwrap(),
            ],
            Some(ko_doc.as_bytes()),
        );
        assert!(out_ko.status.success());
        let ko_err = String::from_utf8_lossy(&out_ko.stderr);
        assert!(
            !ko_err.contains("W_PDF_GLYPH_MISSING"),
            "unexpected missing-glyph warning with Korean font pack: {ko_err}"
        );
        let ext_ko = run_weavon(
            &["-f", "pdf", "-t", "plain", ko_pdf.to_str().unwrap()],
            None,
        );
        assert!(ext_ko.status.success());
        let ko_text = String::from_utf8(ext_ko.stdout).unwrap();
        assert!(ko_text.contains("안녕하세요 세계"), "{ko_text}");
        assert!(ko_text.contains("가나다라마바사"), "{ko_text}");
        assert!(
            !ko_text.contains('\u{FFFD}'),
            "tofu/replacement char found: {ko_text}"
        );
    }
}

#[test]
fn hostile_css_paged_media_never_emits_nan_inf_or_unreadable_pdf() {
    let td = TempDir::new("hostile-css");
    let cases = [
        (
            "zero_page",
            "@page { size: 0mm 0mm; margin: 0; }",
            "<p>Zero</p>",
        ),
        (
            "neg_margin",
            "@page { size: 100pt 100pt; margin: -500pt; }",
            "<p>Neg</p>",
        ),
        (
            "huge_margin",
            "@page { size: 100pt 100pt; margin: 200pt; }",
            "<p>Huge</p>",
        ),
        (
            "flex_zero",
            ".f { display: flex; gap: 99999pt; width: 0pt; } .c { flex: 1; }",
            r#"<div class="f"><div class="c">A</div><div class="c">B</div></div>"#,
        ),
        (
            "calc_div0",
            ":root { --a: var(--b); --b: var(--a); } p { font-size: calc(10pt / 0); margin-left: var(--a); }",
            "<p>Calc</p>",
        ),
        (
            "break_avoid_tall",
            ".tall { break-inside: avoid; }",
            &format!(
                r#"<div class="tall">{}</div>"#,
                "<p>Lorem ipsum dolor sit amet consectetur adipiscing elit. </p>".repeat(80)
            ),
        ),
    ];

    for (name, css, body) in cases {
        let css_path = td.path(&format!("{name}.css"));
        let html_path = td.path(&format!("{name}.html"));
        let pdf_path = td.path(&format!("{name}.pdf"));
        fs::write(&css_path, css).unwrap();
        fs::write(
            &html_path,
            format!("<!DOCTYPE html><html><body>{body}</body></html>"),
        )
        .unwrap();

        let out = run_weavon(
            &[
                "-f",
                "html",
                "-t",
                "pdf",
                "--pdf-engine=embedded",
                "--css",
                css_path.to_str().unwrap(),
                html_path.to_str().unwrap(),
                "-o",
                pdf_path.to_str().unwrap(),
            ],
            None,
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        if matches!(name, "neg_margin" | "huge_margin") && !out.status.success() {
            assert!(
                stderr.contains("margins must leave at least 72 points"),
                "CSS case {name} failed with unexpected error: {stderr}"
            );
            assert!(
                !pdf_path.exists(),
                "CSS case {name} wrote a PDF despite rejecting invalid margins"
            );
            continue;
        }
        assert!(out.status.success(), "CSS case {name} failed: {stderr}");
        let raw = fs::read(&pdf_path).unwrap();
        let raw_lossy = String::from_utf8_lossy(&raw);
        assert!(!raw_lossy.contains("NaN"), "PDF {name} contains NaN");
        assert!(!raw_lossy.contains("inf "), "PDF {name} contains inf");

        let read_back = run_weavon(
            &["-f", "pdf", "-t", "plain", pdf_path.to_str().unwrap()],
            None,
        );
        assert!(
            read_back.status.success(),
            "PDF {name} could not be read back"
        );
    }
}

#[test]
fn v03_mermaid_charts_criticmarkup_assembly_redact_and_merge_defenses() {
    let td = TempDir::new("v03-suite");

    // 1. All 5 Mermaid diagram types + valid chart + CriticMarkup -> HTML & PDF
    let md = r#"# Diagrams

This {++adds++} and {--removes--} and {~~old~>new~~}.

```mermaid
flowchart LR
  A[Start] --> B[End]
```

```mermaid
erDiagram
  USER ||--o{ ORDER : places
```

```mermaid
classDiagram
  Animal <|-- Duck
```

```mermaid
stateDiagram-v2
  [*] --> Ready
  Ready --> [*]
```

```mermaid
gantt
  title Plan
  section A
  Task1 :a1, 2026-01-01, 3d
```

```chart
type: bar
title: Sales
labels: [Q1, Q2, Q3]
series:
  - name: 2026
    data: [10, 20, 30]
```
"#;
    let html_out = run_weavon(
        &[
            "-f",
            "markdown+x_diagrams+x_charts+x_criticmarkup",
            "-t",
            "html",
        ],
        Some(md.as_bytes()),
    );
    assert!(html_out.status.success());
    let html_s = String::from_utf8(html_out.stdout).unwrap();
    assert!(
        html_s.matches("<svg").count() >= 6,
        "expected 5 mermaid + 1 chart SVG"
    );
    assert!(html_s.contains("<ins"), "expected CriticMarkup <ins>");

    let diag_pdf = td.path("diag.pdf");
    let pdf_out = run_weavon(
        &[
            "-f",
            "markdown+x_diagrams+x_charts+x_criticmarkup",
            "-t",
            "pdf",
            "--pdf-engine=embedded",
            "-o",
            diag_pdf.to_str().unwrap(),
        ],
        Some(md.as_bytes()),
    );
    assert!(pdf_out.status.success());
    assert!(fs::metadata(&diag_pdf).unwrap().len() > 2000);

    // 2. Two-column layout-aware PDF reading preserves column order
    let col_css = td.path("cols.css");
    let col_html = td.path("cols.html");
    let col_pdf = td.path("cols.pdf");
    fs::write(
        &col_css,
        ".cols { display: flex; gap: 20pt; } .col { flex: 1; }",
    )
    .unwrap();
    fs::write(
        &col_html,
        r#"<!DOCTYPE html><html><body><div class="cols"><div class="col"><p>LEFT_ONE</p><p>LEFT_TWO</p></div><div class="col"><p>RIGHT_THREE</p><p>RIGHT_FOUR</p></div></div></body></html>"#,
    )
    .unwrap();
    assert!(
        run_weavon(
            &[
                "-f",
                "html",
                "-t",
                "pdf",
                "--pdf-engine=embedded",
                "--css",
                col_css.to_str().unwrap(),
                col_html.to_str().unwrap(),
                "-o",
                col_pdf.to_str().unwrap(),
            ],
            None,
        )
        .status
        .success()
    );
    let col_md = run_weavon(
        &["-f", "pdf", "-t", "markdown", col_pdf.to_str().unwrap()],
        None,
    );
    assert!(col_md.status.success());
    let col_text = String::from_utf8(col_md.stdout).unwrap();
    let pos: Vec<_> = ["LEFT_ONE", "LEFT_TWO", "RIGHT_THREE", "RIGHT_FOUR"]
        .iter()
        .map(|tok| {
            col_text
                .find(tok)
                .unwrap_or_else(|| panic!("missing {tok} in {col_text}"))
        })
        .collect();
    assert!(
        pos.windows(2).all(|w| w[0] < w[1]),
        "bad column order: {pos:?}\n{col_text}"
    );

    // 3. PDF assembly + watermark + Bates + PDF/A-2u compliance check
    let cover = td.path("cover.pdf");
    let assembled = td.path("assembled.pdf");
    assert!(
        run_weavon(
            &[
                "-f",
                "markdown",
                "-t",
                "pdf",
                "--pdf-engine=embedded",
                "-o",
                cover.to_str().unwrap()
            ],
            Some(b"# Cover\n\nCover text.\n"),
        )
        .status
        .success()
    );
    let asm = run_weavon(
        &[
            "-f",
            "markdown",
            "-t",
            "pdf",
            "--pdf-engine=embedded",
            "--pdf-prepend",
            cover.to_str().unwrap(),
            "--pdf-watermark",
            "CONFIDENTIAL",
            "--pdf-bates",
            "CASE-0001",
            "--pdf-standard=a-2u",
            "--pdf-check=pdfa-2u",
            "-o",
            assembled.to_str().unwrap(),
        ],
        Some(b"---\ntitle: Brief\nlang: en\n---\n\n# Body\n\nBrief body.\n"),
    );
    assert!(
        asm.status.success(),
        "PDF assembly + a-2u check failed: {}",
        String::from_utf8_lossy(&asm.stderr)
    );

    // 4. Redact --verify scrubs metadata, table cells, and footnotes in PDF output
    let secret_md = td.path("secret.md");
    let red_pdf = td.path("redacted.pdf");
    fs::write(
        &secret_md,
        "---\ntitle: CANARY_META\nauthor: CANARY_AUTH\n---\n\nEmail: alice@secret.example.com\n\n| K | V |\n|---|---|\n| 1 | CANARY_TBL |\n",
    )
    .unwrap();
    let red = run_weavon(
        &[
            "redact",
            secret_md.to_str().unwrap(),
            "--profile",
            "all",
            "--scrub-metadata",
            "--term",
            "CANARY_META",
            "--term",
            "CANARY_AUTH",
            "--term",
            "CANARY_TBL",
            "--verify",
            "-o",
            red_pdf.to_str().unwrap(),
        ],
        None,
    );
    assert!(
        red.status.success(),
        "redact --verify failed: {}",
        String::from_utf8_lossy(&red.stderr)
    );
    let raw_red = fs::read(&red_pdf).unwrap();
    for canary in [
        b"CANARY_META".as_slice(),
        b"CANARY_AUTH",
        b"CANARY_TBL",
        b"secret.example.com",
    ] {
        assert!(
            !raw_red.windows(canary.len()).any(|w| w == canary),
            "leaked canary {:?} in redacted PDF",
            String::from_utf8_lossy(canary)
        );
    }

    // 5. Mail merge blocks path traversal in --filename
    let tpl = td.path("tpl.md");
    let evil_data = td.path("evil.json");
    let evil_out = td.path("evil_out");
    fs::write(&tpl, "# Hi {{name}}\n").unwrap();
    fs::write(&evil_data, r#"[{"id":"../../escaped","name":"Mallory"}]"#).unwrap();
    let merge = run_weavon(
        &[
            "merge",
            tpl.to_str().unwrap(),
            "--data",
            evil_data.to_str().unwrap(),
            "--output-dir",
            evil_out.to_str().unwrap(),
            "--filename",
            "{{id}}.html",
        ],
        None,
    );
    assert!(!merge.status.success(), "path traversal in merge must fail");
    assert!(
        !td.path("escaped.html").exists(),
        "escaped file must not exist"
    );

    // 6. --sandbox blocks Typst #read/#include and Org #+INCLUDE from reading sibling CLI inputs
    let sibling = td.path("second.txt");
    let typst_main = td.path("main.typ");
    let org_main = td.path("main.org");
    fs::write(&sibling, "SIBLING_SECRET_CANARY\n").unwrap();
    fs::write(&typst_main, "#read(\"second.txt\")\n").unwrap();
    fs::write(&org_main, "#+INCLUDE: \"second.txt\"\n").unwrap();

    let typst_out = Command::new(WEAVON)
        .current_dir(&td.0)
        .args([
            "--sandbox",
            "-f",
            "typst",
            "-t",
            "plain",
            "main.typ",
            "second.txt",
        ])
        .output()
        .unwrap();
    assert!(
        !typst_out.status.success(),
        "sandboxed Typst #read on sibling CLI input must fail"
    );
    assert_eq!(typst_out.status.code(), Some(99));

    let org_out = Command::new(WEAVON)
        .current_dir(&td.0)
        .args([
            "--sandbox",
            "-f",
            "org",
            "-t",
            "plain",
            "main.org",
            "second.txt",
        ])
        .output()
        .unwrap();
    assert!(org_out.status.success());
    let org_stdout = String::from_utf8(org_out.stdout).unwrap();
    assert_eq!(
        org_stdout.matches("SIBLING").count(),
        1,
        "sandboxed Org #+INCLUDE must not include sibling CLI input: {org_stdout}"
    );
}
