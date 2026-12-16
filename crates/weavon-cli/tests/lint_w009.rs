//! `weavon lint` with bibliographies (`W009`), cross-references in plain
//! text (`W008`), and the rule levels of `weavon.yaml`.

#![allow(
    clippy::expect_used,
    reason = "integration test failures stop on unexpected I/O or process errors"
)]

mod child_stdin;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

const BIB: &str = "@book{smith2020,\n  title = {A},\n  author = {Smith, Ann},\n  year = 2020\n}\n";

struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("weavon-lint-w009-{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("clean old work dir");
        }
        std::fs::create_dir_all(dir.join("project/.git")).expect("create work dir");
        Work(dir)
    }

    fn project(&self) -> PathBuf {
        self.0.join("project")
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.project().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dirs");
        }
        std::fs::write(&path, contents).expect("write fixture file");
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_with(args, &[], None)
    }

    fn run_with(&self, args: &[&str], env: &[(&str, &Path)], stdin: Option<&str>) -> Run {
        let mut child = Command::new(WEAVON)
            .args(args)
            .current_dir(self.project())
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.0.join("home"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("LOCALAPPDATA", self.0.join("state"))
            .envs(env.iter().copied())
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run weavon binary");
        if let (Some(text), Some(pipe)) = (stdin, child.stdin.take()) {
            child_stdin::write(pipe, text.as_bytes());
        }
        let output = child.wait_with_output().expect("wait for weavon");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: text(&output.stdout),
            stderr: text(&output.stderr),
        }
    }

    fn lint(&self, args: &[&str]) -> (i32, Vec<Finding>) {
        self.lint_with(args, &[], None)
    }

    fn lint_with(
        &self,
        args: &[&str],
        env: &[(&str, &Path)],
        stdin: Option<&str>,
    ) -> (i32, Vec<Finding>) {
        let mut all = vec!["lint", "--diagnostics=json"];
        all.extend_from_slice(args);
        let run = self.run_with(&all, env, stdin);
        let findings: Vec<Value> = serde_json::from_str(&run.stdout).expect(&run.stderr);
        let field =
            |finding: &Value, key: &str| finding[key].as_str().unwrap_or_default().to_owned();
        let findings = findings
            .iter()
            .map(|finding| Finding {
                code: field(finding, "code"),
                severity: field(finding, "severity"),
                message: field(finding, "message"),
            })
            .collect();
        (run.code, findings)
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

#[derive(Debug, PartialEq)]
struct Finding {
    code: String,
    severity: String,
    message: String,
}

fn messages<'a>(findings: &'a [Finding], code: &str) -> Vec<&'a str> {
    findings
        .iter()
        .filter(|finding| finding.code == code)
        .map(|finding| finding.message.as_str())
        .collect()
}

fn missing(key: &str) -> String {
    format!("the citation @{key} is not in the bibliography")
}

#[test]
fn lint_w009_checks_citations_against_the_bibliography_option() {
    let work = Work::new("option");
    work.write("refs.bib", BIB);
    work.write(
        "refs.json",
        r#"[{"id": "csl2021", "type": "book", "title": "C"}]"#,
    );
    work.write("doc.md", "See @smith2020, @csl2021 and @missing2021.\n");

    let (code, findings) = work.lint(&["--no-config", "doc.md"]);
    assert_eq!(
        (code, findings),
        (0, Vec::new()),
        "no bibliography, no W009"
    );

    let (code, findings) = work.lint(&[
        "--no-config",
        "--bibliography",
        "refs.bib",
        "--bibliography=refs.json",
        "doc.md",
    ]);
    assert_eq!(code, 1);
    assert_eq!(messages(&findings, "W009"), [missing("missing2021")]);
    assert_eq!(findings.len(), 1, "{findings:?}");
}

#[test]
fn lint_w009_reads_the_bibliography_and_the_references_of_the_front_matter() {
    let work = Work::new("front-matter");
    work.write("refs.bib", BIB);
    work.write(
        "docs/paper.md",
        "---\nbibliography: ../refs.bib\n---\n\nSee @smith2020 and @smiht2020.\n",
    );
    work.write(
        "inline.md",
        "---\nreferences:\n- id: doe2001\n  title: X\n---\n\nSee @doe2001 and @roe2002.\n",
    );

    let run = work.run(&["lint", "--no-config", "--diagnostics=json", "docs/paper.md"]);
    assert_eq!(run.code, 1, "{}", run.stderr);
    let findings: Vec<Value> = serde_json::from_str(&run.stdout).expect("JSON findings");
    assert_eq!(findings.len(), 1, "{}", run.stdout);
    assert_eq!(findings[0]["message"], missing("smiht2020").as_str());
    assert_eq!(findings[0]["suggestion"], "@smith2020");

    let (code, findings) = work.lint(&["--no-config", "inline.md"]);
    assert_eq!(code, 1);
    assert_eq!(messages(&findings, "W009"), [missing("roe2002")]);
    assert_eq!(findings.len(), 1, "{findings:?}");
}

#[test]
fn lint_w009_reads_the_bibliography_of_a_trusted_project_file() {
    let work = Work::new("project");
    work.write("refs.bib", BIB);
    work.write("weavon.yaml", "bibliography: refs.bib\n");
    work.write("doc.md", "See @smith2020 and @missing2021.\n");

    let untrusted = work.run(&["lint", "--diagnostics=json", "doc.md"]);
    assert_eq!((untrusted.code, untrusted.stdout.trim()), (0, "[]"));
    assert!(
        untrusted
            .stderr
            .contains("weavon.yaml: 'bibliography' needs trust and was skipped"),
        "{}",
        untrusted.stderr
    );

    let (code, findings) = work.lint(&["--config", "weavon.yaml", "doc.md"]);
    assert_eq!(
        (code, messages(&findings, "W009")),
        (1, vec![missing("missing2021").as_str()])
    );

    let trust = work.run(&["trust"]);
    assert_eq!(trust.code, 0, "{}", trust.stderr);
    let (code, findings) = work.lint(&["doc.md"]);
    assert_eq!(
        (code, messages(&findings, "W009")),
        (1, vec![missing("missing2021").as_str()])
    );

    let (code, findings) = work.lint(&["--no-config", "doc.md"]);
    assert_eq!((code, findings), (0, Vec::new()));
}

#[test]
fn lint_w009_reports_a_bibliography_that_cannot_be_read() {
    let work = Work::new("unreadable");
    work.write("refs.bib", BIB);
    work.write("broken.bib", "@book{smith2020, title = {unclosed\n");
    work.write("doc.md", "See @smith2020 and @missing2021.\n");
    work.write(
        "front.md",
        "---\nbibliography: nowhere.bib\n---\n\nSee @smith2020.\n",
    );

    for bibliography in ["nowhere.bib", "broken.bib"] {
        let (code, findings) = work.lint(&[
            "--no-config",
            "--fail-on=error",
            "--bibliography",
            "refs.bib",
            "--bibliography",
            bibliography,
            "doc.md",
        ]);
        assert_eq!(code, 1, "{findings:?}");
        let codes: Vec<(&str, &str)> = findings
            .iter()
            .map(|finding| (finding.code.as_str(), finding.severity.as_str()))
            .collect();
        assert_eq!(codes, [("E_BIBLIOGRAPHY", "error")], "{bibliography}");
        assert!(findings[0].message.contains(bibliography), "{findings:?}");
    }

    let run = work.run(&["lint", "--no-config", "--diagnostics=json", "front.md"]);
    let findings: Vec<Value> = serde_json::from_str(&run.stdout).expect("JSON findings");
    assert_eq!(run.code, 1);
    assert_eq!(findings.len(), 1, "{}", run.stdout);
    assert_eq!(findings[0]["code"], "E_BIBLIOGRAPHY");
    assert_eq!(findings[0]["location"]["file"], "front.md");

    let (code, findings) = work.lint(&[
        "--no-config",
        "--disable=W009",
        "--bibliography=nowhere.bib",
        "doc.md",
    ]);
    assert_eq!(
        (code, findings),
        (0, Vec::new()),
        "a rule that is off reads no file"
    );
}

fn codes(findings: &[Finding]) -> Vec<&str> {
    findings
        .iter()
        .map(|finding| finding.code.as_str())
        .collect()
}

#[test]
fn lint_w009_reads_a_front_matter_bibliography_only_in_the_project_folder() {
    let work = Work::new("confined");
    let secret = work.0.join("secret.yaml");
    let outside = work.0.join("outside.yaml");
    std::fs::write(&secret, "references: [SECRET-0123456789\n").expect("write secret");
    std::fs::write(&outside, "references:\n- id: outside2020\n  title: X\n").expect("write file");
    let front = |bibliography: &str| {
        format!("---\nbibliography: '{bibliography}'\n---\n\nSee @outside2020.\n")
    };
    work.write("relative.md", &front("../secret.yaml"));
    work.write("absolute.md", &front(&secret.to_string_lossy()));
    work.write("read.md", &front("../outside.yaml"));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&secret, work.project().join("link.yaml")).expect("symlink");
        work.write("link.md", &front("link.yaml"));
    }
    for doc in [
        "relative.md",
        "absolute.md",
        "read.md",
        #[cfg(unix)]
        "link.md",
    ] {
        let run = work.run(&["lint", "--no-config", "--diagnostics=json", doc]);
        assert!(!run.stdout.contains("SECRET"), "{doc}: {}", run.stdout);
        let (code, findings) = work.lint(&["--no-config", doc]);
        assert_eq!(
            (code, codes(&findings)),
            (1, vec!["E_BIBLIOGRAPHY"]),
            "{doc}"
        );
    }

    work.write("plain.md", "See @outside2020.\n");
    let option = format!("--bibliography={}", outside.to_string_lossy());
    let (code, findings) = work.lint(&["--no-config", &option, "plain.md"]);
    assert_eq!(
        (code, findings),
        (0, Vec::new()),
        "an option can name any file"
    );
}

#[cfg(unix)]
#[test]
fn lint_w009_reads_no_device_and_no_pipe_as_a_bibliography() {
    let work = Work::new("special");
    let pipe = work.project().join("pipe.bib");
    let made = Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("run mkfifo");
    assert!(made.success());
    let pipe = pipe.to_string_lossy().into_owned();
    work.write("plain.md", "See @smith2020.\n");
    for file in ["/dev/zero", pipe.as_str()] {
        let option = format!("--bibliography={file}");
        let (code, findings) = work.lint(&["--no-config", &option, "plain.md"]);
        assert_eq!(
            (code, codes(&findings)),
            (1, vec!["E_BIBLIOGRAPHY"]),
            "{file}"
        );
        assert!(
            findings[0].message.contains("not a regular file"),
            "{findings:?}"
        );

        work.write(
            "front.md",
            &format!("---\nbibliography: '{file}'\n---\n\nSee @smith2020.\n"),
        );
        let (code, findings) = work.lint(&["--no-config", "front.md"]);
        assert_eq!(
            (code, codes(&findings)),
            (1, vec!["E_BIBLIOGRAPHY"]),
            "{file}"
        );
    }
}

#[test]
fn lint_w009_skips_a_bibliography_without_a_file_and_references_without_an_entry() {
    let work = Work::new("empty");
    for front in [
        "references: null",
        "references: See appendix",
        "references: []",
        "references: [{}]",
        "references: [{name: Dr. Smith}]",
        "references: [{id: ''}]",
        "bibliography:",
        "bibliography: ''",
        "bibliography: ['', ' ']",
        "bibliography: false",
        "bibliography: [false]",
        "bibliography: {title: Works}",
        "bibliography: [[a.bib]]",
    ] {
        work.write("doc.md", &format!("---\n{front}\n---\n\nSee @smith2020.\n"));
        let (code, findings) = work.lint(&["--no-config", "doc.md"]);
        assert_eq!((code, findings), (0, Vec::new()), "{front}");
    }
}

fn private_document(folder: &Path) -> String {
    std::fs::create_dir_all(folder.join("notes")).expect("create notes folder");
    std::fs::write(
        folder.join("refs.yaml"),
        "references:\n- id: private2020\n  title: X\n",
    )
    .expect("write references");
    let doc = folder.join("notes/doc.md");
    std::fs::write(
        &doc,
        "---\nbibliography: ../refs.yaml\n---\n\nSee @private2020.\n",
    )
    .expect("write document");
    doc.to_string_lossy().into_owned()
}

#[test]
fn lint_w009_reads_a_front_matter_bibliography_only_in_the_project_of_its_document() {
    let work = Work::new("reach");
    work.write("weavon.yaml", "lint:\n  rules:\n    W001: warning\n");
    work.write("refs.yaml", "references:\n- id: private2020\n  title: X\n");
    work.write("a.md", "# A\n");
    let other = work.0.join("other");
    std::fs::create_dir_all(other.join(".git")).expect("create other project");
    std::fs::write(
        other.join("evil.md"),
        "---\nbibliography: ../project/refs.yaml\n---\n\nSee @private2020.\n",
    )
    .expect("write evil.md");
    let evil = other.join("evil.md").to_string_lossy().into_owned();
    let (code, findings) = work.lint(&["--config", "weavon.yaml", "a.md", &evil]);
    assert_eq!((code, codes(&findings)), (1, vec!["E_BIBLIOGRAPHY"]));

    let home = work.0.join("home");
    std::fs::create_dir_all(&home).expect("create home");
    std::fs::write(
        home.join("weavon.yaml"),
        "lint:\n  rules:\n    W001: warning\n",
    )
    .expect("write home project file");
    let doc = private_document(&home);
    let config = home.join("weavon.yaml").to_string_lossy().into_owned();
    let (code, findings) = work.lint(&["--config", &config, &doc]);
    assert_eq!(
        (code, codes(&findings)),
        (1, vec!["E_BIBLIOGRAPHY"]),
        "a project file in the home folder"
    );
}

#[test]
fn lint_w009_stops_the_project_search_before_home_and_the_temporary_folder() {
    let work = Work::new("stop");
    let tmp = work.0.join("tmp");
    let home = work.0.join("home");
    let empty = Path::new("");
    let cases: [(&Path, Vec<(&str, &Path)>); 2] = [
        (&tmp, vec![("TMPDIR", &tmp), ("TMP", &tmp), ("TEMP", &tmp)]),
        (&home, vec![("HOME", empty), ("USERPROFILE", &home)]),
    ];
    for (folder, env) in cases {
        std::fs::create_dir_all(folder.join(".git")).expect("create .git");
        let doc = private_document(folder);
        let (code, findings) = work.lint_with(&["--no-config", &doc], &env, None);
        assert_eq!(
            (code, codes(&findings)),
            (1, vec!["E_BIBLIOGRAPHY"]),
            "{}",
            folder.display()
        );
    }
}

#[test]
fn lint_w009_reads_no_front_matter_bibliography_from_standard_input() {
    let work = Work::new("stdin");
    work.write("refs.yaml", "references:\n- id: smith2020\n  title: X\n");
    let front = "---\nbibliography: refs.yaml\n---\n\nSee @smith2020.\n";
    let (code, findings) = work.lint_with(&["--no-config", "-"], &[], Some(front));
    assert_eq!((code, codes(&findings)), (1, vec!["E_BIBLIOGRAPHY"]));

    let text = "See @smith2020 and @missing2021.\n";
    let option = ["--no-config", "--bibliography=refs.yaml", "-"];
    let (code, findings) = work.lint_with(&option, &[], Some(text));
    assert_eq!(
        (code, messages(&findings, "W009")),
        (1, vec![missing("missing2021").as_str()])
    );

    let inline = "---\nreferences:\n- id: doe2001\n  title: X\n---\n\nSee @doe2001 and @roe2002.\n";
    let (code, findings) = work.lint_with(&["--no-config", "-"], &[], Some(inline));
    assert_eq!(
        (code, messages(&findings, "W009")),
        (1, vec![missing("roe2002").as_str()])
    );
}

#[test]
fn lint_w009_reads_no_network_path_from_the_front_matter() {
    let work = Work::new("network");
    work.write(
        "doc.md",
        "---\nbibliography: '//attacker/share/refs.bib'\n---\n\nSee @smith2020.\n",
    );
    let (code, findings) = work.lint(&["--no-config", "doc.md"]);
    assert_eq!((code, codes(&findings)), (1, vec!["E_BIBLIOGRAPHY"]));
    assert!(
        findings[0].message.contains("outside the project folder"),
        "{findings:?}"
    );
}

#[test]
fn lint_w009_prose_cross_references_without_a_target_give_w008() {
    let work = Work::new("prose");
    work.write(
        "doc.md",
        "# Results {#sec:results}\n\n![Plot](plot.png){#fig:plot}\n\nSee @fig:plot, @sec:results, @fig:missing and (@tbl:gone).\n\nMail user@example.com, a@fig:x, `@fig:code`, \\@fig:escaped or @smith2020.\n",
    );
    let expected = [
        "the cross-reference @fig:missing has no target",
        "the cross-reference @tbl:gone has no target",
    ];
    for from in ["markdown", "commonmark_x+attributes", "gfm+attributes"] {
        let (code, findings) =
            work.lint(&["--no-config", "--no-check-files", "-f", from, "doc.md"]);
        assert_eq!(code, 1, "{from}");
        assert_eq!(messages(&findings, "W008"), expected, "{from}");
        assert_eq!(findings.len(), 2, "{from}: {findings:?}");
    }
}

#[test]
fn lint_w009_rule_levels_of_the_project_file_change_findings_and_exit_codes() {
    let work = Work::new("levels");
    work.write("refs.bib", BIB);
    work.write(
        "weavon.yaml",
        "lint:\n  rules:\n    W009: error\n    w003: off\n",
    );
    work.write("doc.md", "See @missing2021 and [](#top).\n\n# Top {#top}\n");
    let bib = ["--bibliography", "refs.bib", "--fail-on=error", "doc.md"];
    let lint = |extra: &[&str]| {
        let mut args = extra.to_vec();
        args.extend_from_slice(&bib);
        work.lint(&args)
    };
    let pairs = |findings: Vec<Finding>| -> Vec<(String, String)> {
        findings
            .into_iter()
            .map(|finding| (finding.code, finding.severity))
            .collect()
    };
    let error = ("W009".to_owned(), "error".to_owned());
    let warning = |code: &str| (code.to_owned(), "warning".to_owned());

    let (code, findings) = lint(&[]);
    assert_eq!((code, pairs(findings)), (1, vec![error.clone()]));

    let (code, findings) = lint(&["--disable", "W009"]);
    assert_eq!((code, pairs(findings)), (0, Vec::new()));

    let (code, findings) = lint(&["--no-config"]);
    assert_eq!(
        (code, pairs(findings)),
        (0, vec![warning("W009"), warning("W003")])
    );

    work.write(
        "weavon.yaml",
        "lint:\n  rules:\n    W009: warning\n    W003: error\n",
    );
    let (code, findings) = lint(&[]);
    assert_eq!(
        (code, pairs(findings)),
        (
            1,
            vec![warning("W009"), ("W003".to_owned(), "error".to_owned())]
        )
    );

    work.write("weavon.yaml", "lint:\n  rules:\n    W009: loud\n");
    let run = work.run(&["lint", "doc.md"]);
    assert_ne!(run.code, 0);
    assert!(
        run.stderr
            .contains("`lint.rules.W009` must be off, warning or error"),
        "{}",
        run.stderr
    );
}

#[test]
fn lint_w009_help_names_the_bibliography_option_and_the_rule_levels() {
    let help = Work::new("help").run(&["lint", "--help"]);
    assert_eq!(help.code, 0);
    assert!(
        help.stdout.contains("--bibliography FILE"),
        "{}",
        help.stdout
    );
    assert!(help.stdout.contains("lint.rules"), "{}", help.stdout);
}
