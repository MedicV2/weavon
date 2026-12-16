//! Integration tests of `weavon audit` and `--loss-report`.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a broken fixture stops the test"
)]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

/// A private work folder. `Drop` removes it.
struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Work {
        let dir = std::env::temp_dir().join(format!("weavon-audit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the work folder is made");
        Work(dir.canonicalize().expect("the work folder has a path"))
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).expect("the file is written");
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_input(args, "")
    }

    fn run_with_input(&self, args: &[&str], input: &str) -> Output {
        use std::io::Write;
        let mut child = Command::new(WEAVON)
            .args(args)
            .current_dir(&self.0)
            .env_remove("WEAVON_COMPAT")
            .env_remove("WEAVON_CONFIG")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("weavon starts");
        child
            .stdin
            .take()
            .expect("standard input")
            .write_all(input.as_bytes())
            .expect("the input is written");
        child.wait_with_output().expect("weavon ends")
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|error| {
        panic!("not JSON ({error}): {}", text(bytes));
    })
}

/// Returns `(code, start_line, start_col, end_line, end_col)` of each event
/// with a location, and `(code, 0, 0, 0, 0)` for an event without one.
fn ranges(report: &Value) -> Vec<(String, u64, u64, u64, u64)> {
    report["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| {
            let code = event["code"].as_str().unwrap_or_default().to_owned();
            let location = &event["location"];
            let n = |key: &str| location[key].as_u64().unwrap_or(0);
            (
                code,
                n("start_line"),
                n("start_col"),
                n("end_line"),
                n("end_col"),
            )
        })
        .collect()
}

fn range(code: &str, a: u64, b: u64, c: u64, d: u64) -> (String, u64, u64, u64, u64) {
    (code.to_owned(), a, b, c, d)
}

fn audit_json(work: &Work, args: &[&str]) -> (Value, i32) {
    let mut all = vec!["audit", "--format", "json", "--fail-on", "never"];
    all.extend_from_slice(args);
    let out = work.run(&all);
    assert!(out.status.success(), "{}", text(&out.stderr));
    (json(&out.stdout), out.status.code().unwrap_or(-1))
}

const MARKDOWN: &str = "\
# Title

Some $x^2$ math and [word]{.key} here.

```{=latex}
\\newpage
```

A <b>bold</b> word.

![A chart](gone.png)
";

#[test]
fn markdown_to_plain_pins_each_loss_to_its_source_range() {
    let work = Work::new("md-plain");
    work.write("doc.md", MARKDOWN);
    let (report, _) = audit_json(&work, &["doc.md", "--to", "plain"]);
    assert_eq!(report["source_format"], "markdown");
    assert_eq!(report["target_format"], "plain");
    let found = ranges(&report);
    for expected in [
        range("math-degraded", 3, 6, 3, 11),
        range("attributes-flattened", 3, 21, 3, 33),
        range("raw-block-dropped", 5, 1, 7, 4),
        range("raw-inline-dropped", 9, 3, 9, 6),
        range("raw-inline-dropped", 9, 10, 9, 14),
    ] {
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
    let media = report["events"]
        .as_array()
        .expect("events")
        .iter()
        .find(|event| event["code"] == "media-missing")
        .expect("a missing image");
    assert_eq!(media["subject"], "gone.png");
    assert_eq!(media["severity"], "dropped");
    assert_eq!(media["location"]["start_line"], 11);
    assert_eq!(report["summary"]["status"], "dropped");
}

#[test]
fn markdown_to_html_keeps_raw_html_and_drops_raw_latex() {
    let work = Work::new("md-html");
    work.write("doc.md", MARKDOWN);
    let (report, _) = audit_json(&work, &["doc.md", "-t", "html"]);
    let codes: Vec<String> = ranges(&report).into_iter().map(|r| r.0).collect();
    assert_eq!(codes, ["media-missing", "raw-block-dropped"]);
}

#[test]
fn latex_input_pins_math_and_tables_and_reports_skipped_macros() {
    let work = Work::new("latex");
    work.write(
        "doc.tex",
        "\\section{Intro}\n\nText $a+b$ and \\foo{bar} here.\n\n\\begin{tabular}{ll}\n\\multicolumn{2}{c}{Head} \\\\\n1 & 2 \\\\\n\\end{tabular}\n",
    );
    let (report, _) = audit_json(&work, &["doc.tex", "--to", "plain"]);
    let found = ranges(&report);
    assert!(
        found.contains(&range("math-degraded", 3, 6, 3, 11)),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|r| r.0 == "table-degraded" && r.1 == 5 && r.2 == 1),
        "{found:?}"
    );
    assert!(
        found.iter().any(|r| r.0 == "skipped-content" && r.1 == 3),
        "{found:?}"
    );
}

#[test]
fn typst_input_pins_math() {
    let work = Work::new("typst");
    work.write("doc.typ", "= Title\n\nSome $x + 1$ math.\n");
    let (report, _) = audit_json(&work, &["doc.typ", "--to", "plain"]);
    assert_eq!(ranges(&report), [range("math-degraded", 3, 6, 3, 13)]);
}

#[test]
fn html_input_reports_span_attributes_and_merged_cells() {
    let work = Work::new("html");
    work.write(
        "doc.html",
        "<p>A <span class=\"x\">b</span> c</p>\n<table><tr><td colspan=\"2\">x</td></tr><tr><td>1</td><td>2</td></tr></table>\n",
    );
    let (report, _) = audit_json(&work, &["doc.html", "--to", "plain"]);
    let found = ranges(&report);
    let codes: Vec<&str> = found.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(codes, ["attributes-flattened", "table-degraded"]);
    // Each event of a text input has a line in the HTML file.
    assert!(found.iter().all(|r| r.1 >= 1), "{found:?}");
    assert_eq!(found[0].1, 1);
    assert_eq!(found[1].1, 2);
}

/// Makes a DOCX file with two tracked changes and one comment.
fn tracked_docx(work: &Work) {
    work.write(
        "src.md",
        "Hello [new]{.insertion author=\"A\" date=\"2020-01-01T00:00:00Z\"} and [old]{.deletion author=\"B\" date=\"2020-01-01T00:00:00Z\"}.\n\n[Note]{.comment-start id=\"0\" author=\"C\" date=\"2020-01-01T00:00:00Z\"}text[]{.comment-end id=\"0\"}\n",
    );
    let out = work.run(&["src.md", "-o", "tracked.docx"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
}

#[test]
fn docx_input_reports_stripped_comments_and_tracked_changes() {
    let work = Work::new("docx");
    tracked_docx(&work);
    let (report, _) = audit_json(&work, &["tracked.docx", "--to", "markdown"]);
    let events = report["events"].as_array().expect("events");
    let codes: Vec<&str> = events.iter().filter_map(|e| e["code"].as_str()).collect();
    assert_eq!(
        codes,
        ["office-tracked-change-dropped", "office-comment-dropped"]
    );
    assert_eq!(events[0]["count"], 2);
    assert_eq!(events[0]["origin"], "reader");
    assert_eq!(events[0]["category"], "tracked-change");
    assert_eq!(events[1]["count"], 1);
    // A binary input has no source text, so there is no location.
    assert!(events.iter().all(|event| event["location"].is_null()));

    // --track-changes=all keeps the changes and the comments.
    let (all, _) = audit_json(
        &work,
        &["tracked.docx", "--to", "markdown", "--track-changes=all"],
    );
    assert_eq!(all["summary"]["events"], 0);
    let rejected = work.run(&[
        "audit",
        "tracked.docx",
        "--to",
        "markdown",
        "--track-changes",
        "reject",
    ]);
    assert!(text(&rejected.stdout).contains("the old text"));
}

#[test]
fn the_three_forms_of_audit() {
    let work = Work::new("forms");
    work.write("doc.md", "A <b>x</b> and $y$.\n");
    let human = work.run(&["audit", "doc.md", "--to", "plain"]);
    let human_text = text(&human.stdout);
    assert!(
        human_text.starts_with("doc.md:1:3: dropped[raw-inline-dropped]: "),
        "{human_text}"
    );
    assert!(human_text.contains("doc.md:1:16: degraded[math-degraded]: "));
    assert!(
        human_text.contains(
            "Loss report markdown -> plain: 3 event(s): 2 dropped, 1 degraded, 0 flattened"
        )
    );
    assert!(human_text.contains("Fidelity: 76/100 (dropped)"));

    let (report, _) = audit_json(&work, &["doc.md", "--to", "plain"]);
    assert_eq!(report["version"], 1);
    assert_eq!(report["summary"]["fidelity_score"], 76);
    let first = &report["events"][0];
    for key in [
        "code",
        "severity",
        "category",
        "origin",
        "message",
        "subject",
        "node_path",
        "node_kind",
        "location",
        "count",
    ] {
        assert!(first.get(key).is_some(), "the key {key}");
    }
    assert_eq!(first["location"]["precision"], "exact");

    let sarif = work.run(&[
        "audit",
        "doc.md",
        "--to",
        "plain",
        "--format",
        "sarif",
        "--fail-on",
        "never",
    ]);
    let log = json(&sarif.stdout);
    assert_eq!(log["version"], "2.1.0");
    assert_eq!(
        log["$schema"],
        "https://json.schemastore.org/sarif-2.1.0.json"
    );
    let run = &log["runs"][0];
    assert_eq!(run["tool"]["driver"]["name"], "weavon");
    assert_eq!(run["results"][0]["level"], "error");
    assert_eq!(
        run["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "doc.md"
    );
    assert_eq!(
        run["results"][0]["locations"][0]["physicalLocation"]["region"]["startColumn"],
        3
    );
    assert_eq!(run["properties"]["summary"]["dropped"], 2);
}

#[test]
fn fail_on_gives_the_exit_code() {
    let work = Work::new("fail-on");
    work.write("dropped.md", "A <b>x</b>.\n");
    work.write("degraded.md", "Math $y$.\n");
    work.write("flattened.md", "A [word]{.key}.\n");
    let code = |file: &str, fail_on: Option<&str>| {
        let mut args = vec!["audit", file, "--to", "plain"];
        if let Some(level) = fail_on {
            args.extend(["--fail-on", level]);
        }
        work.run(&args).status.code().expect("an exit code")
    };
    // The default is `dropped`.
    assert_eq!(code("dropped.md", None), 1);
    assert_eq!(code("degraded.md", None), 0);
    assert_eq!(code("degraded.md", Some("degraded")), 1);
    assert_eq!(code("flattened.md", Some("degraded")), 0);
    assert_eq!(code("flattened.md", Some("any")), 1);
    assert_eq!(code("dropped.md", Some("never")), 0);
}

#[test]
fn a_clean_conversion_has_no_events() {
    let work = Work::new("clean");
    work.write(
        "doc.md",
        "# Title\n\nSome *text* and a [link](https://x.test).\n",
    );
    let out = work.run(&["audit", "doc.md", "--to", "html", "--fail-on", "any"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("0 event(s)"));
    assert!(text(&out.stdout).contains("Fidelity: 100/100 (lossless)"));
    let (report, _) = audit_json(&work, &["doc.md", "--to", "html"]);
    assert_eq!(report["summary"]["events"], 0);
    assert_eq!(report["summary"]["status"], "lossless");
    assert_eq!(report["events"], Value::Array(Vec::new()));
}

#[test]
fn audit_reads_standard_input_and_needs_a_target() {
    let work = Work::new("stdin");
    let out = work.run_with_input(
        &[
            "audit", "-f", "markdown", "--to", "plain", "--format", "json",
        ],
        "Math $y$.\n",
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(json(&out.stdout)["summary"]["degraded"], 1);
    let missing = work.run(&["audit", "doc.md"]);
    assert_eq!(missing.status.code(), Some(6));
    assert!(text(&missing.stderr).contains("--to FORMAT"));
    let bad = work.run(&["audit", "doc.md", "--to", "plain", "--fail-on", "warn"]);
    assert_eq!(bad.status.code(), Some(6));
    assert!(text(&bad.stderr).contains("unknown --fail-on value"));
}

#[test]
fn loss_report_writes_the_output_and_the_report_to_standard_error() {
    let work = Work::new("loss-report");
    work.write("doc.md", "A <b>x</b> and $y$.\n");
    let out = work.run(&["doc.md", "-t", "plain", "--loss-report"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout).replace("\r\n", "\n"), "A x and y.\n");
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("doc.md:1:3: dropped[raw-inline-dropped]"),
        "{stderr}"
    );
    assert!(stderr.contains("Fidelity: 76/100 (dropped)"));

    let out = work.run(&[
        "doc.md",
        "-t",
        "plain",
        "--loss-report=json",
        "-o",
        "out.txt",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        std::fs::read_to_string(work.0.join("out.txt"))
            .expect("the output")
            .replace("\r\n", "\n"),
        "A x and y.\n"
    );
    let report = json(&out.stderr);
    assert_eq!(report["target_format"], "plain");
    assert_eq!(ranges(&report)[0], range("raw-inline-dropped", 1, 3, 1, 6));

    let out = work.run(&["doc.md", "-t", "plain", "--loss-report=sarif"]);
    let log = json(&out.stderr);
    assert_eq!(log["version"], "2.1.0");
    assert_eq!(log["runs"][0]["results"].as_array().map(Vec::len), Some(3));

    let bad = work.run(&["doc.md", "-t", "plain", "--loss-report=xml"]);
    assert!(!bad.status.success());
    assert!(text(&bad.stderr).contains("Unknown --loss-report value 'xml'"));
}

#[cfg(all(unix, feature = "lua"))]
#[test]
fn the_human_loss_report_shows_a_format_name_with_no_control_character() {
    let work = Work::new("control-name");
    let name = "\u{1b}[1m\u{9b}\u{7f}.lua";
    work.write(
        &format!("w{name}"),
        "function Writer(doc, opts) return '' end\n",
    );
    work.write(
        &format!("r{name}"),
        "function Reader(input, opts) return pandoc.Pandoc({}) end\n",
    );
    work.write("doc.md", "x\n");
    let writer = format!("./w{name}");
    let reader = format!("./r{name}");
    for args in [
        ["doc.md", "-t", writer.as_str(), "--loss-report=human"],
        ["-f", reader.as_str(), "doc.md", "--loss-report=human"],
    ] {
        let out = work.run(&args);
        let stderr = text(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        assert!(stderr.contains("\u{241b}[1m"), "{stderr}");
        assert!(
            !stderr.chars().any(|c| c.is_control() && c != '\n'),
            "{:?}",
            out.stderr
        );
    }
}

#[cfg(all(unix, feature = "lua"))]
fn stderr_on_a_terminal(dir: &std::path::Path, args: &[&str]) -> Vec<u8> {
    // The runner keeps the terminal open until Weavon ends, because macOS
    // drops the unread output of a terminal at its last close.
    const RUNNER: &str = "import os, pty, select, subprocess, sys
master, slave = pty.openpty()
p = subprocess.Popen(sys.argv[1:], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=slave)
out = b''
while True:
    ended = p.poll() is not None
    while select.select([master], [], [], 0 if ended else 0.05)[0]:
        out += os.read(master, 4096)
    if ended:
        break
sys.stdout.buffer.write(out)
";
    let output = Command::new("python3")
        .args(["-c", RUNNER, WEAVON])
        .env("TERM", "xterm-256color")
        .env_remove("NO_COLOR")
        .args(args)
        .current_dir(dir)
        .env_remove("WEAVON_COMPAT")
        .env_remove("WEAVON_CONFIG")
        .stdin(Stdio::null())
        .output()
        .expect("python3 runs Weavon on a pseudo terminal");
    output.stdout
}

#[cfg(all(unix, feature = "lua"))]
#[test]
fn the_colored_loss_report_on_a_terminal_shows_a_format_name_with_no_control_character() {
    let work = Work::new("control-name-terminal");
    let name = "\u{1b}[1m\u{9b}\u{7f}.lua";
    work.write(
        &format!("w{name}"),
        "function Writer(doc, opts) return '' end\n",
    );
    work.write(
        &format!("r{name}"),
        "function Reader(input, opts) return pandoc.Pandoc({}) end\n",
    );
    work.write("doc.md", "x\n");
    let writer = format!("./w{name}");
    let reader = format!("./r{name}");
    for args in [
        ["doc.md", "-t", writer.as_str(), "--loss-report=human"],
        ["-f", reader.as_str(), "doc.md", "--loss-report=human"],
    ] {
        let terminal = text(&stderr_on_a_terminal(&work.0, &args));
        assert!(
            terminal.starts_with("\u{1b}[1mLoss report\u{1b}[0m "),
            "{terminal:?}"
        );
        assert!(
            terminal.contains("\u{241b}[1m\u{fffd}\u{2421}.lua"),
            "{terminal:?}"
        );
        let plain = terminal.replace("\u{1b}[1m", "").replace("\u{1b}[0m", "");
        assert!(
            !plain
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r')),
            "{terminal:?}"
        );
    }
}

#[test]
fn loss_report_file_takes_its_form_from_the_name() {
    let work = Work::new("loss-file");
    work.write("doc.md", "A <b>x</b>.\n");
    let out = work.run(&[
        "doc.md",
        "-t",
        "plain",
        "--loss-report-file",
        "reports/loss.json",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout).replace("\r\n", "\n"), "A x.\n");
    assert!(text(&out.stderr).is_empty(), "{}", text(&out.stderr));
    let report = json(&std::fs::read(work.0.join("reports/loss.json")).expect("the report"));
    assert_eq!(report["summary"]["dropped"], 2);

    let out = work.run(&["doc.md", "-t", "plain", "--loss-report-file=loss.sarif"]);
    assert!(out.status.success());
    let log = json(&std::fs::read(work.0.join("loss.sarif")).expect("the report"));
    assert_eq!(log["version"], "2.1.0");

    // An explicit form wins over the name.
    let out = work.run(&[
        "doc.md",
        "-t",
        "plain",
        "--loss-report=human",
        "--loss-report-file=loss.txt.json",
    ]);
    assert!(out.status.success());
    let human = std::fs::read_to_string(work.0.join("loss.txt.json")).expect("the report");
    assert!(human.contains("Loss report markdown -> plain"));
}

// The braces must balance for Markdown to parse the formula. The denominator is missing.
const BROKEN_MATH: &str = "Twice $\\frac{}$ and $\\frac{}$, once $x^2$.\n";

#[test]
fn audit_pins_each_math_fallback_of_the_pdf_engine_to_its_formula() {
    let work = Work::new("math-fallback");
    work.write("doc.md", BROKEN_MATH);
    let (report, _) = audit_json(&work, &["doc.md", "--to", "pdf"]);
    let facts: Vec<_> = report["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["code"] == "W_PDF_MATH_FALLBACK")
        .map(|event| {
            let location = &event["location"];
            let n = |key: &str| location[key].as_u64().unwrap_or(0);
            (
                event["category"].as_str().unwrap_or_default(),
                event["subject"].as_str().unwrap_or_default(),
                event["node_path"].as_str().unwrap_or_default(),
                event["node_kind"].as_str().unwrap_or_default(),
                n("start_line"),
                n("start_col"),
                n("end_line"),
                n("end_col"),
                location["precision"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        facts,
        [
            ("math", r"\frac{}", "/0/2", "Math", 1, 7, 1, 16, "exact"),
            ("math", r"\frac{}", "/0/6", "Math", 1, 21, 1, 30, "exact"),
        ]
    );

    let sarif = work.run(&[
        "audit",
        "doc.md",
        "--to",
        "pdf",
        "--format",
        "sarif",
        "--fail-on",
        "never",
    ]);
    assert!(sarif.status.success(), "{}", text(&sarif.stderr));
    let log = json(&sarif.stdout);
    let results: Vec<_> = log["runs"][0]["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter(|result| result["ruleId"] == "W_PDF_MATH_FALLBACK")
        .map(|result| {
            let region = &result["locations"][0]["physicalLocation"]["region"];
            (
                result["properties"]["category"]
                    .as_str()
                    .unwrap_or_default(),
                result["properties"]["subject"].as_str().unwrap_or_default(),
                result["properties"]["nodePath"]
                    .as_str()
                    .unwrap_or_default(),
                region["startLine"].as_u64().unwrap_or(0),
                region["startColumn"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    assert_eq!(
        results,
        [
            ("math", r"\frac{}", "/0/2", 1, 7),
            ("math", r"\frac{}", "/0/6", 1, 21),
        ]
    );
}

#[test]
fn loss_report_folds_writer_warnings_once() {
    let work = Work::new("writer");
    work.write("doc.md", "![A chart](gone.png)\n");
    let out = work.run(&["doc.md", "-o", "out.docx", "--loss-report=json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report = json(
        text(&out.stderr)
            .lines()
            .find(|line| line.starts_with('{'))
            .expect("the report line")
            .as_bytes(),
    );
    let codes: Vec<&str> = report["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter_map(|event| event["code"].as_str())
        .collect();
    // The reader check and the writer warning are about the same image.
    assert_eq!(codes, ["media-missing"]);
}

#[test]
fn compat_mode_rejects_loss_report_and_reads_audit_as_a_file() {
    let work = Work::new("compat");
    work.write("doc.md", "Text.\n");
    let out = work.run(&[
        "--compat=pandoc-3.14",
        "doc.md",
        "-t",
        "plain",
        "--loss-report",
    ]);
    assert_eq!(out.status.code(), Some(6));
    assert!(text(&out.stderr).contains("Unknown option --loss-report."));
    let out = work.run(&[
        "--compat=pandoc-3.14",
        "doc.md",
        "--loss-report-file=x.json",
    ]);
    assert_eq!(out.status.code(), Some(6));
    assert!(text(&out.stderr).contains("Unknown option --loss-report-file."));

    // `audit` is an input file name in compat mode.
    let missing = work.run(&["--compat=pandoc-3.14", "audit", "-t", "plain"]);
    assert!(!missing.status.success());
    assert!(text(&missing.stderr).contains("audit: withBinaryFile: does not exist"));
    work.write("audit", "*Audit* file.\n");
    let out = work.run(&["--compat=pandoc-3.14", "audit", "-t", "html"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout).replace("\r\n", "\n"),
        "<p><em>Audit</em> file.</p>\n"
    );
}

#[test]
fn loss_report_file_never_overwrites_an_input_or_the_output() {
    let work = Work::new("clash");
    work.write("doc.md", "A <b>x</b>.\n");
    std::fs::create_dir_all(work.0.join("sub")).expect("the folder is made");
    for (report, output) in [
        ("doc.md", None),
        ("./sub/../doc.md", None),
        ("out.txt", Some("out.txt")),
        ("sub/../new.txt", Some("new.txt")),
    ] {
        let mut args = vec!["doc.md", "-t", "plain", "--loss-report-file", report];
        if let Some(output) = output {
            args.extend(["-o", output]);
        }
        let out = work.run(&args);
        assert!(!out.status.success(), "{report}");
        let stderr = text(&out.stderr);
        assert!(
            stderr.contains("so the report would overwrite it"),
            "{stderr}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(work.0.join("doc.md")).expect("the input"),
        "A <b>x</b>.\n"
    );
    assert!(!work.0.join("out.txt").exists());
    assert!(!work.0.join("new.txt").exists());

    // The workers of a batch would write the same report file.
    work.write("two.md", "B.\n");
    let out = work.run(&[
        "doc.md",
        "two.md",
        "--output-dir",
        "site",
        "--loss-report-file",
        "loss.json",
    ]);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("--loss-report-file needs one output file"),
        "{}",
        text(&out.stderr)
    );
    assert!(!work.0.join("loss.json").exists());
}

#[test]
fn file_scope_gives_no_exact_range_of_another_file() {
    let work = Work::new("file-scope");
    // The raw block of each file is its second block, so the span table of
    // the last read (b.md) has an entry at the path of the raw block of
    // a.md, with offsets in b.md.
    work.write("a.md", "One.\n\n```{=latex}\n\\alpha\n```\n");
    work.write(
        "b.md",
        "A much longer first paragraph of the second file.\n\n```{=latex}\n\\bfseries\n```\n",
    );
    let out = work.run(&[
        "--file-scope",
        "a.md",
        "b.md",
        "-t",
        "html",
        "--loss-report=json",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report = json(&out.stderr);
    let events = report["events"].as_array().expect("events");
    let codes: Vec<&str> = events.iter().filter_map(|e| e["code"].as_str()).collect();
    assert_eq!(
        codes,
        ["raw-block-dropped", "raw-block-dropped"],
        "{report}"
    );
    assert!(
        events
            .iter()
            .all(|event| event["location"]["precision"] != "exact"),
        "{report}"
    );
    // The text search finds the raw block of the first file.
    assert_eq!(ranges(&report)[0], range("raw-block-dropped", 4, 1, 4, 7));
}

/// Makes a DOCX file with one comment and no tracked change.
fn commented_docx(work: &Work) {
    work.write(
        "commented.md",
        "[Note]{.comment-start id=\"0\" author=\"C\" date=\"2020-01-01T00:00:00Z\"}text[]{.comment-end id=\"0\"}\n",
    );
    let out = work.run(&["commented.md", "-o", "commented.docx"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
}

#[test]
fn a_native_office_round_trip_keeps_the_package() {
    let work = Work::new("round-trip");
    commented_docx(&work);
    let (lossy, _) = audit_json(&work, &["commented.docx", "--to", "markdown"]);
    assert_eq!(lossy["events"][0]["code"], "office-comment-dropped");

    let out = work.run(&[
        "audit",
        "commented.docx",
        "--to",
        "docx",
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report = json(&out.stdout);
    assert_eq!(report["summary"]["events"], 0, "{report}");

    // Accepting the tracked changes makes a new package, so the changes go.
    tracked_docx(&work);
    let (accepted, _) = audit_json(&work, &["tracked.docx", "--to", "docx"]);
    assert_eq!(
        accepted["events"][0]["code"], "office-tracked-change-dropped",
        "{accepted}"
    );
    let (all, code) = audit_json(
        &work,
        &["tracked.docx", "--to", "docx", "--track-changes=all"],
    );
    assert_eq!(
        (all["summary"]["events"].as_u64(), code),
        (Some(0), 0),
        "{all}"
    );

    work.write("slides.md", "# One\n\nText.\n\n# Two\n\n- A\n- B\n");
    let out = work.run(&["slides.md", "-o", "slides.pptx"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let (slides, _) = audit_json(&work, &["slides.pptx", "--to", "pptx"]);
    assert_eq!(slides["summary"]["events"], 0, "{slides}");
}

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3a, 0x7e, 0x9b,
    0x55, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x01, 0x48, 0xaf, 0xa4, 0x71, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

#[test]
fn an_embedded_docx_image_is_not_missing() {
    let work = Work::new("embedded-image");
    std::fs::write(work.0.join("dot.png"), TINY_PNG).expect("the image is written");
    work.write("pic.md", "![A dot](dot.png)\n");
    let out = work.run(&["pic.md", "-o", "pic.docx"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    std::fs::remove_file(work.0.join("dot.png")).expect("the image is removed");
    let (report, _) = audit_json(&work, &["pic.docx", "--to", "html"]);
    assert_eq!(report["summary"]["events"], 0, "{report}");
}

/// Regression: one dropped raw HTML block counted as two drops for PDF: the
/// tree event and the diagnostic of the embedded PDF writer.
#[test]
fn one_dropped_raw_block_counts_once() {
    let work = Work::new("raw-once");
    work.write("doc.md", "```{=html}\n<section>Keep</section>\n```\n");
    let (report, _) = audit_json(&work, &["-t", "pdf", "doc.md"]);
    assert_eq!(report["summary"]["dropped"], 1, "{report}");
    assert_eq!(report["summary"]["events"], 1, "{report}");
    assert_eq!(report["events"][0]["code"], "raw-block-dropped", "{report}");
}

/// A formula that is math in the source and that the PDF engine cannot
/// typeset.
const BROKEN: &str = r"\xlongequal{abc}";

/// Returns the `W_PDF_MATH_FALLBACK` events of a JSON loss report as
/// `(category, subject, node_path, node_kind, location)`.
fn math_fallbacks(report: &Value) -> Vec<(String, String, String, String, Value)> {
    report["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| event["code"] == "W_PDF_MATH_FALLBACK")
        .map(|event| {
            let field = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
            (
                field("category"),
                field("subject"),
                field("node_path"),
                field("node_kind"),
                event["location"].clone(),
            )
        })
        .collect()
}

/// Returns the `W_PDF_MATH_FALLBACK` results of a SARIF log as
/// `(category, subject, nodePath, startLine, startColumn)`.
fn sarif_math_fallbacks(log: &Value) -> Vec<(String, String, String, Value, Value)> {
    log["runs"][0]["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter(|result| result["ruleId"] == "W_PDF_MATH_FALLBACK")
        .map(|result| {
            let property = |key: &str| {
                result["properties"][key]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            };
            let region = &result["locations"][0]["physicalLocation"]["region"];
            (
                property("category"),
                property("subject"),
                property("nodePath"),
                region["startLine"].clone(),
                region["startColumn"].clone(),
            )
        })
        .collect()
}

fn audit_sarif(work: &Work, args: &[&str]) -> Value {
    let mut all = vec!["audit", "--format", "sarif", "--fail-on", "never"];
    all.extend_from_slice(args);
    let out = work.run(&all);
    assert!(out.status.success(), "{}", text(&out.stderr));
    json(&out.stdout)
}

#[test]
fn audit_gives_each_math_fallback_its_formula_node_and_range() {
    // Two long formulas that differ only at the end.
    let long_c = format!(r"\xlongequal{{{}}}", "c".repeat(230));
    let long_d = format!(r"\xlongequal{{{}d}}", "c".repeat(229));
    let lines = [
        "# Report".to_owned(),
        String::new(),
        format!("`${BROKEN}$` is code."),
        String::new(),
        format!("Twice ${BROKEN}$ and $x^2$${BROKEN}$."),
        String::new(),
        format!("Also **${BROKEN}$**."),
        String::new(),
        format!("> ${long_c}$"),
        String::new(),
        format!("* ${long_d}$"),
        String::new(),
        "| Formula |".to_owned(),
        "|---|".to_owned(),
        format!("| ${BROKEN}$ |"),
    ];
    let work = Work::new("math-fallback-node");
    work.write("doc.md", &(lines.join("\n") + "\n"));
    // The range of `$tex$` at character `col` (from 1) of line `line`.
    let at = |line: u64, col: usize, tex: &str| {
        serde_json::json!({
            "file": "doc.md",
            "start_line": line,
            "start_col": col,
            "end_line": line,
            "end_col": col + tex.chars().count() + 2,
            "precision": "exact",
        })
    };
    let math = |tex: &str, path: &str, location: Value| {
        (
            "math".to_owned(),
            tex.to_owned(),
            path.to_owned(),
            "Math".to_owned(),
            location,
        )
    };
    let expected = [
        math(BROKEN, "/2/2", at(5, 7, BROKEN)),
        math(BROKEN, "/2/7", at(5, 35, BROKEN)),
        math(BROKEN, "/3/2/0", at(7, 8, BROKEN)),
        math(&long_c, "/4/0/0", at(9, 3, &long_c)),
        math(&long_d, "/5/0/0/0", at(11, 3, &long_d)),
        // The reader records no span in a table cell, so the range is the
        // range of the table.
        math(
            BROKEN,
            "/6/2/0/0",
            serde_json::json!({
                "file": "doc.md",
                "start_line": 13,
                "start_col": 1,
                "end_line": 15,
                "end_col": 23,
                "precision": "approximate",
            }),
        ),
    ];
    let (report, _) = audit_json(&work, &["doc.md", "--to", "pdf"]);
    assert_eq!(math_fallbacks(&report), expected);

    let log = audit_sarif(&work, &["doc.md", "--to", "pdf"]);
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(category, subject, path, _, location)| {
            let start = |key: &str| location[key].clone();
            (
                category,
                subject,
                path,
                start("start_line"),
                start("start_col"),
            )
        })
        .collect();
    assert_eq!(sarif_math_fallbacks(&log), expected);
}

#[test]
fn audit_names_each_math_fallback_of_a_document_without_source_ranges() {
    // A Pandoc JSON document has no source ranges.
    let math = |tex: &str| serde_json::json!({"t": "Math", "c": [{"t": "InlineMath"}, tex]});
    let space = serde_json::json!({"t": "Space"});
    let doc = serde_json::json!({
        "pandoc-api-version": [1, 23, 1, 2],
        "meta": {},
        "blocks": [
            {"t": "Para", "c": [math(BROKEN), space, math("x^2"), space, math(BROKEN)]},
            {"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Strong", "c": [math(BROKEN)]}]}]},
        ],
    });
    let work = Work::new("math-fallback-json");
    work.write("doc.json", &doc.to_string());
    let args = ["doc.json", "--from", "json", "--to", "pdf"];
    let (report, _) = audit_json(&work, &args);
    let none = |path: &str| {
        (
            "math".to_owned(),
            BROKEN.to_owned(),
            path.to_owned(),
            "Math".to_owned(),
            Value::Null,
        )
    };
    assert_eq!(
        math_fallbacks(&report),
        [none("/0/0"), none("/0/4"), none("/1/0/0/0")]
    );

    let log = audit_sarif(&work, &args);
    let expected: Vec<_> = ["/0/0", "/0/4", "/1/0/0/0"]
        .into_iter()
        .map(|path| {
            let (category, subject, path, _, _) = none(path);
            (category, subject, path, Value::Null, Value::Null)
        })
        .collect();
    assert_eq!(sarif_math_fallbacks(&log), expected);
}

/// Returns `(code, node_path, location)` of each event of the JSON loss
/// report that a conversion with `--loss-report=json` writes to standard
/// error.
fn loss_report_locations(
    work: &Work,
    args: &[&str],
    codes: &[&str],
) -> Vec<(String, String, Value)> {
    let mut all = args.to_vec();
    all.push("--loss-report=json");
    let out = work.run(&all);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report = json(
        text(&out.stderr)
            .lines()
            .find(|line| line.starts_with('{'))
            .expect("the report line")
            .as_bytes(),
    );
    report["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|event| codes.contains(&event["code"].as_str().unwrap_or_default()))
        .map(|event| {
            let field = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
            (field("code"), field("node_path"), event["location"].clone())
        })
        .collect()
}

#[test]
fn a_filter_that_moves_the_blocks_keeps_each_location_on_its_own_node() {
    let work = Work::new("filter-shift");
    work.write(
        "doc.md",
        &format!("A ${BROKEN}$ [a]{{.key}}.\n\nB ${BROKEN}$ [b]{{.key}}.\n"),
    );
    // The filter puts a new paragraph before the two paragraphs of the
    // source, so the path of each node changes.
    work.write(
        "prepend.lua",
        "function Pandoc(doc)\n  \
         table.insert(doc.blocks, 1, pandoc.Para({pandoc.Str(\"New\")}))\n  \
         return doc\nend\n",
    );
    let exact = |line: u64, start_col: u64, end_col: u64| {
        serde_json::json!({
            "file": "doc.md",
            "start_line": line,
            "start_col": start_col,
            "end_line": line,
            "end_col": end_col,
            "precision": "exact",
        })
    };
    let event =
        |code: &str, path: &str, location: Value| (code.to_owned(), path.to_owned(), location);

    let pdf = ["doc.md", "-o", "out.pdf", "--lua-filter", "prepend.lua"];
    assert_eq!(
        loss_report_locations(&work, &pdf, &["W_PDF_MATH_FALLBACK"]),
        [
            event("W_PDF_MATH_FALLBACK", "/1/2", exact(1, 3, 21)),
            event("W_PDF_MATH_FALLBACK", "/2/2", exact(3, 3, 21)),
        ]
    );

    let plain = ["doc.md", "-t", "plain", "-o", "out.txt", "--lua-filter"];
    let codes = ["math-degraded", "attributes-flattened"];
    assert_eq!(
        loss_report_locations(&work, &[&plain[..], &["prepend.lua"]].concat(), &codes),
        [
            event("math-degraded", "/1/2", exact(1, 3, 21)),
            event("attributes-flattened", "/1/4", exact(1, 22, 31)),
            event("math-degraded", "/2/2", exact(3, 3, 21)),
            event("attributes-flattened", "/2/4", exact(3, 22, 31)),
        ]
    );

    // Of two paragraphs that change places, only one keeps its locations.
    // The other one has no location, and not the location of another node.
    work.write(
        "swap.lua",
        "function Pandoc(doc)\n  \
         table.insert(doc.blocks, 1, table.remove(doc.blocks, 2))\n  \
         return doc\nend\n",
    );
    assert_eq!(
        loss_report_locations(&work, &[&plain[..], &["swap.lua"]].concat(), &codes),
        [
            event("math-degraded", "/0/2", exact(3, 3, 21)),
            event("attributes-flattened", "/0/4", exact(3, 22, 31)),
            event("math-degraded", "/1/2", Value::Null),
            event("attributes-flattened", "/1/4", Value::Null),
        ]
    );
}
