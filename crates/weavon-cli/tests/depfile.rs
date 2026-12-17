//! Tests of the Make rule that `--depfile=FILE` writes.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed program start or file read stops the test"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(unix)]
mod tool_path;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

const PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

const CSL: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info><title>T</title><id>t</id><updated>2020-01-01T00:00:00+00:00</updated></info>
  <citation><layout><text variable="title"/></layout></citation>
</style>
"#;

const SYNTAX: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<language name="Foo" section="Sources" extensions="*.foo" version="1" kateversion="5.0">
<highlighting><contexts><context name="Normal" attribute="Normal Text" lineEndContext="#stay"/></contexts>
<itemDatas><itemData name="Normal Text" defStyleNum="dsNormal"/></itemDatas></highlighting></language>
"##;

const TEMPLATE: &str = "<html>$for(css)$<link rel=\"stylesheet\" href=\"$css$\">$endfor$\
$header-includes$$include-before$$body$$include-after$${ partial() }</html>\n";

struct Work(PathBuf);

impl Work {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weavon-depfile-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).unwrap();
        Self(dir)
    }

    fn with_every_input(label: &str) -> Self {
        let work = Self::new(label);
        work.write(
            "doc.md",
            "# Doc [@key]\n\n![A pixel](pic.png) ![Gone](missing.png)\n\n```foo\nx\n```\n",
        );
        work.write("inc.md", "Intro.\n\n::: {.include file=\"part.md\"}\n:::\n");
        work.write("part.md", "Included text.\n");
        work.write(
            "refs.bib",
            "@book{key, title={A}, author={B, C}, year={2000}, journal={Long Name}}\n",
        );
        work.write("style.csl", CSL);
        work.write(
            "abbrev.json",
            "{\"default\": {\"container-title\": {\"Long Name\": \"LN\"}}}\n",
        );
        work.write("foo.xml", SYNTAX);
        work.write("tmpl.html", TEMPLATE);
        work.write("partial.html", "PARTIAL\n");
        work.write("head.html", "<meta name=\"x\">\n");
        work.write("before.html", "BEFORE\n");
        work.write("after.html", "AFTER\n");
        work.write("meta.yaml", "subtitle: from-meta\n");
        work.write("defs.yaml", "metadata:\n  lang: en\n");
        work.write("f.lua", "function Str(s) return s end\n");
        work.write("style.css", "body { color: red; }\n");
        fs::write(work.0.join("pic.png"), PIXEL_PNG).unwrap();
        let theme = work.run(&["--print-highlight-style", "pygments"]);
        assert!(theme.status.success(), "{}", stderr(&theme));
        fs::write(work.0.join("my.theme"), theme.stdout).unwrap();
        work
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name))
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn exists(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.0, args, |_| {})
    }

    fn run_in(&self, dir: &Path, args: &[&str], setup: impl FnOnce(&mut Command)) -> Output {
        let mut command = Command::new(WEAVON);
        command
            .current_dir(dir)
            .args(["--data-dir", &self.0.join("data").to_string_lossy()])
            .args(args)
            .env("SOURCE_DATE_EPOCH", "1700000000")
            .env_remove("WEAVON_COMPAT")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        setup(&mut command);
        command.output().unwrap()
    }

    fn rule(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        self.text("out.d")
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

fn rule_path(dir: &Path) -> String {
    let real = fs::canonicalize(dir)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let real = real.strip_prefix(r"\\?\").unwrap_or(&real);
    if cfg!(windows) {
        real.replace('\\', "/")
    } else {
        real.to_owned()
    }
}

#[test]
fn the_rule_names_the_output_and_each_file_that_the_run_read() {
    let work = Work::with_every_input("all");
    let rule = work.rule(&[
        "doc.md",
        "inc.md",
        "-f",
        "markdown+x_include",
        "--defaults",
        "defs.yaml",
        "-s",
        "--template",
        "tmpl.html",
        "-H",
        "head.html",
        "-B",
        "before.html",
        "-A",
        "after.html",
        "--metadata-file",
        "meta.yaml",
        "--citeproc",
        "--bibliography",
        "refs.bib",
        "--csl",
        "style.csl",
        "--citation-abbreviations",
        "abbrev.json",
        "--syntax-definition",
        "foo.xml",
        "--highlight-style",
        "my.theme",
        "-L",
        "f.lua",
        "--css",
        "style.css",
        "--embed-resources",
        "-o",
        "out.html",
        "--depfile",
        "out.d",
    ]);
    assert_eq!(
        rule,
        "out.html: abbrev.json after.html before.html defs.yaml doc.md f.lua foo.xml \
         head.html inc.md meta.yaml my.theme part.md partial.html pic.png refs.bib \
         style.csl style.css tmpl.html\n"
    );
}

#[test]
fn the_sandbox_rule_names_only_the_files_that_the_sandbox_let_the_run_read() {
    let work = Work::with_every_input("sandbox");
    work.write(
        "cited.md",
        "---\nbibliography: refs.bib\ncsl: style.csl\n---\nText [@key]. ![A pixel](pic.png)\n",
    );
    let rule = work.rule(&[
        "cited.md",
        "--sandbox",
        "-s",
        "--template",
        "tmpl.html",
        "-H",
        "head.html",
        "--citeproc",
        "-L",
        "f.lua",
        "--embed-resources",
        "-o",
        "out.html",
        "--depfile=out.d",
    ]);
    assert_eq!(
        rule,
        "out.html: cited.md f.lua head.html partial.html refs.bib style.csl tmpl.html\n"
    );
}

#[test]
fn each_output_of_a_fan_out_is_a_target() {
    let work = Work::with_every_input("fan-out");
    let rule = work.rule(&[
        "doc.md",
        "-o",
        "a.html",
        "-o",
        "b.txt",
        "-o",
        "c.docx",
        "--depfile",
        "out.d",
    ]);
    assert_eq!(rule, "a.html b.txt c.docx: doc.md pic.png\n");
}

#[test]
fn the_rule_of_a_report_names_its_csv_and_svg_files_with_spaces() {
    let work = Work::new("report");
    work.write("my data/sales q3.csv", "Region,Sales\nNorth,10\n");
    work.write(
        "my data/bar chart.svg",
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>\n",
    );
    work.write(
        "q3 report.md",
        "# Q3\n\n::: {.include file=\"my data/sales q3.csv\"}\n:::\n\n![Sales](<my data/bar chart.svg>)\n",
    );
    fs::create_dir_all(work.0.join("Out dir")).unwrap();
    let outputs =
        ["pdf", "docx", "html", "epub"].map(|format| format!("Out dir/q3 report.{format}"));
    let mut args = vec!["-f", "markdown+x_include", "q3 report.md"];
    for output in &outputs {
        args.extend(["-o", output]);
    }
    args.extend(["--depfile", "out.d"]);
    assert_eq!(
        work.rule(&args),
        "Out\\ dir/q3\\ report.pdf Out\\ dir/q3\\ report.docx Out\\ dir/q3\\ report.html \
         Out\\ dir/q3\\ report.epub: my\\ data/bar\\ chart.svg my\\ data/sales\\ q3.csv \
         q3\\ report.md\n"
    );
}

#[test]
fn a_file_in_the_working_folder_is_relative_and_another_file_is_absolute() {
    let work = Work::with_every_input("paths");
    let outside = Work::new("outside");
    outside.write("meta.yaml", "subtitle: outside\n");
    let meta = outside.0.join("meta.yaml").to_string_lossy().into_owned();
    let rule = work.rule(&[
        "./doc.md",
        "data/../doc.md",
        "--metadata-file",
        &meta,
        "-o",
        "out.html",
        "--depfile",
        "out.d",
    ]);
    assert_eq!(
        rule,
        format!("out.html: {}/meta.yaml doc.md\n", rule_path(&outside.0))
    );

    let sub = work.0.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let output = work.run_in(
        &sub,
        &["../doc.md", "-o", "out.html", "--depfile", "out.d"],
        |_| {},
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        work.text("sub/out.d"),
        format!("out.html: {}/doc.md\n", rule_path(&work.0))
    );
}

#[test]
fn the_project_config_is_a_prerequisite_when_the_run_uses_it() {
    let work = Work::new("config");
    work.write("weavon.yaml", "metadata:\n  lang: en\n");
    work.write("doc.md", "# Doc\n");
    assert_eq!(
        work.rule(&["doc.md", "-o", "out.html", "--depfile", "out.d"]),
        "out.html: doc.md weavon.yaml\n"
    );
    assert_eq!(
        work.rule(&[
            "doc.md",
            "--no-config",
            "-o",
            "out.html",
            "--depfile",
            "out.d"
        ]),
        "out.html: doc.md\n"
    );
}

#[test]
fn office_epub_and_pdf_files_that_the_writer_read_are_prerequisites() {
    let work = Work::with_every_input("formats");
    work.write("cover.md", "# Cover\n");
    for (input, output) in [
        ("cover.md", "cover.pdf"),
        ("cover.md", "back.pdf"),
        ("cover.md", "ref.docx"),
    ] {
        let made = work.run(&[input, "-o", output]);
        assert!(made.status.success(), "{}", stderr(&made));
    }
    work.write("epub.xml", "<dc:rights>x</dc:rights>\n");
    assert_eq!(
        work.rule(&[
            "cover.md",
            "--reference-doc",
            "ref.docx",
            "-o",
            "out.docx",
            "--depfile",
            "out.d"
        ]),
        "out.docx: cover.md ref.docx\n"
    );
    assert_eq!(
        work.rule(&[
            "cover.md",
            "--epub-cover-image",
            "pic.png",
            "--epub-metadata",
            "epub.xml",
            "-o",
            "out.epub",
            "--depfile",
            "out.d",
        ]),
        "out.epub: cover.md epub.xml pic.png\n"
    );
    assert_eq!(
        work.rule(&[
            "cover.md",
            "--pdf-prepend",
            "cover.pdf",
            "--pdf-append",
            "back.pdf",
            "--css",
            "style.css",
            "-o",
            "out.pdf",
            "--depfile",
            "out.d",
        ]),
        "out.pdf: back.pdf cover.md cover.pdf style.css\n"
    );
}

#[test]
fn the_system_fonts_and_their_index_cache_are_not_prerequisites() {
    let work = Work::new("fonts");
    work.write("doc.md", "# Doc\n");
    work.write(
        "fonts.conf",
        &format!(
            "<fontconfig><dir>{}</dir></fontconfig>\n",
            work.0.join("data").display()
        ),
    );
    work.write(
        "fonts.css",
        "body { font-family: \"Helvetica\", \"DejaVu Sans\", sans-serif; }\n",
    );
    // The first run indexes the system fonts and the second reads the cache.
    for _ in 0..2 {
        let output = work.run_in(
            &work.0,
            &[
                "doc.md",
                "--css",
                "fonts.css",
                "-o",
                "out.pdf",
                "--depfile",
                "out.d",
            ],
            |command| {
                command
                    .env("WEAVON_FONT_CACHE", work.0.join("index.bin"))
                    .env("FONTCONFIG_FILE", work.0.join("fonts.conf"));
            },
        );
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(work.text("out.d"), "out.pdf: doc.md fonts.css\n");
    }
    assert!(work.exists("index.bin"));
}

#[test]
fn a_font_file_that_the_metadata_names_is_a_prerequisite() {
    let work = Work::new("named-fonts");
    let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../weavon-data/data/fonts");
    work.write("fonts/keep", "");
    fs::copy(
        fonts.join("arimo-regular.ttf"),
        work.0.join("fonts/body.ttf"),
    )
    .unwrap();
    fs::copy(
        fonts.join("cousine-regular.ttf"),
        work.0.join("fonts/code.ttf"),
    )
    .unwrap();
    work.write(
        "doc.md",
        "---\nmainfont: fonts/body.ttf\n---\n# Doc\n\n`code`\n",
    );
    work.write("meta.yaml", "monofont: fonts/code.ttf\n");
    assert_eq!(
        work.rule(&[
            "doc.md",
            "--metadata-file",
            "meta.yaml",
            "-o",
            "out.pdf",
            "--depfile",
            "out.d",
        ]),
        "out.pdf: doc.md fonts/body.ttf fonts/code.ttf meta.yaml\n"
    );
}

#[test]
fn a_drawing_of_the_diagram_cache_is_not_a_prerequisite() {
    let work = Work::new("diagrams");
    work.write("doc.md", "```d2\na -> b\n```\n");
    for cache in ["cache", "."] {
        for _ in 0..2 {
            assert_eq!(
                work.rule(&[
                    "doc.md",
                    "-f",
                    "markdown+x_diagrams",
                    "--diagram-cache",
                    cache,
                    "-o",
                    "out.html",
                    "--depfile",
                    "out.d",
                ]),
                "out.html: doc.md\n",
                "{cache}"
            );
        }
        let drawings = fs::read_dir(work.0.join(cache))
            .unwrap()
            .filter(|entry| {
                let path = entry.as_ref().unwrap().path();
                path.extension().is_some_and(|extension| extension == "svg")
            })
            .count();
        assert_eq!(drawings, 1, "{cache}");
    }
}

#[test]
fn the_depfile_never_replaces_another_file_of_the_run() {
    let work = Work::new("clash");
    work.write("doc.md", "# Doc\n");
    fs::create_dir_all(work.0.join("sub")).unwrap();
    for args in [
        &["--depfile", "doc.md", "-o", "out.html"][..],
        &["--depfile", "./sub/../doc.md", "-o", "out.html"],
        &["--depfile", "out.html", "-o", "out.html"],
        &["--depfile", "sub/../b.txt", "-o", "a.html", "-o", "b.txt"],
        &["--depfile", "run.log", "--log", "run.log", "-o", "out.html"],
        &[
            "--depfile",
            "loss.json",
            "--loss-report-file",
            "loss.json",
            "-o",
            "out.html",
        ],
    ] {
        let output = work.run(&[&["doc.md"][..], args].concat());
        assert_eq!(output.status.code(), Some(6), "{args:?}");
        let message = stderr(&output);
        assert!(
            message.contains("so the dependency file would overwrite it"),
            "{args:?}: {message}"
        );
    }
    let output = work.run(&[
        "doc.md",
        "--loss-report-file",
        "run.log",
        "--log",
        "run.log",
        "-o",
        "out.html",
    ]);
    assert!(
        stderr(&output).contains("so the report would overwrite it"),
        "{}",
        stderr(&output)
    );
    assert_eq!(work.text("doc.md"), "# Doc\n");
    for name in ["out.html", "a.html", "b.txt", "run.log", "loss.json"] {
        assert!(!work.exists(name), "{name}");
    }
}

#[test]
fn the_depfile_never_replaces_a_file_that_the_run_reads() {
    let work = Work::with_every_input("read-clash");
    work.write("weavon.yaml", "metadata:\n  lang: en\n");
    for (args, file) in [
        (&["doc.md"][..], "weavon.yaml"),
        (&["doc.md", "--defaults", "defs.yaml"], "defs.yaml"),
        (&["doc.md", "-s", "--template", "tmpl.html"], "tmpl.html"),
        (
            &["doc.md", "--citeproc", "--bibliography", "refs.bib"],
            "refs.bib",
        ),
        (&["inc.md", "-f", "markdown+x_include"], "part.md"),
        (
            &["doc.md", "-s", "--css", "style.css", "--embed-resources"],
            "style.css",
        ),
    ] {
        let before = fs::read(work.0.join(file)).unwrap();
        let output = work.run(&[args, &["-o", "out.html", "--depfile", file]].concat());
        assert_eq!(output.status.code(), Some(6), "{file}: {}", stderr(&output));
        let message = format!(
            "--depfile {file} is an input file, so the dependency file would overwrite it."
        );
        assert!(stderr(&output).contains(&message), "{}", stderr(&output));
        assert_eq!(fs::read(work.0.join(file)).unwrap(), before, "{file}");
        assert!(!work.exists("out.html"), "{file}");
    }
}

#[test]
fn the_depfile_needs_a_file_output_and_native_mode() {
    let work = Work::new("refused");
    work.write("doc.md", "# Doc\n");
    work.write("two.md", "# Two\n");
    for (args, message) in [
        (
            &["doc.md", "--depfile", "out.d"][..],
            "needs an output file",
        ),
        (
            &["doc.md", "-o", "-", "--depfile", "out.d"],
            "needs an output file",
        ),
        (
            &["doc.md", "-o", "out.html", "--depfile="],
            "needs a file name",
        ),
        (
            &["doc.md", "-o", "out.html", "--depfile", "-"],
            "needs a file name",
        ),
        (
            &["doc.md", "-o", "out.html", "--depfile", "data"],
            "needs a file name",
        ),
        (
            &["doc.md", "-o", "out.html", "--depfile", "sub/"],
            "needs a file name",
        ),
        (
            &[
                "doc.md",
                "two.md",
                "--output-dir",
                "site",
                "--depfile",
                "out.d",
            ],
            "needs one conversion",
        ),
        (
            &[
                "--compat=pandoc",
                "doc.md",
                "-o",
                "out.html",
                "--depfile",
                "out.d",
            ],
            "--depfile",
        ),
    ] {
        let output = work.run(args);
        assert!(!output.status.success(), "{args:?}");
        assert!(
            stderr(&output).contains(message),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    for name in ["out.d", "out.html", "site", "sub"] {
        assert!(!work.exists(name), "{name}");
    }
}

#[test]
fn a_run_that_fails_leaves_each_output_and_the_depfile_as_they_were() {
    let work = Work::new("unwritable");
    work.write("a=b.md", "# Equals\n\n![A pixel](pic.png)\n");
    work.write("x(y)", "# Member\n");
    work.write("lib(a.md", "# Open\n");
    work.write("b.md)", "# Close\n");
    work.write("ok.md", "# Ok\n");
    fs::write(work.0.join("pic.png"), PIXEL_PNG).unwrap();
    for name in ["out.html", "a.html", "out.d"] {
        work.write(name, "old\n");
    }
    let mut runs = vec![
        &["a=b.md", "-o", "out.html"][..],
        &["a=b.md", "-o", "a.html", "-o", "b.txt"],
        &["a=b.md", "--extract-media", "media", "-o", "out.html"],
        &["x(y)", "-o", "out.html"],
        &["ok.md", "-o", "x;y.html"],
        &["ok.md", "-o", ""],
        &["ok.md", "-t", "html", "-o", ".PHONY"],
        &["ok.md", "-H", "missing.html", "-o", "out.html"],
        &["lib(a.md", "b.md)", "-o", "out.html"],
        &["ok.md", "-t", "html", "-o", "lib(a.html", "-o", "b.html)"],
    ];
    if cfg!(unix) {
        for name in ["a|b.md", "a*.md", "a?.md", "a[1].md"] {
            work.write(name, "# Name\n");
        }
        runs.extend([
            &["a|b.md", "-o", "out.html"][..],
            &["a*.md", "-o", "out.html"],
            &["a?.md", "-o", "out.html"],
            &["a[1].md", "-o", "out.html"],
            &["ok.md", "-o", "a\tb.html"],
            &["ok.md", "-t", "html", "-o", "include\x0cfoo.mk"],
            &["ok.md", "-t", "html", "-o", "define\x0bX"],
            &["ok.md", "-t", "html", "-o", "\x0binclude b.html"],
        ]);
        for name in ["a\x0bb.md", "a\x0cb.md"] {
            work.write(name, "# Control\n");
        }
        runs.extend([
            &["a\x0bb.md", "-o", "out.html"][..],
            &["a\x0cb.md", "-o", "out.html"],
        ]);
    }
    for args in runs {
        let output = work.run(&[args, &["--depfile", "out.d"]].concat());
        assert!(!output.status.success(), "{args:?}");
        for name in ["out.html", "a.html", "out.d"] {
            assert_eq!(work.text(name), "old\n", "{args:?}: {name}");
        }
        for name in [
            "b.txt",
            "x;y.html",
            "media",
            ".PHONY",
            "a\tb.html",
            "lib(a.html",
            "b.html)",
            "include\x0cfoo.mk",
            "define\x0bX",
            "\x0binclude b.html",
        ] {
            assert!(!work.exists(name), "{args:?}: {name}");
        }
    }
    let output = work.run(&["a=b.md", "-o", "out.html", "--depfile", "out.d"]);
    assert_eq!(output.status.code(), Some(6));
    assert!(
        stderr(&output).contains(
            "cannot write the path \"a=b.md\", because GNU Make reads this name in another way."
        ),
        "{}",
        stderr(&output)
    );
}

#[cfg(unix)]
#[test]
fn a_depfile_that_cannot_be_written_leaves_each_output_as_it_was() {
    use std::os::unix::fs::PermissionsExt as _;
    let work = Work::new("locked");
    work.write("doc.md", "# Doc\n");
    work.write("out.html", "old\n");
    work.write("locked/keep", "");
    let locked = work.0.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let writable = fs::write(locked.join("probe"), "").is_ok();
    let output = work.run(&["doc.md", "-o", "out.html", "--depfile", "locked/out.d"]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        eprintln!("skipped: this user can write a read-only folder");
        return;
    }
    assert!(!output.status.success());
    assert_eq!(work.text("out.html"), "old\n");
    let mut names: Vec<_> = fs::read_dir(&work.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["data", "doc.md", "locked", "out.html"]);
    assert!(!work.exists("locked/out.d"));
}

#[cfg(unix)]
#[test]
fn the_sandbox_rule_keeps_a_symbolic_link_as_the_run_named_it() {
    let work = Work::new("link");
    let outside = Work::new("link-target");
    outside.write("real.md", "# Real\n");
    std::os::unix::fs::symlink(outside.0.join("real.md"), work.0.join("link.md")).unwrap();
    assert_eq!(
        work.rule(&[
            "link.md",
            "--sandbox",
            "-o",
            "out.html",
            "--depfile",
            "out.d"
        ]),
        "out.html: link.md\n"
    );
    assert_eq!(
        work.rule(&["link.md", "-o", "out.html", "--depfile", "out.d"]),
        format!("out.html: {}/real.md\n", rule_path(&outside.0))
    );
}

#[cfg(unix)]
#[test]
fn an_external_pdf_engine_run_names_each_file_that_the_run_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let work = Work::new("engine");
    work.write("doc.md", "# Doc\n\n![A pixel](pic.png)\n");
    fs::write(work.0.join("pic.png"), PIXEL_PNG).unwrap();
    work.write(
        "bin/weasyprint",
        &tool_path::sh_script("for last; do :; done\nprintf '%%PDF-1.4\\n' > \"$last\"\n"),
    );
    let engine = work.0.join("bin/weasyprint");
    fs::set_permissions(&engine, fs::Permissions::from_mode(0o755)).unwrap();
    let path = tool_path::with_tools(&work.0.join("bin"), &[]);
    let output = work.run_in(
        &work.0,
        &[
            "doc.md",
            "--pdf-engine",
            "weasyprint",
            "-o",
            "out.pdf",
            "--depfile",
            "out.d",
        ],
        |command| {
            command.env("PATH", &path);
        },
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(work.text("out.pdf"), "%PDF-1.4\n");
    assert_eq!(work.text("out.d"), "out.pdf: doc.md pic.png\n");
}

#[cfg(feature = "lua")]
#[test]
fn each_lua_script_that_the_run_loads_is_a_prerequisite() {
    let work = Work::new("lua-scripts");
    work.write("data/init.lua", "-- init\n");
    work.write(
        "reader.lua",
        "function Reader(input)\n  return pandoc.Pandoc({pandoc.Para({pandoc.Str(tostring(input))})})\nend\n",
    );
    work.write(
        "writer.lua",
        "function Writer(doc, opts)\n  return pandoc.write(doc, \"html\")\nend\n",
    );
    work.write("doc.txt", "text\n");
    assert_eq!(
        work.rule(&[
            "-f",
            "reader.lua",
            "doc.txt",
            "-t",
            "writer.lua",
            "-o",
            "out.html",
            "--depfile",
            "out.d",
        ]),
        "out.html: data/init.lua doc.txt reader.lua writer.lua\n"
    );
}

#[cfg(all(unix, feature = "lua"))]
#[test]
fn a_file_that_a_lua_filter_reads_through_weavon_is_a_prerequisite() {
    use std::os::unix::fs::PermissionsExt as _;
    let work = Work::new("lua-reads");
    work.write("doc.md", "---\nbibliography: refs.bib\n---\nText [@key].\n");
    work.write(
        "refs.bib",
        "@book{key, title={A}, author={B, C}, year={2000}}\n",
    );
    work.write("pass.sh", &tool_path::sh_script("cat\n"));
    fs::set_permissions(work.0.join("pass.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    work.write(
        "run.lua",
        "function Pandoc(doc)\n\
         \x20 doc = pandoc.utils.run_json_filter(doc, \"./pass.sh\")\n\
         \x20 pandoc.system.with_temporary_directory(\"probe\", function(dir)\n\
         \x20   local file = io.open(dir .. \"/t.txt\", \"w\")\n\
         \x20   file:write(\"x\")\n\
         \x20   file:close()\n\
         \x20   pandoc.mediabag.fetch(dir .. \"/t.txt\")\n\
         \x20 end)\n\
         \x20 return pandoc.utils.citeproc(doc)\n\
         end\n",
    );
    assert_eq!(
        work.rule(&[
            "doc.md",
            "-L",
            "run.lua",
            "-o",
            "out.html",
            "--depfile",
            "out.d"
        ]),
        "out.html: doc.md pass.sh refs.bib run.lua\n"
    );
}

#[cfg(unix)]
#[test]
fn a_filter_found_on_the_path_is_a_prerequisite() {
    use std::os::unix::fs::PermissionsExt as _;
    let work = Work::new("path-filter");
    work.write("doc.md", "# Doc\n");
    work.write("bin/passthrough", &tool_path::sh_script("cat\n"));
    let filter = work.0.join("bin/passthrough");
    fs::set_permissions(&filter, fs::Permissions::from_mode(0o755)).unwrap();
    let path = tool_path::with_tools(&work.0.join("bin"), &["cat"]);
    let output = work.run_in(
        &work.0,
        &[
            "doc.md",
            "--filter",
            "passthrough",
            "-o",
            "out.html",
            "--depfile",
            "out.d",
        ],
        |command| {
            command.env("PATH", &path);
        },
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(work.text("out.d"), "out.html: bin/passthrough doc.md\n");
}

#[cfg(unix)]
fn has_gnu_make() -> bool {
    let found = Command::new("make")
        .arg("--version")
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).starts_with("GNU Make"));
    if !found {
        eprintln!("skipped: GNU Make is not installed");
    }
    found
}

#[cfg(unix)]
fn set_time(work: &Work, name: &str, time: std::time::SystemTime) {
    let file = fs::File::options()
        .write(true)
        .open(work.0.join(name))
        .unwrap();
    file.set_modified(time).unwrap();
}

/// Runs `make -q GOAL`, which exits 0 when the goal is newer than each
/// prerequisite, 1 when a prerequisite is newer, and 2 on an error.
#[cfg(unix)]
fn make_question(work: &Work, goal: &str) -> Output {
    Command::new("make")
        .args(["-q", goal])
        .current_dir(&work.0)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn gnu_make_reads_each_prerequisite_of_the_rule() {
    if !has_gnu_make() {
        return;
    }
    let work = Work::new("make");
    let names = [
        "a b.md",
        "a#b.md",
        "a$b.md",
        "a\tb.md",
        r"a\b.md",
        r"a\ b.md",
        "100%.md",
        "~/x.md",
        "a(b).md",
        "a(b)/c.md",
    ];
    for name in names {
        work.write(name, "Text.\n");
    }
    work.write("Makefile", "include out.d\nout.html:\n\t@echo rebuild\n");
    let mut args = names.to_vec();
    args.extend(["-o", "out.html", "--depfile", "out.d"]);
    work.rule(&args);
    let built = fs::metadata(work.0.join("out.html"))
        .unwrap()
        .modified()
        .unwrap();
    let age = std::time::Duration::from_secs(60);
    for name in names {
        set_time(&work, name, built - age);
    }
    let fresh = make_question(&work, "out.html");
    assert_eq!(fresh.status.code(), Some(0), "{}", stderr(&fresh));
    for name in names {
        set_time(&work, name, built + age);
        let stale = make_question(&work, "out.html");
        assert_eq!(stale.status.code(), Some(1), "{name:?}: {}", stderr(&stale));
        set_time(&work, name, built - age);
    }
}

#[cfg(unix)]
#[test]
fn gnu_make_reads_each_target_of_the_rule() {
    if !has_gnu_make() {
        return;
    }
    let work = Work::new("make-targets");
    work.write("doc.md", "# Doc\n\n$(info INJECTED)\n");
    work.write("~/keep", "");
    work.rule(&[
        "doc.md",
        "-t",
        "html",
        "-o",
        "-include",
        "-o",
        "100%.html",
        "-o",
        "~/a.html",
        "-o",
        "./~/b.html",
        "-o",
        ".//.///~/c.html",
        "--depfile",
        "out.d",
    ]);
    let rule = work.text("out.d");
    let (head, _) = rule.split_once(": doc.md").unwrap();
    work.write(
        "Makefile",
        &format!("include out.d\n{head}:\n\t@echo rebuild\n"),
    );
    let home = ["a", "b", "c"].map(|name| format!("{}/~/{name}.html", rule_path(&work.0)));
    let mut goals = vec!["./-include", "100%.html"];
    goals.extend(home.iter().map(String::as_str));
    let built = fs::metadata(work.0.join("100%.html"))
        .unwrap()
        .modified()
        .unwrap();
    let age = std::time::Duration::from_secs(60);
    for (time, code) in [(built - age, 0), (built + age, 1)] {
        set_time(&work, "doc.md", time);
        for goal in &goals {
            let output = make_question(&work, goal);
            let shown = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                stderr(&output)
            );
            assert_eq!(output.status.code(), Some(code), "{rule}{goal}: {shown}");
            assert!(!shown.contains("INJECTED"), "{rule}{goal}: {shown}");
        }
    }
}
