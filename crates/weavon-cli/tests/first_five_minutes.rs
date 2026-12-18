//! End-to-end tests for the first-five-minutes onboarding path (README Quick
//! Start, CLI error hints, `weavon build --clean`, `weavon.yaml` trust
//! warnings, PDF standard spellings, and doc consistency).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a failed step stops the test with a panic"
)]

mod child_stdin;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
mod tool_path;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weavon-first-5-min-{name}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, text).expect("write fixture");
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_with(args, None, |_| {})
    }

    fn run_stdin(&self, args: &[&str], stdin: &str) -> Run {
        self.run_with(args, Some(stdin), |_| {})
    }

    fn run_with(&self, args: &[&str], stdin: Option<&str>, edit: impl FnOnce(&mut Command)) -> Run {
        let mut cmd = Command::new(WEAVON);
        cmd.current_dir(&self.0)
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("WEAVON_COMPAT")
            .env("XDG_STATE_HOME", self.0.join(".state"))
            .env("LOCALAPPDATA", self.0.join(".state"));
        edit(&mut cmd);
        let mut child = cmd.spawn().expect("spawn weavon");
        if let Some(input) = stdin {
            child_stdin::write(child.stdin.take().unwrap(), input.as_bytes());
        }
        let output = child.wait_with_output().expect("wait for weavon");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Extracts `weavon ...` commands from the first fenced `sh` code block after
/// `marker` in `readme`.
fn extract_sh_commands(readme: &str, marker: &str) -> Vec<Vec<String>> {
    let section = if marker.is_empty() {
        readme
    } else {
        let pos = readme
            .find(marker)
            .unwrap_or_else(|| panic!("README missing marker: {marker}"));
        &readme[pos..]
    };
    let start = section.find("```sh\n").expect("missing ```sh block") + "```sh\n".len();
    let end = section[start..]
        .find("\n```")
        .expect("unterminated ```sh block")
        + start;
    section[start..end]
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut parts = line
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert_eq!(
                parts.first().map(String::as_str),
                Some("weavon"),
                "expected weavon command, got: {line}"
            );
            parts.remove(0);
            parts
        })
        .collect()
}

#[test]
fn readme_quick_start_sequence_succeeds_in_empty_folder() {
    let readme = fs::read_to_string(repo_root().join("README.md")).unwrap();
    let hero_cmds = extract_sh_commands(&readme, "");
    assert_eq!(
        hero_cmds,
        vec![
            vec!["notes.md", "-s", "-o", "notes.html"],
            vec!["notes.md", "-o", "notes.docx"],
            vec!["notes.md", "-o", "notes.pdf"],
        ]
    );
    let qs_cmds = extract_sh_commands(&readme, "## Quick start");
    assert!(
        qs_cmds
            .iter()
            .any(|c| c == &["notes.md", "-s", "-o", "notes.html"]),
        "Quick start must use -s for standalone HTML: {qs_cmds:?}"
    );

    let work = Work::new("readme-quickstart");
    work.write("notes.md", "# Hello\n\nSome *text* with UTF-8: café.\n");

    // 1. Run every hero Quick Start command from README.md.
    for cmd in &hero_cmds {
        let refs: Vec<&str> = cmd.iter().map(String::as_str).collect();
        let res = work.run(&refs);
        assert_eq!(res.code, 0, "command {:?} failed: {}", cmd, res.stderr);
    }
    let html = fs::read_to_string(work.0.join("notes.html")).unwrap();
    assert!(
        html.contains("<!DOCTYPE html>"),
        "HTML must be standalone: {html}"
    );
    assert!(
        html.contains("charset=\"utf-8\""),
        "HTML must declare UTF-8: {html}"
    );
    assert!(
        fs::read(work.0.join("notes.docx"))
            .unwrap()
            .starts_with(b"PK\x03\x04")
    );
    assert!(
        fs::read(work.0.join("notes.pdf"))
            .unwrap()
            .starts_with(b"%PDF-")
    );

    // 2. Run `weavon init` and then its suggested next step `weavon build .` in the same folder.
    let init = work.run(&["init"]);
    assert_eq!(init.code, 0, "weavon init failed: {}", init.stderr);
    assert!(init.stdout.contains("weavon build ."), "{}", init.stdout);
    assert!(work.0.join("weavon.yaml").is_file());

    let build_dot = work.run(&["build", "."]);
    assert_eq!(
        build_dot.code, 0,
        "weavon build . after Quick Start + init must succeed: {}",
        build_dot.stderr
    );
    let built_html = fs::read_to_string(work.0.join("dist/notes.html")).unwrap();
    assert!(built_html.contains("<em>text</em>"), "{built_html}");

    // 3. Also run the remaining `## Quick start` commands (`build docs/` and `diff`).
    work.write("docs/intro.md", "# Intro\n\nWelcome.\n");
    let build_docs = work.run(&[
        "build",
        "docs/",
        "--output-dir",
        "site/",
        "--profile",
        "web",
    ]);
    assert_eq!(build_docs.code, 0, "{}", build_docs.stderr);
    assert!(work.0.join("site/intro.html").is_file());

    work.write("v1.md", "# Contract\n\nTerm A.\n");
    work.write("v2.md", "# Contract\n\nTerm B.\n");
    assert_eq!(work.run(&["v1.md", "-o", "contract-v1.docx"]).code, 0);
    assert_eq!(work.run(&["v2.md", "-o", "contract-v2.docx"]).code, 0);
    let diff = work.run(&[
        "diff",
        "contract-v1.docx",
        "contract-v2.docx",
        "-o",
        "redline.docx",
    ]);
    assert_eq!(diff.code, 0, "{}", diff.stderr);
    assert!(
        fs::read(work.0.join("redline.docx"))
            .unwrap()
            .starts_with(b"PK\x03\x04")
    );

    // 4. A real batch collision between two sources fails with exit 6 and names real CLI options.
    work.write("collide/notes.md", "# Markdown\n");
    work.write("collide/notes.rst", "RST\n===\n");
    let collide = work.run(&["build", "collide", "--output-dir", "collide-out"]);
    assert_eq!(collide.code, 6, "{}", collide.stderr);
    assert!(
        collide.stderr.contains("colliding outputs"),
        "{}",
        collide.stderr
    );
    assert!(
        !collide.stderr.contains("output-file"),
        "batch collision must not name nonexistent output-file: {}",
        collide.stderr
    );
    assert!(
        collide.stderr.contains("weavon build '*.md'"),
        "{}",
        collide.stderr
    );
}

#[cfg(unix)]
#[test]
fn readme_pandoc_setup_saves_an_old_pandoc_and_undo_puts_it_back() {
    use std::os::unix::fs::PermissionsExt as _;

    let readme = fs::read_to_string(repo_root().join("README.md")).unwrap();
    let section = "### Use Weavon as `pandoc`";
    assert_eq!(
        extract_sh_commands(&readme, section),
        vec![vec!["setup", "pandoc"]]
    );
    let prose = &readme[readme.find(section).unwrap()..];
    for name in ["`pandoc.weavon-saved`", "`weavon setup pandoc --undo`"] {
        assert!(prose.contains(name), "the README section must name {name}");
    }

    let work = Work::new("readme-pandoc-setup");
    let bin = work.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(WEAVON, bin.join("weavon")).unwrap();
    let old = tool_path::sh_script("echo old pandoc\n").into_bytes();
    fs::write(bin.join("pandoc"), &old).unwrap();
    fs::set_permissions(bin.join("pandoc"), fs::Permissions::from_mode(0o755)).unwrap();
    let run = |program: &str, args: &[&str]| {
        let output = Command::new(bin.join(program))
            .args(args)
            .current_dir(&work.0)
            .env("PATH", &bin)
            .env("HOME", work.0.join("home"))
            .env_remove("WEAVON_COMPAT")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{program} {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };

    run("weavon", &["setup", "pandoc"]);
    assert_eq!(fs::read(bin.join("pandoc.weavon-saved")).unwrap(), old);
    assert_eq!(
        fs::read_link(bin.join("pandoc")).unwrap(),
        Path::new("weavon")
    );
    assert!(run("pandoc", &["--version"]).starts_with("pandoc 3.14\nWeavon "));

    run("weavon", &["setup", "pandoc", "--undo"]);
    assert_eq!(fs::read(bin.join("pandoc")).unwrap(), old);
    assert!(!bin.join("pandoc.weavon-saved").exists());
    assert_eq!(run("pandoc", &["--version"]), "old pandoc\n");
}

#[test]
fn build_clean_matches_v030_across_six_commands_and_warns_deprecated() {
    let work = Work::new("build-clean-v030");
    let dirty_html = "<div class=\"wrapper\"><span class=\"badge\" id=\"x\">Hello</span> <p data-foo=\"bar\">World</p></div>\n";
    let dirty_md = "# Title {#myid .myclass}\n\n[Hello]{.badge} *world*\n";
    work.write("html-docs/page.html", dirty_html);
    work.write("md-docs/page.md", dirty_md);
    work.write("book/ch1.md", "# Chapter One\n\nBody.\n");
    work.write(
        "book/weavon.yaml",
        "chapters: [ch1.md]\noutput-dir: dist\ntargets: [html]\n",
    );

    // 1. Book mode: `--clean` deletes and rebuilds outputs (v0.3.0 parity) with deprecation warning.
    let book_init = work.run_with(
        &["build", "--config", "weavon.yaml", "--no-cache"],
        None,
        |cmd| {
            cmd.current_dir(work.0.join("book"));
        },
    );
    assert_eq!(book_init.code, 0, "{}", book_init.stderr);
    let book_clean = work.run_with(
        &["build", "--config", "weavon.yaml", "--clean", "--no-cache"],
        None,
        |cmd| {
            cmd.current_dir(work.0.join("book"));
        },
    );
    assert_eq!(book_clean.code, 0, "{}", book_clean.stderr);
    assert!(
        book_clean.stderr.contains("deprecated")
            && book_clean.stderr.contains("--clean-output")
            && book_clean.stderr.contains("--clean-markup"),
        "{}",
        book_clean.stderr
    );
    assert!(
        fs::read_to_string(work.0.join("book/dist/index.html"))
            .unwrap()
            .contains("Chapter One")
    );

    // 2. Batch HTML -> Markdown with `--clean` cleans markup (v0.3.0 parity) and warns.
    let batch_md = work.run(&[
        "build",
        "html-docs",
        "--output-dir",
        "out-md",
        "-t",
        "markdown",
        "--clean",
        "--no-cache",
    ]);
    assert_eq!(batch_md.code, 0, "{}", batch_md.stderr);
    assert_eq!(
        fs::read_to_string(work.0.join("out-md/page.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "Hello\n\nWorld\n"
    );
    assert!(
        batch_md.stderr.contains("deprecated") && batch_md.stderr.contains("--clean-markup"),
        "{}",
        batch_md.stderr
    );

    // 3. Batch Markdown -> HTML with `--clean` cleans markup (v0.3.0 parity) and warns.
    let batch_html = work.run(&[
        "build",
        "md-docs",
        "--output-dir",
        "out-html",
        "-t",
        "html",
        "--clean",
        "--no-cache",
    ]);
    assert_eq!(batch_html.code, 0, "{}", batch_html.stderr);
    assert_eq!(
        fs::read_to_string(work.0.join("out-html/page.html"))
            .unwrap()
            .replace("\r\n", "\n"),
        "<h1>Title</h1>\n<p>Hello <em>world</em></p>\n"
    );
    assert!(
        batch_html.stderr.contains("deprecated") && batch_html.stderr.contains("--clean-markup"),
        "{}",
        batch_html.stderr
    );

    // 4. Batch `-t llm-markdown --clean` cleans markup (v0.3.0 parity) and warns.
    let batch_llm = work.run(&[
        "build",
        "html-docs",
        "--output-dir",
        "out-llm",
        "-t",
        "llm-markdown",
        "--clean",
        "--no-cache",
    ]);
    assert_eq!(batch_llm.code, 0, "{}", batch_llm.stderr);
    assert_eq!(
        fs::read_to_string(work.0.join("out-llm/page.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "Hello\n\nWorld\n"
    );
    assert!(
        batch_llm.stderr.contains("deprecated"),
        "{}",
        batch_llm.stderr
    );

    // 5. Batch `--main-content --clean` cleans markup (v0.3.0 parity) and warns.
    let batch_mc = work.run(&[
        "build",
        "html-docs",
        "--output-dir",
        "out-mc",
        "-t",
        "gfm",
        "--main-content",
        "--clean",
        "--no-cache",
    ]);
    assert_eq!(batch_mc.code, 0, "{}", batch_mc.stderr);
    assert_eq!(
        fs::read_to_string(work.0.join("out-mc/page.md"))
            .unwrap()
            .replace("\r\n", "\n"),
        "Hello\n\nWorld\n"
    );
    assert!(
        batch_mc.stderr.contains("deprecated"),
        "{}",
        batch_mc.stderr
    );

    // 6. `--clean-markup` and `--clean-output` work with no deprecation warning.
    let clean_markup = work.run(&[
        "build",
        "md-docs",
        "--output-dir",
        "out-cm",
        "-t",
        "html",
        "--clean-markup",
        "--no-cache",
    ]);
    assert_eq!(clean_markup.code, 0, "{}", clean_markup.stderr);
    assert_eq!(
        fs::read_to_string(work.0.join("out-cm/page.html"))
            .unwrap()
            .replace("\r\n", "\n"),
        "<h1>Title</h1>\n<p>Hello <em>world</em></p>\n"
    );
    assert!(
        !clean_markup.stderr.contains("deprecated"),
        "{}",
        clean_markup.stderr
    );

    let clean_output = work.run(&[
        "build",
        "md-docs",
        "--output-dir",
        "out-cm",
        "-t",
        "html",
        "--clean-output",
        "--no-cache",
    ]);
    assert_eq!(clean_output.code, 0, "{}", clean_output.stderr);
    assert!(
        !clean_output.stderr.contains("deprecated"),
        "{}",
        clean_output.stderr
    );
}

#[test]
fn build_protects_handwritten_files_across_all_output_dir_shapes() {
    let work = Work::new("protect-handwritten");
    let authored = "<html><body><h1>Hand-Written Page</h1></body></html>\n";

    // 1. --output-dir equal to input folder (`.`)
    work.write("same/page.md", "# From MD\n");
    work.write("same/page.html", authored);
    for extra in [&[][..], &["--clean-output"][..]] {
        let mut args = vec!["build", "same", "--output-dir", "same", "--no-cache"];
        args.extend_from_slice(extra);
        let res = work.run(&args);
        assert_eq!(res.code, 6, "same dir {extra:?}: {}", res.stderr);
        assert_eq!(
            fs::read_to_string(work.0.join("same/page.html")).unwrap(),
            authored
        );
    }

    // 2. --output-dir is the parent of input folder (`docs` -> `.`)
    work.write("parent/docs/page.md", "# From MD\n");
    work.write("parent/page.html", authored);
    for extra in [&[][..], &["--clean-output"][..]] {
        let mut args = vec!["build", "docs", "--output-dir", ".", "--no-cache"];
        args.extend_from_slice(extra);
        let res = work.run_with(&args, None, |cmd| {
            cmd.current_dir(work.0.join("parent"));
        });
        assert_eq!(res.code, 6, "parent dir {extra:?}: {}", res.stderr);
        assert!(res.stderr.contains("--force"), "{}", res.stderr);
        assert_eq!(
            fs::read_to_string(work.0.join("parent/page.html")).unwrap(),
            authored
        );
    }
    // With --force, overwrite succeeds and records manifest so subsequent builds work without --force.
    let forced = work.run_with(
        &[
            "build",
            "docs",
            "--output-dir",
            ".",
            "--force",
            "--no-cache",
        ],
        None,
        |cmd| {
            cmd.current_dir(work.0.join("parent"));
        },
    );
    assert_eq!(forced.code, 0, "{}", forced.stderr);
    assert!(
        fs::read_to_string(work.0.join("parent/page.html"))
            .unwrap()
            .contains("From MD")
    );
    let rebuild = work.run_with(
        &[
            "build",
            "docs",
            "--output-dir",
            ".",
            "--clean-output",
            "--no-cache",
        ],
        None,
        |cmd| {
            cmd.current_dir(work.0.join("parent"));
        },
    );
    assert_eq!(
        rebuild.code, 0,
        "tracked rebuild failed: {}",
        rebuild.stderr
    );

    // 3. --output-dir is a child of input folder (`docs` -> `docs/sub`)
    work.write("child/docs/page.md", "# From MD\n");
    work.write("child/docs/sub/page.html", authored);
    for extra in [&[][..], &["--clean-output"][..]] {
        let mut args = vec!["build", "docs", "--output-dir", "docs/sub", "--no-cache"];
        args.extend_from_slice(extra);
        let res = work.run_with(&args, None, |cmd| {
            cmd.current_dir(work.0.join("child"));
        });
        assert_eq!(res.code, 6, "child dir {extra:?}: {}", res.stderr);
        assert_eq!(
            fs::read_to_string(work.0.join("child/docs/sub/page.html")).unwrap(),
            authored
        );
    }

    // 4. --output-dir through a symlink
    #[cfg(unix)]
    {
        work.write("sym/docs/page.md", "# From MD\n");
        work.write("sym/real-out/page.html", authored);
        std::os::unix::fs::symlink(work.0.join("sym/real-out"), work.0.join("sym/out-link"))
            .unwrap();
        for extra in [&[][..], &["--clean-output"][..]] {
            let mut args = vec!["build", "docs", "--output-dir", "out-link", "--no-cache"];
            args.extend_from_slice(extra);
            let res = work.run_with(&args, None, |cmd| {
                cmd.current_dir(work.0.join("sym"));
            });
            assert_eq!(res.code, 6, "symlink dir {extra:?}: {}", res.stderr);
            assert_eq!(
                fs::read_to_string(work.0.join("sym/real-out/page.html")).unwrap(),
                authored
            );
        }
    }

    // 5. --output-dir with a relative path (`../out`)
    work.write("rel/src/docs/page.md", "# From MD\n");
    work.write("rel/out/page.html", authored);
    for extra in [&[][..], &["--clean-output"][..]] {
        let mut args = vec!["build", "docs", "--output-dir", "../out", "--no-cache"];
        args.extend_from_slice(extra);
        let res = work.run_with(&args, None, |cmd| {
            cmd.current_dir(work.0.join("rel/src"));
        });
        assert_eq!(res.code, 6, "relative dir {extra:?}: {}", res.stderr);
        assert_eq!(
            fs::read_to_string(work.0.join("rel/out/page.html")).unwrap(),
            authored
        );
    }
}

#[test]
fn build_reports_skipped_rendered_siblings_for_spaces_unicode_uppercase_and_subfolders() {
    let work = Work::new("skip-notice");
    work.write("src/my notes.md", "# Spaced\n");
    work.write("src/my notes.html", "<h1>Hand Spaced</h1>\n");
    work.write("src/café.md", "# Cafe\n");
    work.write("src/café.html", "<h1>Hand Cafe</h1>\n");
    work.write("src/notes.md", "# Upper\n");
    work.write("src/NOTES.HTML", "<h1>Hand Upper</h1>\n");
    work.write("src/sub/deep.md", "# Deep\n");
    work.write("src/sub/deep.html", "<h1>Hand Deep</h1>\n");

    let res = work.run(&["build", "src", "--output-dir", "out", "--no-cache"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    let stderr = weavon::shared::nfc(&res.stderr);
    for expected in [
        "src/my notes.html",
        "src/café.html",
        "src/NOTES.HTML",
        "src/sub/deep.html",
    ] {
        assert!(
            stderr.contains(&format!("skipped '{expected}'"))
                && stderr.contains("writes to the same output")
                && stderr.contains("explicit input"),
            "missing skip notice for {expected} in stderr:\n{stderr}",
        );
    }
    assert!(work.0.join("out/my notes.html").is_file());
    assert!(work.0.join("out/café.html").is_file());
    assert!(work.0.join("out/notes.html").is_file());
    assert!(work.0.join("out/sub/deep.html").is_file());

    // Passing a skipped file explicitly converts it cleanly.
    let explicit = work.run(&[
        "build",
        "src/my notes.html",
        "--output-dir",
        "explicit-out",
        "-t",
        "markdown",
        "--no-cache",
    ]);
    assert_eq!(explicit.code, 0, "{}", explicit.stderr);
    assert!(
        fs::read_to_string(work.0.join("explicit-out/my notes.md"))
            .unwrap()
            .contains("Hand Spaced")
    );
}

#[test]
fn build_matches_file_names_that_differ_only_in_unicode_normal_form() {
    const NFC: &str = "caf\u{e9}";
    const NFD: &str = "cafe\u{301}";
    let work = Work::new("normal-form");

    work.write(&format!("glob/{NFD}.md"), "# Cafe\n");
    let res = work.run(&[
        "build",
        &format!("glob/{NFC}*.md"),
        "--output-dir",
        "glob-out",
        "--no-cache",
    ]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(res.stderr.contains("Converted 1/1"), "{}", res.stderr);

    work.write(&format!("pair/{NFD}.md"), "# Cafe\n");
    work.write(&format!("pair/{NFC}.html"), "<h1>Hand Cafe</h1>\n");
    let res = work.run(&["build", "pair", "--output-dir", "pair-out", "--no-cache"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(
        weavon::shared::nfc(&res.stderr).contains(&format!("skipped 'pair/{NFC}.html'")),
        "{}",
        res.stderr
    );

    work.write(
        "book/weavon.yaml",
        &format!("title: T\nchapters:\n  - one.md\n  - {NFD}.md\ntargets:\n  html: {{}}\n"),
    );
    work.write("book/one.md", &format!("# One\n\nSee [cafe]({NFC}.md).\n"));
    work.write(&format!("book/{NFD}.md"), "# Cafe Chapter\n");
    let res = work.run_with(&["build", "--no-cache"], None, |cmd| {
        cmd.current_dir(work.0.join("book"));
    });
    assert_eq!(res.code, 0, "{}", res.stderr);
    let html = read(&work, "book/dist/index.html");
    assert!(html.contains("href=\"#cafe-chapter\""), "{html}");
}

#[test]
fn version_formats_and_options_hints_preserve_compat_parity() {
    let work = Work::new("cli-ux");

    // SN-032: `weavon version` prints version when no file named `version` exists.
    let ver = work.run(&["version"]);
    assert_eq!(ver.code, 0, "{}", ver.stderr);
    assert!(ver.stdout.starts_with("weavon "), "{}", ver.stdout);

    // Compat mode keeps Pandoc's file-read error for `version`.
    let compat_ver = work.run(&["--compat=pandoc", "version"]);
    assert_eq!(compat_ver.code, 1);
    assert!(
        compat_ver
            .stderr
            .contains("version: withBinaryFile: does not exist"),
        "{}",
        compat_ver.stderr
    );

    // When a file named `version` exists, native mode converts it.
    work.write("version", "# File Content\n");
    let ver_file = work.run(&["version"]);
    assert_eq!(ver_file.code, 0, "{}", ver_file.stderr);
    assert!(
        ver_file.stdout.contains("File Content"),
        "{}",
        ver_file.stdout
    );

    // SN-033: unknown formats name --list-input-formats / --list-output-formats.
    let bad_in = work.run_stdin(&["--from=bogus"], "# hi\n");
    assert_eq!(bad_in.code, 21);
    assert_eq!(
        bad_in.stderr,
        "Unknown input format 'bogus'\nRun 'weavon --list-input-formats' to see supported formats.\n"
    );
    let near_in = work.run_stdin(&["--from=obsidain"], "# hi\n");
    assert_eq!(near_in.code, 21);
    assert_eq!(
        near_in.stderr,
        "Unknown input format 'obsidain'\nDid you mean 'obsidian'? Run 'weavon --list-input-formats' to see supported formats.\n"
    );
    let bad_out = work.run_stdin(&["--to=bogus"], "# hi\n");
    assert_eq!(bad_out.code, 22);
    assert_eq!(
        bad_out.stderr,
        "Unknown output format 'bogus'\nRun 'weavon --list-output-formats' to see supported formats.\n"
    );

    // Compat mode omits native format hints.
    let compat_in = work.run_stdin(&["--compat=pandoc", "--from=bogus"], "# hi\n");
    assert_eq!(compat_in.code, 21);
    assert_eq!(compat_in.stderr, "Unknown input format 'bogus'\n");
    let compat_out = work.run_stdin(&["--compat=pandoc", "--to=bogus"], "# hi\n");
    assert_eq!(compat_out.code, 22);
    assert_eq!(compat_out.stderr, "Unknown output format 'bogus'\n");

    // SN-034 & SN-035: unknown option points to --help-all / help convert; compat stays Pandoc.
    let bad_opt = work.run(&["--unknown-flag"]);
    assert_eq!(bad_opt.code, 6);
    assert_eq!(
        bad_opt.stderr,
        "Unknown option --unknown-flag.\nTry weavon --help-all or weavon help convert for more information.\n"
    );
    let compat_opt = work.run(&["--compat=pandoc", "--clean"]);
    assert_eq!(compat_opt.code, 6);
    assert_eq!(
        compat_opt.stderr,
        "Unknown option --clean.\nTry pandoc --help for more information.\n"
    );
    let help = work.run(&["--help"]);
    assert_eq!(help.code, 0);
    assert!(
        help.stdout.contains("--compat=pandoc") && help.stdout.contains("turns off native options"),
        "{}",
        help.stdout
    );
}

#[test]
fn input_for_a_program_that_exits_first_is_not_an_error() {
    let mut child = Command::new(WEAVON)
        .arg("--from=bogus")
        .env_remove("WEAVON_COMPAT")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn weavon");
    let stdin = child.stdin.take().expect("stdin is piped");
    assert_eq!(child.wait().expect("wait for weavon").code(), Some(21));
    child_stdin::write(stdin, b"# hi\n".as_slice());
}

#[test]
fn config_filters_warning_pdf_standards_and_doc_consistency() {
    let work = Work::new("config-and-docs");

    // SN-027: `filters:` with `.lua` warns `'filters'`, not `'lua-filters'`.
    work.write("a.md", "# Hi\n");
    work.write("weavon.yaml", "filters:\n  - myfilter.lua\n");
    let run = work.run(&["a.md", "-o", "a.html"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("weavon.yaml: 'filters' needs trust and was skipped"),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains("'lua-filters'"), "{}", run.stderr);

    // SN-024: help uses pdfa-2u/pdfa-2b/pdfua-1 and old aliases still work.
    let help_all = work.run(&["--help-all"]);
    assert_eq!(help_all.code, 0);
    assert!(
        help_all.stdout.contains("none|pdfa-2b|pdfa-2u|pdfua-1"),
        "{}",
        help_all.stdout
    );
    assert!(
        help_all.stdout.contains("pdfa-2u|pdfa-2b|pdfua-1|all"),
        "{}",
        help_all.stdout
    );
    let old_alias = work.run(&[
        "a.md",
        "--pdf-standard=a-2u",
        "--pdf-check=a-2u",
        "-o",
        "a.pdf",
    ]);
    assert_eq!(old_alias.code, 0, "{}", old_alias.stderr);
    let new_canon = work.run(&[
        "a.md",
        "--pdf-standard=pdfa-2u",
        "--pdf-check=pdfa-2u",
        "-o",
        "b.pdf",
    ]);
    assert_eq!(new_canon.code, 0, "{}", new_canon.stderr);

    // SN-020, SN-026, SN-014: CLI output and docs use `--compat=pandoc`, unified Docker command,
    // and short PowerShell command.
    let doctor = work.run(&["doctor"]);
    assert_eq!(doctor.code, 0);
    assert!(
        doctor.stdout.contains("--compat=pandoc"),
        "{}",
        doctor.stdout
    );
    assert!(
        !doctor.stdout.contains("--compat=pandoc-3.14"),
        "{}",
        doctor.stdout
    );

    let root = repo_root();
    let expected_docker = r#"docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" ghcr.io/weavon/weavon notes.md -o notes.pdf"#;
    for rel in ["README.md", "docs/INTEGRATIONS.md", "site/install.html"] {
        let content = fs::read_to_string(root.join(rel)).unwrap();
        assert!(
            content.contains(expected_docker),
            "{rel} must contain unified Docker command"
        );
        assert!(
            !content.contains("scriptblock"),
            "{rel} must not contain old PowerShell scriptblock command"
        );
    }
}

#[test]
fn subcommand_and_version_words_ignore_same_named_directories() {
    let work = Work::new("subcommand-dirs");
    let words = [
        "version",
        "help",
        "convert",
        "server",
        "init",
        "build",
        "watch",
        "chunk",
        "diff",
        "lint",
        "fmt",
        "inspect",
        "doctor",
        "setup",
        "completions",
        "mcp",
        "lsp",
        "preview",
        "extract",
        "redact",
        "git-setup",
        "merge",
        "audit",
    ];
    for word in words {
        fs::create_dir_all(work.0.join(word)).unwrap();
    }

    // `weavon version` with a directory named `version` prints version, not a directory read error.
    let ver = work.run(&["version"]);
    assert_eq!(ver.code, 0, "stderr: {}", ver.stderr);
    assert!(ver.stdout.starts_with("weavon "), "{}", ver.stdout);
    assert!(!ver.stderr.contains("is a directory"), "{}", ver.stderr);

    // `weavon help` with a directory named `help` prints help.
    let help = work.run(&["help"]);
    assert_eq!(help.code, 0, "stderr: {}", help.stderr);
    let usage = if cfg!(windows) {
        "Usage:\r\n  weavon"
    } else {
        "Usage:\n  weavon"
    };
    assert!(help.stdout.contains(usage), "{}", help.stdout);

    // Every other subcommand word with a directory of the same name still dispatches cleanly.
    for word in &words[2..] {
        let res = work.run(&[word, "--help"]);
        assert_eq!(res.code, 0, "weavon {word} --help failed: {}", res.stderr);
        assert!(
            !res.stderr.contains("is a directory"),
            "weavon {word} --help stderr: {}",
            res.stderr
        );
    }

    // `weavon help <word>` succeeds for every word that `weavon <word>` accepts, including `version`.
    for word in words {
        let res = work.run(&["help", word]);
        assert_eq!(res.code, 0, "weavon help {word} failed: {}", res.stderr);
        assert!(
            !res.stdout.trim().is_empty(),
            "weavon help {word} printed empty stdout"
        );
    }
    let help_ver = work.run(&["help", "version"]);
    assert!(
        help_ver.stdout.contains("Usage: weavon version"),
        "{}",
        help_ver.stdout
    );
}

#[test]
fn unknown_compat_value_lists_pandoc_and_native_first() {
    let work = Work::new("unknown-compat");
    let res = work.run(&["--compat=bogus"]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(
        res.stderr
            .contains("The values are pandoc, native, weavon, pandoc-3.14 and pandoc-3.13."),
        "{}",
        res.stderr
    );
}

#[test]
fn build_adopts_legacy_v030_output_folders_once_and_protects_handwritten_files() {
    let work = Work::new("v030-upgrade");
    work.write("docs/page.md", "# Updated\n");

    // Simulate a v0.3.0 output folder: `.weavon-output` exists, `.weavon-generated` does not.
    work.write("site/.weavon-output", "weavon-output\n");
    work.write("site/page.html", "<h1 id=\"old\">Old</h1>\n");
    work.write("site/manual.html", "<h1>Added by hand</h1>\n");

    // 1. First build adopts `site/` with one notice, rebuilds page.html, leaves manual.html intact,
    //    and writes `.weavon-generated`.
    let first = work.run(&["build", "docs", "--output-dir", "site", "--no-cache"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(
        first
            .stderr
            .contains("adopting existing weavon output folder"),
        "{}",
        first.stderr
    );
    assert!(work.0.join("site/.weavon-generated").is_file());
    assert!(
        fs::read_to_string(work.0.join("site/page.html"))
            .unwrap()
            .contains("Updated")
    );
    assert_eq!(
        fs::read_to_string(work.0.join("site/manual.html")).unwrap(),
        "<h1>Added by hand</h1>\n"
    );

    // 2. Second run succeeds with no adoption notice.
    let second = work.run(&["build", "docs", "--output-dir", "site", "--no-cache"]);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert!(
        !second
            .stderr
            .contains("adopting existing weavon output folder"),
        "{}",
        second.stderr
    );

    // 3. If a new source collides with the hand-added `site/manual.html`, build refuses.
    work.write("docs/manual.md", "# Colliding\n");
    let refused = work.run(&["build", "docs", "--output-dir", "site", "--no-cache"]);
    assert_eq!(refused.code, 6, "{}", refused.stderr);
    assert_eq!(
        fs::read_to_string(work.0.join("site/manual.html")).unwrap(),
        "<h1>Added by hand</h1>\n"
    );

    // 4. A folder with `.weavon-output` that ALSO holds a source file is never blindly adopted.
    work.write("mixed/.weavon-output", "weavon-output\n");
    work.write("mixed/docs/a.md", "# Source\n");
    work.write("mixed/a.html", "<h1>Hand Written</h1>\n");
    let mixed_refused = work.run_with(
        &["build", "docs", "--output-dir", ".", "--no-cache"],
        None,
        |cmd| {
            cmd.current_dir(work.0.join("mixed"));
        },
    );
    assert_eq!(mixed_refused.code, 6, "{}", mixed_refused.stderr);
    assert_eq!(
        fs::read_to_string(work.0.join("mixed/a.html")).unwrap(),
        "<h1>Hand Written</h1>\n"
    );
}

fn read(work: &Work, rel: &str) -> String {
    fs::read_to_string(work.0.join(rel)).unwrap()
}

fn build_docs(work: &Work, extra: &[&str]) -> Run {
    let mut args = vec!["build", "docs", "--no-cache"];
    args.extend_from_slice(extra);
    work.run(&args)
}

#[test]
fn build_removes_the_page_of_a_removed_source_and_the_empty_folder() {
    let work = Work::new("stale-page");
    work.write("docs/a.md", "# A\n");
    work.write("docs/sub/b.md", "# B\n");
    work.write("docs/sub/c.md", "# C\n");
    assert_eq!(build_docs(&work, &[]).code, 0);
    work.write("dist/notes.txt", "hand-written\n");

    // A build of one file keeps the pages of the other sources.
    let one = work.run(&["build", "docs/a.md", "--no-cache"]);
    assert_eq!(one.code, 0, "{}", one.stderr);
    assert!(work.0.join("dist/sub/b.html").is_file());

    // A source that the user removed loses its page in a default build.
    fs::remove_file(work.0.join("docs/sub/b.md")).unwrap();
    let res = build_docs(&work, &[]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(
        res.stderr.contains("removed 1 file from")
            && res
                .stderr
                .contains("because its source file is gone: sub/b.html"),
        "{}",
        res.stderr
    );
    assert!(!work.0.join("dist/sub/b.html").exists());
    assert!(work.0.join("dist/sub/c.html").is_file());

    // The removal of the last page of a folder removes the folder.
    fs::remove_file(work.0.join("docs/sub/c.md")).unwrap();
    let res = build_docs(&work, &["--clean-output"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(!work.0.join("dist/sub").exists(), "{}", res.stderr);
    assert_eq!(read(&work, "dist/notes.txt"), "hand-written\n");
    assert!(read(&work, "dist/a.html").contains(">A<"));
}

#[test]
fn build_clean_output_removes_each_recorded_file_that_the_build_does_not_make() {
    let work = Work::new("clean-output-mirror");
    work.write("docs/a.md", "# A\n");
    work.write("docs/b.md", "# B\n");
    assert_eq!(build_docs(&work, &[]).code, 0);
    work.write("dist/notes.txt", "hand-written\n");
    let res = work.run(&["build", "docs/a.md", "--no-cache", "--clean-output"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(
        res.stderr
            .contains("because this build does not make it: b.html"),
        "{}",
        res.stderr
    );
    assert!(!work.0.join("dist/b.html").exists());
    assert!(work.0.join("dist/a.html").is_file());
    assert_eq!(read(&work, "dist/notes.txt"), "hand-written\n");
}

#[test]
fn build_keeps_a_changed_page_of_a_removed_source_and_says_so() {
    let work = Work::new("stale-changed");
    work.write("docs/a.md", "# A\n");
    work.write("docs/b.md", "# B\n");
    assert_eq!(build_docs(&work, &[]).code, 0);
    let edited = format!("{}<p>my note</p>\n", read(&work, "dist/b.html"));
    work.write("dist/b.html", &edited);
    fs::remove_file(work.0.join("docs/b.md")).unwrap();
    let first = build_docs(&work, &[]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert!(
        first
            .stderr
            .contains("b.html' because it changed after Weavon wrote it"),
        "{}",
        first.stderr
    );
    assert_eq!(read(&work, "dist/b.html"), edited);
    // Weavon stops tracking the file, so later builds keep it without a message.
    let later = build_docs(&work, &["--clean-output"]);
    assert_eq!(later.code, 0, "{}", later.stderr);
    assert!(!later.stderr.contains("b.html"), "{}", later.stderr);
    assert_eq!(read(&work, "dist/b.html"), edited);
}

#[test]
fn build_refusals_say_whether_weavon_wrote_the_file_or_the_file_changed() {
    let work = Work::new("refusal-messages");
    work.write("docs/a.md", "# A\n");
    work.write("docs/b.md", "# B\n");
    assert_eq!(build_docs(&work, &[]).code, 0);

    // Unchanged output: the rebuild overwrites it.
    assert_eq!(build_docs(&work, &[]).code, 0);

    // Output that changed after Weavon wrote it.
    let edited = format!("{}<p>my note</p>\n", read(&work, "dist/a.html"));
    work.write("dist/a.html", &edited);
    let res = build_docs(&work, &[]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(
        res.stderr
            .contains("a.html': the file changed after Weavon wrote it."),
        "{}",
        res.stderr
    );
    assert!(
        !res.stderr.contains("not generated by weavon"),
        "{}",
        res.stderr
    );
    assert!(
        res.stderr
            .contains("copy your changes into the source file")
    );
    assert_eq!(read(&work, "dist/a.html"), edited);

    // A file that Weavon did not write, together with the changed file.
    work.write("docs/c.md", "# C\n");
    work.write("dist/c.html", "<p>mine</p>\n");
    let res = build_docs(&work, &[]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(
        res.stderr.contains("refusing to overwrite 2 files:"),
        "{}",
        res.stderr
    );
    assert!(
        res.stderr
            .contains("c.html': Weavon has no record that it wrote this file"),
        "{}",
        res.stderr
    );
    assert_eq!(read(&work, "dist/c.html"), "<p>mine</p>\n");

    // --force replaces both, and the next build needs no --force.
    assert_eq!(build_docs(&work, &["--force"]).code, 0);
    assert_eq!(build_docs(&work, &[]).code, 0);
}

#[test]
fn build_never_removes_or_overwrites_a_file_outside_the_output_folder_because_of_the_record() {
    let work = Work::new("record-outside");
    work.write("docs/a.md", "# A\n");
    work.write("secret.txt", "keep me\n");
    assert_eq!(build_docs(&work, &[]).code, 0);
    let outside = work.0.join("secret.txt");
    let hash = {
        // The record of a forged line carries the true hash of the outside file.
        let out = Command::new("shasum")
            .args(["-a", "256"])
            .arg(&outside)
            .output();
        out.ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.split_whitespace().next().map(str::to_owned))
            .unwrap_or_else(|| "0".repeat(64))
    };
    let mut record = read(&work, "dist/.weavon-generated");
    record.push_str(&format!("{hash}\t../secret.txt\t../gone.md\n"));
    record.push_str(&format!("{hash}\t{}\t../gone.md\n", outside.display()));
    record.push_str("not a record line\n");
    work.write("dist/.weavon-generated", &record);
    for extra in [&[][..], &["--clean-output"][..]] {
        let res = build_docs(&work, extra);
        assert_eq!(res.code, 0, "{extra:?}: {}", res.stderr);
        assert_eq!(read(&work, "secret.txt"), "keep me\n");
    }

    // A record that Weavon cannot read protects each file and says why.
    work.write("dist/.weavon-generated", "\u{0}\u{1}garbage\n");
    let res = build_docs(&work, &[]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(
        res.stderr.contains("Weavon cannot read 1 line(s)"),
        "{}",
        res.stderr
    );
    assert_eq!(read(&work, "secret.txt"), "keep me\n");
}

#[cfg(unix)]
#[test]
fn build_refuses_symbolic_links_at_output_paths_and_keeps_their_targets() {
    let work = Work::new("output-symlink");
    work.write("docs/a.md", "# A\n");
    work.write("docs/b.md", "# B\n");
    work.write("outside.txt", "outside\n");
    work.write("dist/notes.txt", "notes\n");
    std::os::unix::fs::symlink("../outside.txt", work.0.join("dist/a.html")).unwrap();
    std::os::unix::fs::symlink("notes.txt", work.0.join("dist/b.html")).unwrap();

    let res = build_docs(&work, &[]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    let res = build_docs(&work, &["--force"]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(
        res.stderr.contains("outside allowed root"),
        "{}",
        res.stderr
    );
    assert_eq!(read(&work, "outside.txt"), "outside\n");

    fs::remove_file(work.0.join("dist/a.html")).unwrap();
    let res = build_docs(&work, &[]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(
        res.stderr.contains("b.html': the path is a symbolic link."),
        "{}",
        res.stderr
    );
    // --force does not write through the link into the file that it points to.
    let res = build_docs(&work, &["--force"]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(res.stderr.contains("remove the link"), "{}", res.stderr);
    assert_eq!(read(&work, "dist/notes.txt"), "notes\n");
    fs::remove_file(work.0.join("dist/b.html")).unwrap();
    assert_eq!(build_docs(&work, &[]).code, 0);
    assert_eq!(read(&work, "dist/notes.txt"), "notes\n");

    // An output folder that is a link: the build writes into the real folder.
    fs::create_dir_all(work.0.join("real")).unwrap();
    std::os::unix::fs::symlink("real", work.0.join("site")).unwrap();
    let res = build_docs(&work, &["--output-dir", "site"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(work.0.join("real/a.html").is_file());
    assert!(work.0.join("real/.weavon-generated").is_file());
}

#[test]
fn build_keeps_outputs_of_parent_inputs_inside_the_output_folder() {
    let work = Work::new("dotdot-inputs");
    work.write("other/o.md", "# O\n");
    work.write("docs/a.md", "# A\n");
    work.write("p/keep.txt", "keep\n");
    let res = work.run_with(
        &[
            "build",
            "../other/o.md",
            "../docs/a.md",
            "--output-dir",
            "out",
            "--no-cache",
        ],
        None,
        |cmd| {
            cmd.current_dir(work.0.join("p"));
        },
    );
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(work.0.join("p/out/other/o.html").is_file());
    assert!(work.0.join("p/out/docs/a.html").is_file());
    assert!(!work.0.join("other/o.html").exists());
    assert!(!work.0.join("docs/a.html").exists());

    // '-o' names one file; 'weavon build' says so instead of ignoring it.
    let res = work.run_with(&["build", "../docs/a.md", "-o", "page.html"], None, |cmd| {
        cmd.current_dir(work.0.join("p"));
    });
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(res.stderr.contains("'--output-dir DIR'"), "{}", res.stderr);
    assert!(!work.0.join("p/page.html").exists());
}

#[test]
fn build_refuses_two_sources_with_one_output_path_before_it_writes() {
    let work = Work::new("same-output");
    work.write("docs/x.md", "# M\n");
    work.write("docs/x.rst", "X\n=\n");
    let res = build_docs(&work, &[]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(res.stderr.contains("colliding outputs"), "{}", res.stderr);
    assert!(!work.0.join("dist/x.html").exists());
}

#[cfg(debug_assertions)]
#[test]
fn build_records_the_files_of_an_interrupted_build_on_the_next_run() {
    let work = Work::new("interrupted");
    work.write("docs/a.md", "# A\n");
    assert_eq!(build_docs(&work, &[]).code, 0);
    work.write("docs/a.md", "# A2\n");
    work.write("docs/b.md", "# B\n");
    let stopped = work.run_with(&["build", "docs", "--no-cache"], None, |cmd| {
        cmd.env("WEAVON_TEST_STOP_BEFORE_RECORD", "1");
    });
    assert_eq!(stopped.code, 70, "{}", stopped.stderr);
    assert!(read(&work, "dist/b.html").contains(">B<"));
    assert!(work.0.join("dist/.weavon-generated.pending").is_file());

    let next = build_docs(&work, &[]);
    assert_eq!(next.code, 0, "{}", next.stderr);
    assert!(
        next.stderr.contains("recorded 2 files in")
            && next.stderr.contains("that an interrupted build wrote"),
        "{}",
        next.stderr
    );
    assert!(!work.0.join("dist/.weavon-generated.pending").exists());
    assert!(read(&work, "dist/a.html").contains("A2"));
    assert_eq!(build_docs(&work, &[]).code, 0);
}

#[cfg(unix)]
#[test]
fn book_build_refuses_links_and_clean_output_removes_the_output_of_a_dropped_target() {
    let work = Work::new("book-record");
    let two_targets = "chapters:\n  - one.md\ntargets:\n  html: {}\n  markdown: {}\n";
    work.write("weavon.yaml", two_targets);
    work.write("one.md", "# One\n");
    let res = work.run(&["build", "--no-cache"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    let markdown = fs::read_dir(work.0.join("dist"))
        .unwrap()
        .filter_map(|entry| {
            entry
                .ok()
                .map(|e| e.file_name().to_string_lossy().into_owned())
        })
        .find(|name| name.ends_with(".md") && !name.starts_with('.'))
        .unwrap();

    // A link at a target output: no write through it, also with --force.
    work.write("dist/notes.txt", "notes\n");
    fs::remove_file(work.0.join("dist").join(&markdown)).unwrap();
    std::os::unix::fs::symlink("notes.txt", work.0.join("dist").join(&markdown)).unwrap();
    let res = work.run(&["build", "--no-cache", "--force"]);
    assert_eq!(res.code, 6, "{}", res.stderr);
    assert!(
        res.stderr.contains("the path is a symbolic link"),
        "{}",
        res.stderr
    );
    assert_eq!(read(&work, "dist/notes.txt"), "notes\n");
    fs::remove_file(work.0.join("dist").join(&markdown)).unwrap();
    assert_eq!(work.run(&["build", "--no-cache"]).code, 0);

    // A link at the output marker of a folder build: no write through it.
    work.write("src/a.md", "# A\n");
    work.write("victim.txt", "victim\n");
    fs::create_dir_all(work.0.join("out")).unwrap();
    std::os::unix::fs::symlink("../victim.txt", work.0.join("out/.weavon-output")).unwrap();
    let res = work.run(&["build", "src", "--output-dir", "out", "--no-cache"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert_eq!(read(&work, "victim.txt"), "victim\n");

    // A dropped target keeps its output in a default build and loses it with --clean-output.
    work.write(
        "weavon.yaml",
        "chapters:\n  - one.md\ntargets:\n  html: {}\n",
    );
    assert_eq!(work.run(&["build", "--no-cache"]).code, 0);
    assert!(work.0.join("dist").join(&markdown).is_file());
    let res = work.run(&["build", "--no-cache", "--clean-output"]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert!(
        !work.0.join("dist").join(&markdown).exists(),
        "{}",
        res.stderr
    );
    assert!(work.0.join("dist/index.html").is_file());
    assert_eq!(read(&work, "dist/notes.txt"), "notes\n");
}

#[test]
fn forced_build_replaces_a_hard_linked_output_and_keeps_the_other_name() {
    let work = Work::new("hard-link");
    work.write("src/a.md", "# A\n");
    work.write("victim.txt", "victim\n");
    fs::create_dir_all(work.0.join("out")).unwrap();
    if let Err(error) = fs::hard_link(work.0.join("victim.txt"), work.0.join("out/a.html")) {
        eprintln!("skip: the drive makes no hard link: {error}");
        return;
    }
    let res = work.run(&[
        "build",
        "src",
        "--output-dir",
        "out",
        "--no-cache",
        "--force",
    ]);
    assert_eq!(res.code, 0, "{}", res.stderr);
    assert_eq!(read(&work, "victim.txt"), "victim\n");
    assert!(read(&work, "out/a.html").contains("<h1"));
}

#[cfg(debug_assertions)]
#[test]
fn build_refuses_a_file_changed_after_an_interrupted_build() {
    let work = Work::new("interrupted-edit");
    work.write("docs/a.md", "# A\n");
    let stopped = work.run_with(&["build", "docs", "--no-cache"], None, |cmd| {
        cmd.env("WEAVON_TEST_STOP_BEFORE_RECORD", "1");
    });
    assert_eq!(stopped.code, 70, "{}", stopped.stderr);
    assert!(work.0.join("dist/.weavon-generated.pending").is_file());
    let edited = format!("{}<!-- mine -->\n", read(&work, "dist/a.html"));
    work.write("dist/a.html", &edited);

    let next = build_docs(&work, &[]);
    assert_eq!(next.code, 6, "{}", next.stderr);
    assert!(
        next.stderr
            .contains("a.html': the file changed after Weavon wrote it."),
        "{}",
        next.stderr
    );
    assert_eq!(read(&work, "dist/a.html"), edited);
    assert_eq!(build_docs(&work, &[]).code, 6);
    assert_eq!(read(&work, "dist/a.html").matches("mine").count(), 1);
}

#[cfg(debug_assertions)]
#[test]
fn build_refuses_an_output_whose_hash_line_was_not_written() {
    let work = Work::new("interrupted-before-line");
    work.write("docs/a.md", "# A\n");
    let stopped = work.run_with(&["build", "docs", "--no-cache", "-j", "1"], None, |cmd| {
        cmd.env("WEAVON_TEST_STOP_BEFORE_HASH_LINE", "1");
    });
    assert_eq!(stopped.code, 70, "{}", stopped.stderr);
    let written = read(&work, "dist/a.html");
    let edited = format!("{written}<!-- mine -->\n");
    work.write("dist/a.html", &edited);

    for _ in 0..2 {
        let next = build_docs(&work, &[]);
        assert_eq!(next.code, 6, "{}", next.stderr);
        assert!(
            next.stderr.contains(
                "a.html': a build stopped while it wrote this file, so Weavon cannot tell if you changed it."
            ),
            "{}",
            next.stderr
        );
        assert_eq!(read(&work, "dist/a.html"), edited);
    }

    // The user decides: --force replaces the file, and later builds need no --force.
    assert_eq!(build_docs(&work, &["--force"]).code, 0);
    assert!(!work.0.join("dist/.weavon-generated.pending").exists());
    assert_eq!(build_docs(&work, &[]).code, 0);
}

#[test]
fn build_takes_over_the_pending_file_of_a_first_build_that_stopped_before_its_last_hash_line() {
    let work = Work::new("pending-file");
    for name in ["a", "b", "c"] {
        work.write(&format!("docs/{name}.md"), &format!("# {name}\n"));
    }
    assert_eq!(build_docs(&work, &[]).code, 0);
    let hash_lines_of_a_and_b: String = read(&work, "dist/.weavon-generated")
        .lines()
        .filter(|line| !line.contains("\tc.html\t"))
        .map(|line| format!("{line}\n"))
        .collect();
    fs::remove_file(work.0.join("dist/.weavon-generated")).unwrap();
    work.write(
        "dist/.weavon-generated.pending",
        &format!("a.html\nb.html\nc.html\n{hash_lines_of_a_and_b}"),
    );
    let edited = format!("{}<!-- mine -->\n", read(&work, "dist/b.html"));
    work.write("dist/b.html", &edited);

    let next = build_docs(&work, &[]);
    assert_eq!(next.code, 6, "{}", next.stderr);
    for expected in [
        "recorded 1 file in",
        "b.html': the file changed after Weavon wrote it",
        "c.html': a build stopped while it wrote this file",
    ] {
        assert!(
            next.stderr.contains(expected),
            "{expected}: {}",
            next.stderr
        );
    }
    assert_eq!(read(&work, "dist/b.html"), edited);

    assert_eq!(build_docs(&work, &["--force"]).code, 0);
    assert!(!work.0.join("dist/.weavon-generated.pending").exists());
    assert_eq!(build_docs(&work, &[]).code, 0);
}

#[cfg(debug_assertions)]
#[test]
fn the_journal_and_record_match_the_bytes_of_each_batch_output() {
    let work = Work::new("batch-hashes");
    work.write("docs/a.md", "# A\n");
    work.write("docs/b.md", "# B\n");
    let stopped = work.run_with(
        &["build", "docs", "--no-cache", "--emit-llms-txt", "-j", "2"],
        None,
        |cmd| {
            cmd.env("WEAVON_TEST_STOP_BEFORE_RECORD", "1");
        },
    );
    assert_eq!(stopped.code, 70, "{}", stopped.stderr);
    let expected: Vec<_> = [
        ("a.html", "../docs/a.md"),
        ("b.html", "../docs/b.md"),
        ("llms-full.txt", ""),
        ("llms.txt", ""),
    ]
    .into_iter()
    .map(|(name, source)| {
        let bytes = fs::read(work.0.join("dist").join(name)).unwrap();
        format!("{}\t{name}\t{source}", weavon::shared::sha256_hex(&bytes))
    })
    .collect();
    let pending = read(&work, "dist/.weavon-generated.pending");
    let mut written: Vec<_> = pending.lines().filter(|line| line.contains('\t')).collect();
    written.sort_unstable();
    let mut sorted = expected.clone();
    sorted.sort_unstable();
    assert_eq!(written, sorted);
    let resumed = build_docs(&work, &["--emit-llms-txt", "-j", "1"]);
    assert_eq!(resumed.code, 0, "{}", resumed.stderr);
    assert_eq!(
        read(&work, "dist/.weavon-generated"),
        expected.join("\n") + "\n"
    );
    assert!(!work.0.join("dist/.weavon-generated.pending").exists());
}
