//! Integration tests of `weavon check`, the `--fail-on` list, and the alias `scan`.

#![allow(clippy::expect_used, reason = "a broken fixture stops the test")]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

mod eol;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

const SKIPPED_LEVEL_AND_RAW_HTML: &str = "# A\n\n### B\n\nA <b>x</b>.\n";

struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Work {
        let dir = std::env::temp_dir().join(format!("weavon-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the work folder is made");
        let work = Work(dir.canonicalize().expect("the work folder has a path"));
        work.write("both.md", SKIPPED_LEVEL_AND_RAW_HTML);
        work.write("dropped.md", "A <b>x</b>.\n");
        work.write("degraded.md", "Math $y$.\n");
        work.write("flattened.md", "A [word]{.key}.\n");
        work
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).expect("the file is written");
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_input(args, "")
    }

    fn run_with_input(&self, args: &[&str], input: &str) -> Output {
        self.command(args, input, |_| {})
    }

    fn command(&self, args: &[&str], input: &str, setup: impl FnOnce(&mut Command)) -> Output {
        use std::io::Write;
        let mut command = Command::new(WEAVON);
        command
            .args(args)
            .current_dir(&self.0)
            .env_remove("WEAVON_COMPAT")
            .env_remove("WEAVON_CONFIG")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        setup(&mut command);
        let mut child = command.spawn().expect("weavon starts");
        child
            .stdin
            .take()
            .expect("standard input")
            .write_all(input.as_bytes())
            .expect("the input is written");
        child.wait_with_output().expect("weavon ends")
    }

    fn code(&self, args: &[&str]) -> i32 {
        let out = self.run(args);
        out.status.code().expect("an exit code")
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

fn assert_same(first: &Output, second: &Output, what: &str) {
    assert_eq!(text(&first.stdout), text(&second.stdout), "{what}");
    assert_eq!(text(&first.stderr), text(&second.stderr), "{what}");
    assert_eq!(first.status.code(), second.status.code(), "{what}");
}

fn codes(json: &[u8]) -> Vec<String> {
    let diagnostics: Value = serde_json::from_slice(json).expect("a JSON array");
    diagnostics
        .as_array()
        .expect("an array")
        .iter()
        .map(|d| d["code"].as_str().expect("a code").to_owned())
        .collect()
}

#[test]
fn fail_on_takes_a_comma_list_of_items() {
    let work = Work::new("fail-on");
    let code = |checks: &str, file: &str, fail_on: Option<&str>| {
        let mut args = vec!["check", "--checks", checks, "--to", "plain", file];
        if let Some(list) = fail_on {
            args.extend(["--fail-on", list]);
        }
        work.code(&args)
    };
    let cases: [(&str, &str, Option<&str>, i32); 26] = [
        ("lint", "both.md", None, 0),
        ("lint", "both.md", Some("error"), 0),
        ("lint", "both.md", Some("warning"), 1),
        ("lint", "both.md", Some("any"), 1),
        ("lint", "both.md", Some("never"), 0),
        ("lint", "both.md", Some("dropped,degraded"), 0),
        ("injection", "both.md", None, 1),
        ("injection", "both.md", Some("warning"), 1),
        ("injection", "both.md", Some("dropped,degraded"), 0),
        ("injection", "both.md", Some("never"), 0),
        ("audit", "dropped.md", None, 0),
        ("audit", "dropped.md", Some("error,warning"), 0),
        ("audit", "dropped.md", Some("dropped"), 1),
        ("audit", "dropped.md", Some("degraded"), 1),
        ("audit", "degraded.md", Some("dropped"), 0),
        ("audit", "degraded.md", Some("degraded"), 1),
        ("audit", "flattened.md", Some("degraded"), 0),
        ("audit", "flattened.md", Some("any"), 1),
        ("audit", "dropped.md", Some("never"), 0),
        ("lint,audit", "both.md", None, 0),
        ("lint,audit", "both.md", Some("error"), 0),
        ("lint,audit", "both.md", Some("warning"), 1),
        ("lint,audit", "both.md", Some("error,dropped"), 1),
        ("lint,audit", "both.md", Some("error,degraded"), 1),
        ("lint,audit", "degraded.md", Some("error,dropped"), 0),
        ("lint,audit", "both.md", Some("never"), 0),
    ];
    for (checks, file, fail_on, expected) in cases {
        assert_eq!(
            code(checks, file, fail_on),
            expected,
            "--checks {checks} {file} --fail-on {fail_on:?}"
        );
    }
}

#[test]
fn check_fails_on_an_error_and_its_aliases_keep_their_defaults() {
    let work = Work::new("defaults");
    assert_eq!(work.code(&["check", "--checks", "lint", "both.md"]), 0);
    assert_eq!(work.code(&["lint", "both.md"]), 1);
    let check_audit = ["check", "--checks", "audit", "--to", "plain", "both.md"];
    assert_eq!(work.code(&check_audit), 0);
    assert_eq!(work.code(&["audit", "--to", "plain", "both.md"]), 1);
    assert_eq!(work.code(&["check", "--checks", "injection", "both.md"]), 1);
}

#[test]
fn a_bad_fail_on_list_stops_each_command_with_an_option_error() {
    let work = Work::new("bad-fail-on");
    let bad = [
        "never,error",
        "error,never",
        "never,never",
        "error,",
        ",error",
        "",
        "error,,warning",
        "bogus",
        "Error",
        " error",
    ];
    let run = |command: &str, fail_on: &str| {
        let options: &[&str] = match command {
            "check" => &["--checks", "lint,audit", "--to", "plain"],
            "audit" => &["--to", "plain"],
            _ => &[],
        };
        work.run(&[&[command, "--fail-on", fail_on], options, &["both.md"]].concat())
    };
    for command in ["check", "lint", "audit"] {
        for value in bad {
            let out = run(command, value);
            let stderr = text(&out.stderr);
            assert_eq!(out.status.code(), Some(6), "{command} {value:?}: {stderr}");
            assert!(
                stderr.starts_with(&format!(
                    "weavon {command}: unknown --fail-on value '{value}'."
                )),
                "{command} {value:?}: {stderr}"
            );
            assert!(out.stdout.is_empty(), "{command} {value:?}");
        }
        let all = run(command, "error,warning,dropped,degraded,any");
        assert_eq!(all.status.code(), Some(1), "{command}");
    }
}

#[test]
fn alias_lint() {
    let work = Work::new("alias-lint");
    for format in ["human", "json", "sarif"] {
        let lint = work.run(&["lint", "--diagnostics", format, "both.md"]);
        let check = work.run(&[
            "check",
            "--checks",
            "lint",
            "--fail-on",
            "warning",
            "--diagnostics",
            format,
            "both.md",
        ]);
        assert_same(&lint, &check, format);
        assert_eq!(lint.status.code(), Some(1), "{format}");
    }
    assert!(text(&work.run(&["lint", "both.md"]).stdout).contains("W001"));
}

#[test]
fn alias_audit() {
    let work = Work::new("alias-audit");
    for format in ["human", "json", "sarif"] {
        let audit = work.run(&["audit", "both.md", "--to", "plain", "--format", format]);
        let check = work.run(&[
            "check",
            "--checks",
            "audit",
            "--fail-on",
            "dropped",
            "--to",
            "plain",
            "--format",
            format,
            "both.md",
        ]);
        assert_same(&audit, &check, format);
        assert_eq!(audit.status.code(), Some(1), "{format}");
    }
}

#[test]
fn lint_and_audit_give_the_diagnostics_then_the_loss_report() {
    let work = Work::new("both");
    let lint = text(
        &work
            .run(&["lint", "--diagnostics", "json", "both.md"])
            .stdout,
    );
    let audit = text(
        &work
            .run(&["audit", "--to", "plain", "--format", "json", "both.md"])
            .stdout,
    );
    let both = work.run(&[
        "check",
        "--checks",
        "audit,lint",
        "--to",
        "plain",
        "--format",
        "json",
        "both.md",
    ]);
    assert_eq!(text(&both.stdout), format!("{lint}{audit}"));
    let lines: Vec<&str> = lint.lines().chain(audit.lines()).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(codes(lines[0].as_bytes()), ["W001"]);
    let report: Value = serde_json::from_str(lines[1]).expect("the loss report");
    assert_eq!(report["summary"]["dropped"], 2);

    let lint = text(&work.run(&["lint", "both.md"]).stdout);
    let audit = text(&work.run(&["audit", "--to", "plain", "both.md"]).stdout);
    let both = work.run(&[
        "check",
        "--checks",
        "lint,audit",
        "--to",
        "plain",
        "both.md",
    ]);
    assert_eq!(text(&both.stdout), format!("{lint}\n{audit}"));
}

#[test]
fn fonts_is_the_default_check_of_a_document() {
    let work = Work::new("fonts");
    work.write("arabic.md", "---\nlang: ar\n---\n\nمرحبا بالعالم\n");
    let default = work.run(&["check", "--sandbox", "--format", "json", "arabic.md"]);
    let fonts = work.run(&[
        "check",
        "--checks",
        "fonts",
        "--sandbox",
        "--format",
        "json",
        "arabic.md",
    ]);
    assert_same(&default, &fonts, "fonts");
    assert_eq!(default.status.code(), Some(0));
    assert!(codes(&default.stdout).contains(&"W_PDF_GLYPH_MISSING".to_owned()));
}

#[test]
fn pdf_checks_a_pdf_file_or_the_pdf_of_a_document() {
    let work = Work::new("pdf");
    let made = work.run(&["both.md", "-o", "both.pdf", "--pdf-engine=embedded"]);
    assert!(made.status.success(), "{}", text(&made.stderr));
    let file = work.run(&["check", "--format", "json", "both.pdf"]);
    let named = work.run(&["check", "--checks", "pdf", "--format", "json", "both.pdf"]);
    assert_same(&file, &named, "pdf file");
    let findings = codes(&file.stdout);
    assert!(
        findings.contains(&"W_PDF_CHECK_PDFUA.HEADING_HIERARCHY".to_owned()),
        "{findings:?}"
    );
    let document = work.run(&["check", "--checks", "pdf", "--format", "json", "both.md"]);
    assert_eq!(codes(&document.stdout), findings);

    let html = work.run(&["check", "--checks", "pdf", "--to", "html", "both.md"]);
    assert_eq!(html.status.code(), Some(6));
    assert!(text(&html.stderr).contains("--checks pdf needs a PDF input or --to pdf."));
}

#[test]
fn injection_fails_closed_without_the_scanner() {
    let work = Work::new("injection");
    let out = work.run(&[
        "check",
        "--checks",
        "injection",
        "--format",
        "json",
        "both.md",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let diagnostics: Value = serde_json::from_slice(&out.stdout).expect("a JSON array");
    assert_eq!(
        diagnostics.as_array().map(Vec::len),
        Some(1),
        "{diagnostics}"
    );
    assert_eq!(diagnostics[0]["code"], "W_SHIELD_INCOMPLETE");
    assert_eq!(diagnostics[0]["severity"], "error");

    let never = work.run(&[
        "check",
        "--checks",
        "injection",
        "--fail-on",
        "never",
        "both.md",
    ]);
    assert_eq!(never.status.code(), Some(0));
    assert!(text(&never.stdout).contains("W_SHIELD_INCOMPLETE"));

    let missing = work.run(&["check", "--checks", "injection", "missing.md"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());
    assert!(text(&missing.stderr).contains("cannot read missing.md"));
}

#[test]
fn an_unknown_check_is_refused() {
    let work = Work::new("bad-checks");
    for value in ["bogus", "", "lint,", ",lint", "Lint", "lint,,audit", "all"] {
        let out = work.run(&["check", "--checks", value, "both.md"]);
        assert_eq!(out.status.code(), Some(6), "{value:?}");
        assert!(
            text(&out.stderr)
                .starts_with(&format!("weavon check: unknown --checks value '{value}'.")),
            "{value:?}"
        );
    }
}

#[test]
fn standard_input_feeds_one_reader() {
    let work = Work::new("stdin");
    let two = work.run_with_input(
        &["check", "-f", "markdown", "--checks", "lint,fonts"],
        SKIPPED_LEVEL_AND_RAW_HTML,
    );
    assert_eq!(two.status.code(), Some(6));
    assert!(text(&two.stderr).contains("read standard input more than one time"));

    let shared = work.run_with_input(
        &[
            "check",
            "-f",
            "markdown",
            "--checks",
            "fonts,audit",
            "--to",
            "plain",
        ],
        SKIPPED_LEVEL_AND_RAW_HTML,
    );
    assert_eq!(shared.status.code(), Some(0), "{}", text(&shared.stderr));
    assert!(text(&shared.stdout).contains("2 dropped"));

    let lint = work.run_with_input(
        &[
            "check", "-f", "markdown", "--checks", "lint", "--format", "json",
        ],
        SKIPPED_LEVEL_AND_RAW_HTML,
    );
    let diagnostics: Value = serde_json::from_slice(&lint.stdout).expect("a JSON array");
    assert_eq!(diagnostics[0]["code"], "W001");
    assert_eq!(diagnostics[0]["location"]["file"], "<stdin>");
}

#[test]
fn lint_under_the_sandbox_reads_no_other_file() {
    let work = Work::new("sandbox");
    work.write("weavon.yaml", "lint:\n  rules:\n    W001: off\n");
    work.write("image.md", "# A\n\n### B\n\n![](x.png)\n");
    let json = |sandbox: bool| {
        let mut args = vec!["check", "--checks", "lint", "--format", "json"];
        if sandbox {
            args.push("--sandbox");
        }
        args.push("image.md");
        codes(&work.run(&args).stdout)
    };
    assert_eq!(json(false), ["W002", "W006"]);
    assert_eq!(json(true), ["W001", "W002"]);
}

#[test]
fn alias_scan() {
    let work = Work::new("alias-scan");
    for args in [
        &["both.md"][..],
        &["--format", "json", "both.md"],
        &["--fail-on", "never", "both.md"],
        &["missing.md"],
        &["--bogus"],
        &["--help"],
    ] {
        let scan = work.run(&[&["scan"][..], args].concat());
        let check = work.run(&[&["check", "--checks", "injection"][..], args].concat());
        assert_same(&scan, &check, &format!("{args:?}"));
    }
    assert_same(
        &work.run(&["help", "scan"]),
        &work.run(&["help", "check"]),
        "help",
    );
    assert_eq!(work.code(&["scan", "both.md"]), 1);
}

#[test]
fn help_one_name() {
    let work = Work::new("help");
    let screens = [
        (&["--help"][..], "lint"),
        (&["help"], "lint"),
        (&["help", "--all"], "lint"),
        (&["--help-all"], "lint"),
        (&["completions", "bash"], "check"),
        (&["completions", "zsh"], "check"),
        (&["completions", "fish"], "check"),
        (&["completions", "powershell"], "check"),
    ];
    for (args, listed) in screens {
        let out = work.run(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let screen = text(&out.stdout);
        let words: Vec<&str> = screen.split(|c: char| !c.is_ascii_alphanumeric()).collect();
        assert!(words.contains(&listed), "{args:?}");
        assert!(!words.contains(&"scan"), "{args:?}: {screen}");
    }
}

#[test]
fn compat_mode_reads_scan_and_check_as_files() {
    let work = Work::new("compat");
    work.write("scan", "Hi\n");
    work.write("check", "Hi\n");
    let html = eol::native("<p>Hi</p>\n");
    for word in ["scan", "check"] {
        let out = work.run(&["--compat=pandoc", word]);
        assert_eq!(text(&out.stdout), html, "{word}");
        assert_eq!(out.status.code(), Some(0), "{word}");
        let out = work.command(&[word], "", |command| {
            command.env("WEAVON_COMPAT", "pandoc");
        });
        assert_eq!(text(&out.stdout), html, "{word}");
        #[cfg(unix)]
        {
            let out = work.command(&[word], "", |command| {
                use std::os::unix::process::CommandExt;
                command.arg0("pandoc");
            });
            assert_eq!(text(&out.stdout), html, "{word}");
        }
    }
    let option = work.run(&["--compat=pandoc", "check", "--fail-on", "error"]);
    assert!(option.stdout.is_empty());
    assert!(text(&option.stderr).starts_with("Unknown option --fail-on."));
}
