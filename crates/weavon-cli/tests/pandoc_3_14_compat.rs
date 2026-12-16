//! Integration tests for <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compatibility features.

#![allow(
    clippy::expect_used,
    reason = "a failed program start or file write stops the test"
)]

mod child_stdin;

use std::path::PathBuf;
use std::process::{Command, Stdio};

mod eol;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("weavon-pandoc-3-14-{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("remove old test directory");
        }
        std::fs::create_dir_all(&dir).expect("create test directory");
        Self(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.0.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent directory");
        }
        std::fs::write(&path, content).expect("write test file");
        path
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

fn run_stdin(work: &Work, args: &[&str], input: &str, setup: impl FnOnce(&mut Command)) -> Run {
    let mut cmd = Command::new(WEAVON);
    cmd.args(args)
        .current_dir(&work.0)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", work.0.join("home"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    if let Ok(system_root) = std::env::var("SYSTEMROOT") {
        cmd.env("SYSTEMROOT", system_root);
    }
    setup(&mut cmd);
    let mut child = cmd.spawn().expect("spawn weavon");
    if let Some(stdin) = child.stdin.take() {
        child_stdin::write(stdin, input.as_bytes());
    }
    let out = child.wait_with_output().expect("wait for weavon");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[test]
fn compat_target_defaults_to_3_14_and_accepts_3_13_alias() {
    let work = Work::new("compat-alias");

    let native_ver = run_stdin(&work, &["--version"], "", |_| {});
    assert_eq!(native_ver.code, 0, "{}", native_ver.stderr);
    assert!(
        native_ver.stdout.contains("(compatible with Pandoc 3.14)"),
        "{}",
        native_ver.stdout
    );

    let compat_pandoc = run_stdin(&work, &["--compat=pandoc", "--version"], "", |_| {});
    assert_eq!(compat_pandoc.code, 0, "{}", compat_pandoc.stderr);
    assert!(
        compat_pandoc
            .stdout
            .contains("(compatible with Pandoc 3.14)"),
        "{}",
        compat_pandoc.stdout
    );

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let as_pandoc_argv0 = run_stdin(&work, &["--version"], "", |cmd| {
            cmd.arg0("pandoc");
        });
        assert_eq!(as_pandoc_argv0.code, 0, "{}", as_pandoc_argv0.stderr);
        assert_eq!(as_pandoc_argv0.stdout.lines().next(), Some("pandoc 3.14"));
    }

    let compat_314 = run_stdin(&work, &["--compat=pandoc-3.14", "--version"], "", |_| {});
    assert_eq!(compat_314.code, 0, "{}", compat_314.stderr);
    assert!(
        compat_314.stdout.contains("(compatible with Pandoc 3.14)"),
        "{}",
        compat_314.stdout
    );

    let compat_313 = run_stdin(&work, &["--compat=pandoc-3.13", "--version"], "", |_| {});
    assert_eq!(compat_313.code, 0, "{}", compat_313.stderr);
    assert!(
        compat_313.stdout.contains("(compatible with Pandoc 3.14)"),
        "{}",
        compat_313.stdout
    );
}

#[test]
fn pandoc_data_dirs_version_output_and_lookup_order() {
    let work = Work::new("data-dirs");
    let user_dir = work.0.join("user-data");
    let dir1 = work.0.join("dir1");
    let dir2 = work.0.join("dir2");
    std::fs::create_dir_all(&user_dir).expect("create user dir");
    std::fs::create_dir_all(&dir1).expect("create dir1");
    std::fs::create_dir_all(&dir2).expect("create dir2");

    // Version output omits PANDOC_DATA_DIRS when unset, prints it when set (even empty).
    let unset = run_stdin(&work, &["--compat=pandoc-3.14", "--version"], "", |_| {});
    assert!(
        !unset.stdout.contains("PANDOC_DATA_DIRS:"),
        "{}",
        unset.stdout
    );

    let empty_env = run_stdin(&work, &["--compat=pandoc-3.14", "--version"], "", |cmd| {
        cmd.env("PANDOC_DATA_DIRS", "");
    });
    assert!(
        empty_env
            .stdout
            .lines()
            .any(|line| line == "PANDOC_DATA_DIRS: "),
        "{}",
        empty_env.stdout
    );

    let raw_dirs = std::env::join_paths([
        std::path::Path::new("relative/ignored"),
        dir1.as_path(),
        dir2.as_path(),
    ])
    .expect("join PANDOC_DATA_DIRS")
    .to_string_lossy()
    .into_owned();
    let with_env = run_stdin(&work, &["--compat=pandoc-3.14", "--version"], "", |cmd| {
        cmd.env("PANDOC_DATA_DIRS", &raw_dirs);
    });
    assert!(
        with_env
            .stdout
            .lines()
            .any(|line| line == format!("PANDOC_DATA_DIRS: {raw_dirs}")),
        "{}",
        with_env.stdout
    );

    // Lookup order for templates: user data dir > dir1 > dir2 > built-in.
    work.write("relative/ignored/templates/custom.html", "REL:$body$");
    work.write("dir2/templates/custom.html", "DIR2:$body$");
    let from_dir2 = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "--data-dir",
            user_dir.to_str().expect("utf8"),
            "-f",
            "markdown",
            "-t",
            "html",
            "-s",
            "--template=custom",
        ],
        "hi\n",
        |cmd| {
            cmd.env("PANDOC_DATA_DIRS", &raw_dirs);
        },
    );
    assert_eq!(from_dir2.code, 0, "{}", from_dir2.stderr);
    assert_eq!(from_dir2.stdout, "DIR2:<p>hi</p>");

    work.write("dir1/templates/custom.html", "DIR1:$body$");
    let from_dir1 = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "--data-dir",
            user_dir.to_str().expect("utf8"),
            "-f",
            "markdown",
            "-t",
            "html",
            "-s",
            "--template=custom",
        ],
        "hi\n",
        |cmd| {
            cmd.env("PANDOC_DATA_DIRS", &raw_dirs);
        },
    );
    assert_eq!(from_dir1.code, 0, "{}", from_dir1.stderr);
    assert_eq!(from_dir1.stdout, "DIR1:<p>hi</p>");

    work.write("user-data/templates/custom.html", "USER:$body$");
    let from_user = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "--data-dir",
            user_dir.to_str().expect("utf8"),
            "-f",
            "markdown",
            "-t",
            "html",
            "-s",
            "--template=custom",
        ],
        "hi\n",
        |cmd| {
            cmd.env("PANDOC_DATA_DIRS", &raw_dirs);
        },
    );
    assert_eq!(from_user.code, 0, "{}", from_user.stderr);
    assert_eq!(from_user.stdout, "USER:<p>hi</p>");

    // Defaults and Lua filters also resolve through PANDOC_DATA_DIRS.
    work.write(
        "dir2/defaults/mydef.yaml",
        "to: html\nmetadata:\n  tag: from-dir2\n",
    );
    work.write(
        "dir1/filters/add.lua",
        "function Str(el) if el.text == 'hi' then return pandoc.Str('hello') end end\n",
    );
    let from_defaults = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "--data-dir",
            user_dir.to_str().expect("utf8"),
            "-d",
            "mydef",
            "-L",
            "add.lua",
        ],
        "hi\n",
        |cmd| {
            cmd.env("PANDOC_DATA_DIRS", &raw_dirs);
        },
    );
    assert_eq!(from_defaults.code, 0, "{}", from_defaults.stderr);
    let expected_defaults = if cfg!(windows) {
        "<p>hello</p>\r\n"
    } else {
        "<p>hello</p>\n"
    };
    assert_eq!(from_defaults.stdout, expected_defaults);
}

#[test]
fn latex_writer_deferred_notes_and_repeat_caption() {
    let work = Work::new("latex-deferred");
    let md = "| A | B |\n|---|---|\n| 1 | 2[^1] |\n\nTerm[^2]\n: def\n\n[^1]: table note\n[^2]: term note\n";
    let body = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "markdown", "-t", "latex"],
        md,
        |_| {},
    );
    assert_eq!(body.code, 0, "{}", body.stderr);
    assert!(
        body.stdout.contains(r"\pandocfootnotemark{1}"),
        "{}",
        body.stdout
    );
    assert!(
        body.stdout.contains(r"\pandocfootnotetext{1}{table note}"),
        "{}",
        body.stdout
    );
    assert!(
        body.stdout.contains(r"\pandocfootnotemark{2}"),
        "{}",
        body.stdout
    );
    assert!(
        body.stdout.contains(r"\pandocfootnotetext{2}{term note}"),
        "{}",
        body.stdout
    );

    let standalone = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "-f",
            "markdown",
            "-t",
            "latex",
            "-s",
        ],
        md,
        |_| {},
    );
    assert_eq!(standalone.code, 0, "{}", standalone.stderr);
    assert!(
        standalone
            .stdout
            .contains(r"\protected\def\pandocfootnotemark#1"),
        "{}",
        standalone.stdout
    );

    let repeat_md = "| A |\n|---|\n| 1 |\n\n: My Cap {#t .repeat-caption}\n";
    let repeat = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "markdown", "-t", "latex"],
        repeat_md,
        |_| {},
    );
    assert_eq!(repeat.code, 0, "{}", repeat.stderr);
    assert!(
        repeat.stdout.contains(r"\endfirsthead")
            && repeat.stdout.contains(r"\caption[]{My Cap}\tabularnewline"),
        "{}",
        repeat.stdout
    );
}

#[test]
fn reader_fixes_for_pandoc_3_14() {
    let work = Work::new("readers");

    // LaTeX reader: deferred footnotes and ignored pandoc helper macro defs.
    let tex = r"\newcommand{\pandocbounded}[1]{#1}
\newcommand{\pandocfootnotemark}[1]{\footnotemark}
\newcommand{\pandocfootnotetext}[2]{\footnotetext{#2}}
Hello\pandocfootnotemark{1} world.
\pandocfootnotetext{1}{Deferred text.}
";
    let tex_out = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "latex", "-t", "native"],
        tex,
        |_| {},
    );
    assert_eq!(tex_out.code, 0, "{}", tex_out.stderr);
    assert!(
        tex_out
            .stdout
            .contains(r#"Note [ Para [ Str "Deferred" , Space , Str "text." ] ]"#),
        "{}",
        tex_out.stdout
    );

    // LaTeX reader: \addtocounter rejects optional bracket argument.
    let bad_counter = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "latex", "-t", "native"],
        "\\addtocounter[opt]{page}{2}\n",
        |_| {},
    );
    assert_eq!(bad_counter.code, 64);
    assert!(
        bad_counter.stderr.contains("unexpected ["),
        "{}",
        bad_counter.stderr
    );

    // Typst reader: columns: auto inside grid.
    let typst_out = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "typst", "-t", "native"],
        "#grid(columns: auto)[a][b]\n",
        |_| {},
    );
    assert_eq!(typst_out.code, 0, "{}", typst_out.stderr);
    assert!(typst_out.stdout.contains("Table"), "{}", typst_out.stdout);

    // HTML reader: <ol> and <hr> inside footnotes.
    let html = r##"<p>Body<a href="#fn1" class="footnote-ref" id="fnref1" role="doc-noteref"><sup>1</sup></a></p><section id="footnotes" class="footnotes" role="doc-endnotes"><hr /><ol><li id="fn1"><p>First</p><ol><li>Item</li></ol><hr /><p>After</p><a href="#fnref1" class="footnote-back" role="doc-backlink">↩︎</a></li></ol></section>"##;
    let html_out = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "html", "-t", "native"],
        html,
        |_| {},
    );
    assert_eq!(html_out.code, 0, "{}", html_out.stderr);
    assert!(
        html_out.stdout.contains("OrderedList"),
        "{}",
        html_out.stdout
    );
    assert!(
        html_out.stdout.contains("HorizontalRule"),
        "{}",
        html_out.stdout
    );

    // RST reader: minimum indentation stripping in directive bodies and option lists.
    let rst = ".. code-block:: python\n\n    if True:\n        pass\n\n-a\n  desc\n";
    let rst_out = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "rst", "-t", "native"],
        rst,
        |_| {},
    );
    assert_eq!(rst_out.code, 0, "{}", rst_out.stderr);
    assert!(
        rst_out.stdout.contains(r#""if True:\n    pass""#),
        "{}",
        rst_out.stdout
    );
    assert!(
        rst_out.stdout.contains("DefinitionList"),
        "{}",
        rst_out.stdout
    );

    // CommonMark sourcepos reset in footnotes.
    let cm = "Text[^1]\n\n[^1]: Note body\n";
    let cm_out = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "-f",
            "commonmark_x+sourcepos",
            "-t",
            "native",
        ],
        cm,
        |_| {},
    );
    assert_eq!(cm_out.code, 0, "{}", cm_out.stderr);
    assert!(cm_out.stdout.contains("data-pos"), "{}", cm_out.stdout);

    // Vimwiki rejected todo marker [-].
    let vw = "* [-] rejected task\n";
    let vw_out = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "vimwiki", "-t", "native"],
        vw,
        |_| {},
    );
    assert_eq!(vw_out.code, 0, "{}", vw_out.stderr);
    assert!(vw_out.stdout.contains(r#""rejected""#), "{}", vw_out.stdout);

    // LaTeX reader: control space at end of line does not shift line numbers (#12051).
    let ctrl_space = "line 1\\ \n\\label|\n";
    let ctrl_out = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "latex", "-t", "native"],
        ctrl_space,
        |_| {},
    );
    assert_eq!(ctrl_out.code, 64);
    assert!(
        ctrl_out.stderr.contains("line 2, column 7"),
        "{}",
        ctrl_out.stderr
    );

    // Multi-file LaTeX raw parser transition (#12072).
    let f1 = work.write("part1.tex", "First file.\n");
    let f2 = work.write("part2.tex", "Second file.\n");
    let multi = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "-f",
            "latex",
            "-t",
            "native",
            f1.to_str().expect("utf8"),
            f2.to_str().expect("utf8"),
        ],
        "",
        |_| {},
    );
    assert_eq!(multi.code, 0, "{}", multi.stderr);
    assert!(
        multi.stdout.contains(r#"Str "First""#) && multi.stdout.contains(r#"Str "Second""#),
        "{}",
        multi.stdout
    );

    // ODT/FODT list-extensions includes -styles.
    let odt_ext = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "--list-extensions=odt"],
        "",
        |_| {},
    );
    assert_eq!(odt_ext.code, 0, "{}", odt_ext.stderr);
    assert!(odt_ext.stdout.contains("-styles"), "{}", odt_ext.stdout);

    // EPUB writer skips unnormalizable dates instead of failing (#12002).
    let epub_path = work.0.join("out.epub");
    let epub_out = run_stdin(
        &work,
        &[
            "--compat=pandoc-3.14",
            "-f",
            "markdown",
            "-t",
            "epub",
            "-M",
            "title=T",
            "-M",
            "date=not-a-date",
            "-o",
            epub_path.to_str().expect("utf8"),
        ],
        "Hello\n",
        |_| {},
    );
    assert_eq!(epub_out.code, 0, "{}", epub_out.stderr);
    assert!(epub_path.exists());
}

#[test]
fn eol_native_applies_to_streamed_json_and_json_passthrough_stdout_and_file() {
    let work = Work::new("eol-native-json");
    let native_eol: &[u8] = if cfg!(windows) { b"\r\n" } else { b"\n" };
    let canonical = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"hello"}]}]}"#;

    // 1. Streamed JSON (-f markdown -t json) to stdout and to a file.
    for (extra, expected_eol) in [
        (&[][..], native_eol),
        (&["--eol=native"][..], native_eol),
        (&["--eol=lf"][..], &b"\n"[..]),
        (&["--eol=crlf"][..], &b"\r\n"[..]),
    ] {
        let mut args = vec!["--compat=pandoc-3.14", "-f", "markdown", "-t", "json"];
        args.extend_from_slice(extra);
        let out = run_stdin(&work, &args, "hello\n", |_| {});
        assert_eq!(out.code, 0, "stdout {extra:?}: {}", out.stderr);
        let mut expected = canonical.as_bytes().to_vec();
        expected.extend_from_slice(expected_eol);
        assert_eq!(
            out.stdout.as_bytes(),
            expected.as_slice(),
            "stdout {extra:?}"
        );

        let out_file = work.0.join("streamed.json");
        let _ = std::fs::remove_file(&out_file);
        let mut file_args = args;
        file_args.push("-o");
        file_args.push(out_file.to_str().expect("utf8"));
        let file_run = run_stdin(&work, &file_args, "hello\n", |_| {});
        assert_eq!(file_run.code, 0, "file {extra:?}: {}", file_run.stderr);
        let file_bytes = std::fs::read(&out_file).expect("read streamed.json");
        assert_eq!(file_bytes, expected, "file {extra:?}");
    }

    // Standalone JSON omits trailing line endings on every platform.
    let standalone_out = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "-f", "markdown", "-t", "json", "-s"],
        "hello\n",
        |_| {},
    );
    assert_eq!(standalone_out.code, 0, "{}", standalone_out.stderr);
    assert_eq!(standalone_out.stdout.as_bytes(), canonical.as_bytes());

    // 2. JSON pass-through (-f json -t json) to stdout and to a file, for LF, CRLF, and bare inputs.
    for (label, suffix) in [("bare", ""), ("lf", "\n"), ("crlf", "\r\n")] {
        let input_text = format!("{canonical}{suffix}");
        let input_path = work.write(&format!("in-{label}.json"), &input_text);
        let input_arg = input_path.to_str().expect("utf8");

        for (extra, expected_eol) in [
            (&[][..], native_eol),
            (&["--eol=native"][..], native_eol),
            (&["--eol=lf"][..], &b"\n"[..]),
            (&["--eol=crlf"][..], &b"\r\n"[..]),
        ] {
            let mut expected = canonical.as_bytes().to_vec();
            expected.extend_from_slice(expected_eol);

            let mut args = vec!["--compat=pandoc-3.14", "-f", "json", "-t", "json"];
            args.extend_from_slice(extra);
            args.push(input_arg);
            let out = run_stdin(&work, &args, "", |_| {});
            assert_eq!(
                out.code, 0,
                "passthrough stdout {label} {extra:?}: {}",
                out.stderr
            );
            assert_eq!(
                out.stdout.as_bytes(),
                expected.as_slice(),
                "passthrough stdout {label} {extra:?}"
            );

            let out_file = work.0.join(format!("passthrough-{label}.json"));
            let _ = std::fs::remove_file(&out_file);
            let mut file_args = vec!["--compat=pandoc-3.14", "-f", "json", "-t", "json"];
            file_args.extend_from_slice(extra);
            file_args.push("-o");
            file_args.push(out_file.to_str().expect("utf8"));
            file_args.push(input_arg);
            let file_run = run_stdin(&work, &file_args, "", |_| {});
            assert_eq!(
                file_run.code, 0,
                "passthrough file {label} {extra:?}: {}",
                file_run.stderr
            );
            let file_bytes = std::fs::read(&out_file).expect("read passthrough file");
            assert_eq!(file_bytes, expected, "passthrough file {label} {extra:?}");
        }
    }
}

#[test]
fn info_commands_match_pandoc_3_14_line_endings() {
    let work = Work::new("info-eol");
    // Probed against Pandoc 3.14 on Windows: -D, --list-*, --version, --help,
    // and text --print-default-data-file emit CRLF on Windows (ignoring --eol)
    // and LF on Unix, while --print-highlight-style always emits LF bytes.
    let crlf_cases: &[&[&str]] = &[
        &["--compat=pandoc-3.14", "--version"],
        &["--compat=pandoc-3.14", "--help"],
        &["--compat=pandoc-3.14", "--list-input-formats"],
        &["--compat=pandoc-3.14", "--list-output-formats"],
        &["--compat=pandoc-3.14", "--list-extensions"],
        &["--compat=pandoc-3.14", "--list-extensions=markdown"],
        &["--compat=pandoc-3.14", "--list-highlight-languages"],
        &["--compat=pandoc-3.14", "--list-highlight-styles"],
        &["--compat=pandoc-3.14", "--eol=lf", "--list-input-formats"],
        &["--compat=pandoc-3.14", "--eol=crlf", "--list-input-formats"],
        &["--compat=pandoc-3.14", "-D", "html"],
        &["--compat=pandoc-3.14", "-D", "plain"],
        &["--compat=pandoc-3.14", "--eol=lf", "-D", "html"],
        &["--compat=pandoc-3.14", "--eol=crlf", "-D", "html"],
        &[
            "--compat=pandoc-3.14",
            "--print-default-data-file=templates/default.html5",
        ],
    ];
    for args in crlf_cases {
        let out = run_stdin(&work, args, "", |_| {});
        assert_eq!(out.code, 0, "{args:?}: {}", out.stderr);
        let bytes = out.stdout.as_bytes();
        let crlf = bytes.windows(2).filter(|w| *w == b"\r\n").count();
        let lf = bytes.iter().filter(|&&b| b == b'\n').count();
        assert!(lf > 0, "{args:?} produced no newlines");
        if cfg!(windows) {
            assert_eq!(crlf, lf, "{args:?} must emit CRLF on Windows");
        } else {
            assert_eq!(crlf, 0, "{args:?} must emit LF on Unix");
        }
    }

    let style = run_stdin(
        &work,
        &["--compat=pandoc-3.14", "--print-highlight-style=kate"],
        "",
        |_| {},
    );
    assert_eq!(style.code, 0, "{}", style.stderr);
    let style_bytes = style.stdout.as_bytes();
    assert!(style_bytes.contains(&b'\n'));
    assert!(
        !style_bytes.windows(2).any(|w| w == b"\r\n"),
        "--print-highlight-style must emit LF bytes even on Windows"
    );
}

#[test]
fn metadata_text_never_takes_the_place_of_the_body_in_a_template() {
    let work = Work::new("template-body-place");
    work.write("untaken.tpl", "T[$title$]$if(foo)$B[$body$]$endif$\n");
    work.write("taken.tpl", "T[$title$]B[$body$]\n");
    let input = "---\ntitle: \"\u{F8FF}weavon-template-value\u{F8FF}\"\n---\n\nBODY TEXT HERE\n";
    let title = "T[\u{F8FF}weavon-template-value\u{F8FF}]";
    let untaken = format!("{title}\n");
    for (template, format, expected) in [
        ("untaken", "html", untaken.clone()),
        ("untaken", "markdown", untaken.clone()),
        ("untaken", "rst", untaken.clone()),
        ("untaken", "latex", untaken.clone()),
        (
            "taken",
            "html",
            format!("{title}B[<p>BODY TEXT HERE</p>]\n"),
        ),
        (
            "taken",
            "markdown",
            format!("{title}B[BODY TEXT HERE\n\n]\n"),
        ),
        ("taken", "latex", format!("{title}B[BODY TEXT HERE]\n")),
        ("taken", "rst", format!("{title}B[BODY TEXT HERE\n\n]\n")),
    ] {
        let run = run_stdin(
            &work,
            &[
                "-f",
                "markdown",
                "-t",
                format,
                &format!("--template={template}.tpl"),
            ],
            input,
            |_| {},
        );
        assert_eq!(run.code, 0, "{template} {format}: {}", run.stderr);
        assert_eq!(run.stdout, eol::native(&expected), "{template} {format}");
    }
}

#[test]
fn an_rst_body_in_a_template_ends_as_its_last_part_ends() {
    let work = Work::new("rst-body-end");
    work.write("body.tpl", "A[$body$]\n");
    for (input, expected) in [
        ("", "A[]\n"),
        ("para\n", "A[para\n\n]\n"),
        ("- a\n", "A[\n\n- a\n\n]\n"),
        ("> - a\n", "A[\n\n   - a\n\n]\n"),
        ("BODY `x`{=tex} HERE\n", "A[BODY :raw-latex:`x` HERE\n\n]\n"),
        (
            "note[^1]\n\n[^1]: the note\n",
            "A[note [1]_\n\n.. [1]\n   the note\n]\n",
        ),
        (
            "img ![i](a.png)\n",
            "A[img |i|\n\n.. |i| image:: a.png\n]\n",
        ),
        (
            "n[^1] and [x](http://a.b)\n\n[^1]: one\n",
            "A[n [1]_ and `x`_\n\n.. [1]\n   one\n\n.. _x: http://a.b]\n",
        ),
    ] {
        let run = run_stdin(
            &work,
            &[
                "-f",
                "markdown",
                "-t",
                "rst",
                "--reference-links",
                "--template=body.tpl",
            ],
            input,
            |_| {},
        );
        assert_eq!(run.code, 0, "{input:?}: {}", run.stderr);
        assert_eq!(run.stdout, eol::native(expected), "{input:?}");
    }
}

#[test]
fn a_titled_rst_document_has_two_blank_lines_before_a_block_quote() {
    let work = Work::new("rst-title-block-quote");
    for (input, quote) in [
        ("> text\n", "   text\n"),
        ("> - a\n> - b\n", "   - a\n   - b\n"),
        ("> 1. a\n> 2. b\n", "   1. a\n   2. b\n"),
        ("> term\n> :   def\n", "   term\n      def\n"),
        (
            "> | a | b |\n> |---|---|\n> | 1 | 2 |\n",
            "   = =\n   a b\n   = =\n   1 2\n   = =\n",
        ),
        (
            "> ::: note\n> text\n> :::\n",
            "   .. note::\n\n      text\n",
        ),
        (
            "> ```python\n> x = 1\n> ```\n",
            "   .. code:: python\n\n      x = 1\n",
        ),
        ("> ***\n", "   --------------\n"),
        ("> > - a\n", "      - a\n"),
        ("> > text\n", "      text\n"),
    ] {
        let run = run_stdin(
            &work,
            &["-f", "markdown", "-t", "rst", "-s", "-M", "title=T"],
            input,
            |_| {},
        );
        assert_eq!(run.code, 0, "{input:?}: {}", run.stderr);
        assert_eq!(
            run.stdout,
            eol::native(&format!("=\nT\n=\n\n\n{quote}")),
            "{input:?}"
        );
    }
}

#[test]
fn an_rst_item_or_note_keeps_the_blank_line_of_its_first_block() {
    let work = Work::new("rst-item-start");
    for (input, expected) in [
        (
            r#"[BulletList [[HorizontalRule, Para [Str "q"]]]]"#,
            "- \n\n  --------------\n\n  q\n",
        ),
        (
            r#"[OrderedList (1,Decimal,Period) [[BulletList [[Plain [Str "a"]]]]]]"#,
            "1. \n\n   - a\n",
        ),
        (
            r#"[Para [Str "n", Note [BulletList [[Plain [Str "a"]]]]]]"#,
            "n [1]_\n\n.. [1]\n\n   - a\n",
        ),
        (
            r#"[DefinitionList [([Str "t"],[[BulletList [[Plain [Str "a"]]]]])]]"#,
            "t\n   - a\n",
        ),
    ] {
        let run = run_stdin(&work, &["-f", "native", "-t", "rst"], input, |_| {});
        assert_eq!(run.code, 0, "{input}: {}", run.stderr);
        assert_eq!(run.stdout, eol::native(expected), "{input}");
    }
}

fn json_doc(blocks: &str) -> String {
    format!(r#"{{"pandoc-api-version":[1,23,1],"meta":{{}},"blocks":[{blocks}]}}"#)
}

const RST_FIGURE: &str =
    r#"{"t":"Figure","c":[["",[],[]],[null,[]],[{"t":"Para","c":[{"t":"Str","c":"f"}]}]]}"#;

#[test]
fn an_rst_block_quote_after_an_indented_block_starts_with_an_empty_comment() {
    let work = Work::new("rst-quote-comment");
    for (format, input, expected) in [
        (
            "markdown",
            "| c |\n|---|\n| d |\n\n> q\n".to_owned(),
            "+---+\n| c |\n+===+\n| d |\n+---+\n\n..\n\n   q\n",
        ),
        (
            "markdown",
            "```{=html}\n<b>x</b>\n```\n\n> q\n".to_owned(),
            ".. raw:: html\n\n   <b>x</b>\n\n..\n\n   q\n",
        ),
        (
            "markdown",
            "```{=rst}\n.. r\n```\n\n> q\n".to_owned(),
            ".. r\n..\n\n   q\n",
        ),
        (
            "markdown",
            "![c](a.png)\n\n> q\n".to_owned(),
            ".. figure:: a.png\n   :alt: c\n\n   c\n\n..\n\n   q\n",
        ),
        (
            "json",
            json_doc(&format!(
                r#"{RST_FIGURE},{{"t":"BlockQuote","c":[{{"t":"Para","c":[{{"t":"Str","c":"q"}}]}}]}}"#
            )),
            ".. container:: float\n\n   f\n\n..\n\n   q\n",
        ),
    ] {
        let run = run_stdin(&work, &["-f", format, "-t", "rst"], &input, |_| {});
        assert_eq!(run.code, 0, "{input}: {}", run.stderr);
        assert_eq!(run.stdout, eol::native(expected), "{input}");
    }
}

#[test]
fn a_figure_without_an_image_starts_with_a_blank_line_in_rst() {
    let work = Work::new("rst-figure-start");
    let plain = r#"{"t":"Plain","c":[{"t":"Str","c":"p"}]}"#;
    let image = r#"{"t":"Figure","c":[["",[],[]],[null,[{"t":"Plain","c":[{"t":"Str","c":"c"}]}]],[{"t":"Plain","c":[{"t":"Image","c":[["",[],[]],[{"t":"Str","c":"c"}],["a.png",""]]}]}]]}"#;
    for (blocks, args, expected) in [
        (
            format!("{plain},{RST_FIGURE}"),
            &[][..],
            "p\n\n.. container:: float\n\n   f\n",
        ),
        (
            format!(r#"{{"t":"BulletList","c":[[{RST_FIGURE}]]}}"#),
            &[][..],
            "- \n\n  .. container:: float\n\n     f\n",
        ),
        (
            format!("{plain},{image}"),
            &[][..],
            "p\n.. figure:: a.png\n   :alt: c\n\n   c\n",
        ),
        (
            RST_FIGURE.to_owned(),
            &["-M", "title=T", "-s"][..],
            "=\nT\n=\n\n.. container:: float\n\n   f\n",
        ),
    ] {
        let mut argv = vec!["-f", "json", "-t", "rst"];
        argv.extend(args);
        let input = json_doc(&blocks);
        let run = run_stdin(&work, &argv, &input, |_| {});
        assert_eq!(run.code, 0, "{blocks}: {}", run.stderr);
        assert_eq!(run.stdout, eol::native(expected), "{blocks}");
    }
}

#[test]
fn an_rst_container_header_breaks_at_the_space_before_its_classes() {
    let work = Work::new("rst-div-cell");
    let input = json_doc(
        r#"{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidthDefault"}]],[["",[],[]],[]],[[["",[],[]],0,[],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Div","c":[["",[],[]],[{"t":"Para","c":[{"t":"Str","c":"v"}]}]]}]]]]]]],[["",[],[]],[]]]}"#,
    );
    let run = run_stdin(&work, &["-f", "json", "-t", "rst"], &input, |_| {});
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        eol::native(
            "+-----------------+\n\
             | .. container::  |\n\
             |                 |\n\
             |    v            |\n\
             +-----------------+\n"
        )
    );
    let run = run_stdin(
        &work,
        &["-f", "markdown", "-t", "rst", "--columns=10"],
        "::: {.averyveryverylongclassname .b}\nv\n:::\n",
        |_| {},
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        eol::native(".. container::\naveryveryverylongclassname b\n\n   v\n")
    );
}

#[test]
fn rst_blocks_join_with_a_blank_line_when_one_of_them_has_one() {
    let work = Work::new("rst-block-joins");
    for (input, expected) in [
        (
            r#"[Plain [Str "a"], HorizontalRule]"#,
            "a\n\n--------------\n",
        ),
        (
            r#"[Plain [Str "a"], Div ("",[],[]) [Para [Str "d"]]]"#,
            "a\n\n.. container::\n\n   d\n",
        ),
        (
            r#"[Plain [Str "a"], BlockQuote [BulletList [[Plain [Str "b"]]]]]"#,
            "a\n\n   - b\n",
        ),
        (
            r#"[Plain [Str "a"], RawBlock (Format "rst") ".. r"]"#,
            "a\n.. r\n",
        ),
        (
            r#"[RawBlock (Format "rst") ".. r", Para [Str "a"]]"#,
            ".. r\na\n",
        ),
        (
            r#"[Div ("",["admonition"],[]) [Div ("",["title"],[]) [Para [Str "T"]], Para [Str "n"]]]"#,
            ".. admonition::\n\n   n\n",
        ),
    ] {
        let run = run_stdin(&work, &["-f", "native", "-t", "rst"], input, |_| {});
        assert_eq!(run.code, 0, "{input}: {}", run.stderr);
        assert_eq!(run.stdout, eol::native(expected), "{input}");
    }
}
