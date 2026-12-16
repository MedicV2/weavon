//! A native command line with more than one `-o` reads the inputs one time
//! and writes each output.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed program start or file read stops the test"
)]

mod child_stdin;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

const PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

const FORMAT_FILTER: &str = "function Pandoc(doc)
  io.stderr:write('FILTER ', FORMAT, '\\n')
  doc.blocks:insert(pandoc.Para{pandoc.Str('only-' .. FORMAT)})
  return doc
end
";

const COUNTING_READER: &str = "function Reader(input, opts)
  local log = io.open('parses.log', 'a')
  log:write('parse\\n')
  log:close()
  return pandoc.Pandoc({pandoc.Para({pandoc.Str('counted')})})
end
";

struct Work(PathBuf);

impl Work {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weavon-multi-output-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).unwrap();
        Self(dir)
    }

    fn paper(label: &str, main: &str, chapter: &str) -> Self {
        let work = Self::new(label);
        work.write(
            main,
            format!(
                "# Paper\n\nIntro cites [@knuth].\n\n::: {{.include file=\"{chapter}\"}}\n:::\n\n![A pixel](pixel.png)\n"
            )
            .as_bytes(),
        );
        work.write(chapter, b"Included chapter text.\n");
        work.write(
            "refs.bib",
            b"@book{knuth, author={Donald Knuth}, title={The Art}, year={1968}, publisher={AW}}\n",
        );
        work.write("meta.yaml", b"title: Meta Title\n");
        work.write("pixel.png", PIXEL_PNG);
        work.write("format.lua", FORMAT_FILTER.as_bytes());
        work
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        fs::write(self.0.join(name), bytes).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8(self.read(name))
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn exists(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_stdin(args, b"")
    }

    fn run_with_stdin(&self, args: &[&str], stdin: &[u8]) -> Output {
        let mut child = Command::new(WEAVON)
            .current_dir(&self.0)
            .args(["--data-dir", "data"])
            .args(args)
            .env("SOURCE_DATE_EPOCH", "1700000000")
            .env_remove("WEAVON_COMPAT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child_stdin::write(child.stdin.take().unwrap(), stdin);
        child.wait_with_output().unwrap()
    }

    fn plain(&self, name: &str) -> String {
        let output = self.run(&[name, "-t", "plain"]);
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        String::from_utf8(output.stdout).unwrap()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const PAPER_OPTIONS: [&str; 11] = [
    "--no-config",
    "-f",
    "markdown+x_include",
    "paper.md",
    "--citeproc",
    "--bibliography",
    "refs.bib",
    "--metadata-file",
    "meta.yaml",
    "-L",
    "format.lua",
];

fn paper_run(work: &Work, outputs: &[&str]) -> Output {
    let args: Vec<&str> = PAPER_OPTIONS
        .iter()
        .copied()
        .chain(outputs.iter().flat_map(|output| ["-o", output]))
        .collect();
    work.run(&args)
}

#[test]
fn each_output_of_one_read_equals_the_output_of_its_own_run() {
    let work = Work::paper("same", "paper.md", "chapter.md");
    let fan_out = paper_run(&work, &["a.html", "b.docx", "c.pdf"]);
    assert!(fan_out.status.success(), "{}", stderr(&fan_out));
    let filter_runs = stderr(&fan_out)
        .lines()
        .filter(|line| line.starts_with("FILTER "))
        .count();
    assert_eq!(filter_runs, 3, "the filter runs one time for each output");
    for (shared, single) in [
        ("a.html", "one.html"),
        ("b.docx", "one.docx"),
        ("c.pdf", "one.pdf"),
    ] {
        let run = paper_run(&work, &[single]);
        assert!(run.status.success(), "{single}: {}", stderr(&run));
        assert!(
            work.read(shared) == work.read(single),
            "{shared} differs from {single}"
        );
    }
    for (name, own) in [("a.html", "only-html"), ("b.docx", "only-docx")] {
        let text = work.plain(name);
        assert!(text.contains("Included chapter text."), "{name}: {text}");
        assert!(text.contains("Knuth"), "{name}: {text}");
        assert!(text.contains(own), "{name}: {text}");
        assert_eq!(text.matches("only-").count(), 1, "{name}: {text}");
    }
    let pdf = work.plain("c.pdf");
    assert!(pdf.contains("Included chapter text."), "{pdf}");
    assert_eq!(pdf.matches("only-").count(), 1, "{pdf}");
    assert!(
        !pdf.contains("only-html") && !pdf.contains("only-docx"),
        "{pdf}"
    );
}

fn counted_parses(label: &str, outputs: &[&str]) -> (Work, usize) {
    let work = Work::new(label);
    work.write("count.lua", COUNTING_READER.as_bytes());
    work.write("in.txt", b"anything\n");
    let mut args = vec!["--no-config", "-f", "count.lua", "in.txt"];
    args.extend(outputs.iter().flat_map(|output| ["-o", output]));
    let run = work.run(&args);
    assert!(run.status.success(), "{}", stderr(&run));
    let parses = String::from_utf8(work.read("parses.log"))
        .unwrap()
        .lines()
        .count();
    (work, parses)
}

#[test]
fn outputs_with_the_same_reader_setup_share_one_parse() {
    let (work, parses) = counted_parses("parses", &["a.html", "b.docx", "c.md"]);
    assert_eq!(parses, 1);
    assert!(work.plain("b.docx").contains("counted"));
    assert_eq!(work.text("c.md"), "counted\n");
}

#[test]
fn a_custom_reader_parses_again_for_a_standalone_output() {
    let (_work, parses) = counted_parses("standalone", &["a.html", "b.pdf"]);
    assert_eq!(parses, 2);
}

#[test]
fn standard_input_is_read_one_time_for_all_outputs() {
    let work = Work::new("stdin");
    let run = work.run_with_stdin(
        &[
            "--no-config",
            "-f",
            "markdown",
            "-o",
            "a.html",
            "-o",
            "b.docx",
            "-o",
            "c.md",
        ],
        b"# Title\n\nFrom standard input.\n",
    );
    assert!(run.status.success(), "{}", stderr(&run));
    for name in ["a.html", "b.docx", "c.md"] {
        assert!(work.plain(name).contains("From standard input."), "{name}");
    }
}

#[test]
fn a_notebook_on_standard_input_cannot_feed_outputs_of_two_formats() {
    let work = Work::new("notebook");
    let notebook = br#"{"cells":[],"metadata":{},"nbformat":4,"nbformat_minor":5}"#;
    let run = work.run_with_stdin(
        &["--no-config", "-f", "ipynb", "-o", "n.html", "-o", "n.tex"],
        notebook,
    );
    assert_eq!(run.status.code(), Some(6), "{}", stderr(&run));
    assert!(
        stderr(&run).contains("Give the input as a file."),
        "{}",
        stderr(&run)
    );
    assert!(!work.exists("n.html") && !work.exists("n.tex"));
}

#[test]
fn compat_mode_keeps_the_last_output() {
    let work = Work::new("compat");
    work.write("in.md", b"Text.\n");
    let run = work.run(&[
        "--compat=pandoc-3.14",
        "in.md",
        "-o",
        "first.html",
        "-o",
        "second.html",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(!work.exists("first.html"));
    assert_eq!(work.text("second.html"), "<p>Text.</p>\n");
}

#[test]
fn a_wrong_list_of_outputs_is_refused_before_any_write() {
    let work = Work::new("refused");
    work.write("in.md", b"Text.\n");
    fs::create_dir(work.0.join("folder.html")).unwrap();
    let too_many: Vec<String> = (0..17).map(|index| format!("o{index}.html")).collect();
    let mut cap = vec!["in.md"];
    cap.extend(too_many.iter().flat_map(|output| ["-o", output.as_str()]));
    let cases: [(&[&str], &str); 14] = [
        (
            &["in.md", "-o", "a.html", "-o", "a.html"],
            "the output a.html is given two times",
        ),
        (
            &["-t", "html", "in.md", "-o", "b.html", "-o", "missing/"],
            "the output missing/ ends with a path separator",
        ),
        (
            &["in.md", "-o", "a.html", "-o", "./a.html"],
            "the output ./a.html is given two times",
        ),
        (
            &["in.md", "-o", "-", "-o", "a.html"],
            "the output - is standard output",
        ),
        (
            &["in.md", "-o", "-", "-o", "-"],
            "the output - is standard output",
        ),
        (
            &["in.md", "-o", "a.html", "-o", "b.zzz"],
            "the output b.zzz has an extension that names no format",
        ),
        (
            &["in.md", "-o", "a.html", "-o", "in.md"],
            "the output in.md is an input file",
        ),
        (
            &["in.md", "-o", "a.html", "-o", "sub/../in.md"],
            "the output sub/../in.md is an input file",
        ),
        (
            &["in.md", "-o", "out/a.html", "-o", "out/sub/../a.html"],
            "the output out/sub/../a.html is given two times",
        ),
        (
            &["in.md", "-o", "a.html", "-o", "folder.html"],
            "the output folder.html is a folder",
        ),
        (
            &["-t", "html", "in.md", "-o", "a.html", "-o", ""],
            "give a file name to each -o",
        ),
        (
            &["in.md", "-o", "a.html", "--log", "a.html"],
            "--log a.html is an output",
        ),
        (
            &["in.md", "-o", "b.md", "-o", "a.html", "--log", "./a.html"],
            "--log ./a.html is an output",
        ),
        (&cap, "give 16 outputs or fewer"),
    ];
    for (args, message) in cases {
        let mut args = args.to_vec();
        args.insert(0, "--no-config");
        let run = work.run(&args);
        assert_eq!(run.status.code(), Some(6), "{args:?}: {}", stderr(&run));
        assert!(stderr(&run).contains(message), "{args:?}: {}", stderr(&run));
        assert!(run.stdout.is_empty(), "{args:?}");
        for name in [
            "a.html", "b.html", "b.md", "missing", "o0.html", "out", "sub",
        ] {
            assert!(!work.exists(name), "{args:?}: {name}");
        }
        assert_eq!(work.read("in.md"), b"Text.\n");
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn outputs_that_differ_only_in_case_are_one_file() {
    let work = Work::new("case");
    work.write("In.md", b"Text.\n");
    for args in [
        ["In.md", "-o", "A.html", "-o", "a.html"],
        ["In.md", "-o", "b.html", "-o", "in.md"],
    ] {
        let mut args = args.to_vec();
        args.insert(0, "--no-config");
        let run = work.run(&args);
        assert_eq!(run.status.code(), Some(6), "{args:?}: {}", stderr(&run));
        assert!(!work.exists("b.html") && !work.exists("A.html"), "{args:?}");
        assert_eq!(work.read("In.md"), b"Text.\n");
    }
}

const DIAGRAM: &[u8] = b"# Flow\n\n```mermaid\nflowchart LR\n  X --> Y\n```\n";

#[test]
fn a_failed_output_writes_no_file_of_any_output() {
    let work = Work::new("failed");
    work.write("in.md", DIAGRAM);
    work.write(
        "fail.lua",
        b"function Pandoc(doc) if FORMAT == 'html' then error('stop') end end\n",
    );
    work.write("a.html", b"old\n");
    work.write("file.txt", b"a file\n");
    let cases: [&[&str]; 4] = [
        &["in.md", "-L", "missing.lua", "-o", "a.html", "-o", "b.docx"],
        &["in.md", "-L", "fail.lua", "-o", "t/out.tex", "-o", "b.html"],
        &["in.md", "-o", "a.html", "-o", "file.txt/b.html"],
        &[
            "in.md",
            "-t",
            "chunkedhtml",
            "-o",
            "chunks",
            "-o",
            "file.txt",
        ],
    ];
    for args in cases {
        let mut args = args.to_vec();
        args.splice(0..0, ["--no-config", "-f", "markdown+x_diagrams"]);
        let run = work.run(&args);
        assert!(!run.status.success(), "{args:?}");
        assert_eq!(work.read("a.html"), b"old\n", "{args:?}");
        assert_eq!(work.read("file.txt"), b"a file\n", "{args:?}");
        for name in ["b.docx", "b.html", "chunks", "t"] {
            assert!(!work.exists(name), "{args:?}: {name}");
        }
        assert_no_temporary_files(&work);
    }
}

#[test]
fn each_output_gets_the_media_of_its_own_run() {
    let work = Work::new("media");
    work.write("d.md", DIAGRAM);
    work.write("pixel.png", PIXEL_PNG);
    work.write(
        "p.md",
        b"![A pixel](pixel.png)\n\n```mermaid\nflowchart LR\n  X --> Y\n```\n",
    );
    let run = work.run(&[
        "--no-config",
        "-f",
        "markdown+x_diagrams",
        "d.md",
        "-o",
        "a/out.tex",
        "-o",
        "b/out.tex",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert_eq!(work.read("a/out.tex"), work.read("b/out.tex"));
    let media = |dir: &str| -> Vec<String> {
        fs::read_dir(work.0.join(dir).join("media"))
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .filter(|name| name.starts_with("diagram-"))
                    .collect()
            })
            .unwrap_or_default()
    };
    assert!(!media("a").is_empty());
    assert_eq!(media("a"), media("b"));

    let run = work.run(&[
        "--no-config",
        "-f",
        "markdown+x_diagrams",
        "p.md",
        "--extract-media=imgs",
        "-o",
        "out.tex",
        "-o",
        "out.html",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(work.exists("imgs/pixel.png") && !work.exists("imgs/imgs"));
}

#[test]
fn a_filter_change_to_the_media_stays_in_its_own_output() {
    let work = Work::new("mediabag");
    work.write("pixel.png", PIXEL_PNG);
    work.write("src.md", b"Text.\n\n![A pixel](pixel.png)\n");
    work.write(
        "bag.lua",
        b"function Pandoc(doc)
  if FORMAT == 'html' then
    for _, item in ipairs(pandoc.mediabag.list()) do pandoc.mediabag.delete(item.path) end
  end
end
",
    );
    let run = work.run(&["--no-config", "src.md", "-o", "in.docx"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let options = ["--no-config", "in.docx", "-L", "bag.lua"];
    let run = work.run(&[&options[..], &["-o", "m.html", "-o", "m.epub"]].concat());
    assert!(run.status.success(), "{}", stderr(&run));
    let run = work.run(&[&options[..], &["-o", "s.epub"]].concat());
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(work.read("m.epub") == work.read("s.epub"));
}

#[test]
fn a_filter_of_a_later_output_sees_the_state_of_its_own_run() {
    let work = Work::new("state");
    work.write("x.md", b"Text.\n");
    work.write(
        "state.lua",
        b"function Pandoc(doc)
  io.stderr:write('LOG ', FORMAT, ' ', #PANDOC_STATE.log, '\\n')
  pandoc.log.warn('from ' .. FORMAT)
  local label = pandoc.utils.stringify(pandoc.read('\\\\figurename', 'latex').blocks)
  doc.blocks:insert(pandoc.Para{pandoc.Str(FORMAT .. ':' .. label)})
  if FORMAT == 'html' then doc.meta.lang = 'de' end
  return doc
end
",
    );
    let options = ["--no-config", "x.md", "-L", "state.lua"];
    let run = work.run(
        &[
            &options[..],
            &["-o", "m.html", "-o", "m.md", "--log", "log.json"],
        ]
        .concat(),
    );
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(
        stderr(&run).lines().any(|line| line == "LOG markdown 0"),
        "{}",
        stderr(&run)
    );
    let single = work.run(&[&options[..], &["-o", "s.md"]].concat());
    assert!(single.status.success(), "{}", stderr(&single));
    assert_eq!(work.text("m.md"), "Text.\n\nmarkdown:Figure\n");
    assert_eq!(work.read("m.md"), work.read("s.md"));
    let log = work.text("log.json");
    assert!(
        log.contains("from html") && log.contains("from markdown"),
        "{log}"
    );
}

const LOG_FILTER: &[u8] = b"function Pandoc(doc)
  local loaded, duplicate = 0, 0
  for _, entry in ipairs(PANDOC_STATE.log) do
    if entry.message:match('header%.html') then loaded = loaded + 1 end
    if entry.message:match('Duplicate link') then duplicate = duplicate + 1 end
  end
  io.stderr:write('SEEN ', FORMAT, ' ', loaded, ' ', duplicate, '\\n')
  pandoc.log.warn('from ' .. FORMAT)
end
";

fn seen(run: &Output) -> Vec<String> {
    stderr(run)
        .lines()
        .filter(|line| line.starts_with("SEEN "))
        .map(str::to_owned)
        .collect()
}

fn logged(work: &Work, name: &str) -> Vec<String> {
    let log: Vec<serde_json::Value> = serde_json::from_slice(&work.read(name)).unwrap();
    log.iter()
        .filter_map(|entry| match entry["type"].as_str()? {
            "ScriptingWarning" => entry["message"].as_str(),
            kind @ ("LoadedResource" | "DuplicateLinkReference") => Some(kind),
            _ => None,
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn each_output_logs_only_its_own_messages_in_output_order() {
    let work = Work::new("log");
    work.write("header.html", b"<meta name=\"x\" content=\"y\">\n");
    work.write("x.md", b"Text.\n\n[a]: /x\n[a]: /y\n");
    work.write("log.lua", LOG_FILTER);
    let options = ["--no-config", "-H", "header.html", "-L", "log.lua"];
    let outputs = ["x.md", "-o", "m.html", "-o", "m.md", "--log", "m.json"];
    let run = work.run(&[&options[..], &outputs].concat());
    assert!(run.status.success(), "{}", stderr(&run));
    assert_eq!(seen(&run), ["SEEN html 1 1", "SEEN markdown 1 1"]);
    assert_eq!(
        logged(&work, "m.json"),
        [
            "LoadedResource",
            "DuplicateLinkReference",
            "from html",
            "LoadedResource",
            "from markdown"
        ]
    );

    let run = work.run(&["--no-config", "x.md", "-o", "in.docx"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let outputs = [
        "in.docx", "-o", "n.docx", "-o", "n.html", "-o", "n.md", "--log", "n.json",
    ];
    let run = work.run(&[&options[..], &outputs].concat());
    assert!(run.status.success(), "{}", stderr(&run));
    assert_eq!(
        seen(&run),
        ["SEEN docx 1 0", "SEEN html 1 0", "SEEN markdown 1 0"]
    );
    assert_eq!(
        logged(&work, "n.json"),
        [
            "LoadedResource",
            "from docx",
            "LoadedResource",
            "from html",
            "LoadedResource",
            "from markdown"
        ]
    );
}

#[test]
fn extracted_media_reaches_each_output_that_embeds_it() {
    let work = Work::new("extract");
    work.write("pixel.png", PIXEL_PNG);
    work.write("p.md", b"![A pixel](pixel.png)\n");
    work.write(
        "d.md",
        b"![A pixel](pixel.png)\n\n```mermaid\nflowchart LR\n  X --> Y\n```\n",
    );
    let options = [
        "--no-config",
        "-f",
        "markdown+x_diagrams",
        "--extract-media=imgs",
        "--embed-resources",
    ];
    for (input, outputs) in [
        ("p.md", &["m.html", "m.docx", "m.pdf"][..]),
        ("d.md", &["n.tex", "n.html"]),
    ] {
        let mut args = options.to_vec();
        args.push(input);
        args.extend(outputs.iter().flat_map(|output| ["-o", output]));
        let run = work.run(&args);
        assert!(run.status.success(), "{}", stderr(&run));
        assert_eq!(work.read("imgs/pixel.png"), PIXEL_PNG);
        assert!(!work.exists("imgs/imgs"), "{input}");
        for shared in outputs {
            let single = format!("single-{shared}");
            let run = work.run(&[&options[..], &[input, "-o", &single]].concat());
            assert!(run.status.success(), "{single}: {}", stderr(&run));
            assert!(work.read(shared) == work.read(&single), "{shared}");
        }
    }
}

#[test]
fn an_untrusted_profile_cannot_choose_the_pdf_engine_through_a_later_output() {
    let work = Work::new("profile");
    work.write("weavon.yaml", b"profiles:\n  paper:\n    to: latex\n");
    work.write("report.md", b"Text.\n");
    let profile = ["report.md", "--profile", "paper"];
    let run = work.run(&[&profile[..], &["-o", "report.html", "-o", "report.pdf"]].concat());
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(
        stderr(&run).contains("weavon.yaml: 'to' needs trust and was skipped"),
        "{}",
        stderr(&run)
    );
    let single = work.run(&[&profile[..], &["-o", "single.pdf"]].concat());
    assert!(single.status.success(), "{}", stderr(&single));
    assert!(work.read("report.pdf") == work.read("single.pdf"));
    assert_eq!(work.text("report.html"), "<p>Text.</p>\n");
}

#[test]
fn a_t2t_outfile_macro_names_the_output_of_its_own_run() {
    let work = Work::new("t2t");
    work.write("doc.t2t", b"\nOut %%outfile here\n");
    let run = work.run(&["--no-config", "doc.t2t", "-o", "a.html", "-o", "b.md"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert_eq!(work.text("a.html"), "<p>Out a.html here</p>\n");
    assert_eq!(work.text("b.md"), "Out b.md here\n");
}

#[test]
fn an_rst_title_is_read_again_for_a_standalone_output() {
    let work = Work::new("rst");
    work.write(
        "doc.rst",
        b"My Title\n========\n\n:Author: Alice\n\nBody text.\n",
    );
    work.write("inc.md", b"::: {.include file=\"doc.rst\"}\n:::\n");
    for input in [&["doc.rst"][..], &["-f", "markdown+x_include", "inc.md"]] {
        for (first, second) in [("m.pdf", "m.html"), ("n.html", "n.pdf")] {
            let mut args = vec!["--no-config"];
            args.extend(input);
            let run = work.run(&[&args[..], &["-o", first, "-o", second]].concat());
            assert!(run.status.success(), "{}", stderr(&run));
            for shared in [first, second] {
                let single = if shared.ends_with(".pdf") {
                    "s.pdf"
                } else {
                    "s.html"
                };
                let run = work.run(&[&args[..], &["-o", single]].concat());
                assert!(run.status.success(), "{}", stderr(&run));
                assert!(
                    work.read(shared) == work.read(single),
                    "{input:?}: {shared}"
                );
            }
        }
    }
    assert!(work.text("n.html").contains("Alice"));
}

#[test]
fn pandoc_json_on_standard_input_feeds_each_output() {
    let work = Work::new("json");
    work.write("in.md", b"# Title\n\nText.\n");
    let run = work.run(&["--no-config", "in.md", "-o", "in.json"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let json = work.read("in.json");
    let run = work.run_with_stdin(
        &["--no-config", "-f", "json", "-o", "a.json", "-o", "b.html"],
        &json,
    );
    assert!(run.status.success(), "{}", stderr(&run));
    let run = work.run(&["--no-config", "in.json", "-o", "c.json", "-o", "d.html"]);
    assert!(run.status.success(), "{}", stderr(&run));
    for (shared, single) in [
        ("a.json", "s.json"),
        ("b.html", "s.html"),
        ("c.json", "s.json"),
        ("d.html", "s.html"),
    ] {
        let run = work.run(&["--no-config", "in.json", "-o", single]);
        assert!(run.status.success(), "{}", stderr(&run));
        assert!(work.read(shared) == work.read(single), "{shared}");
    }
    assert_eq!(work.read("a.json"), json);
}

#[test]
fn a_defaults_file_cannot_replace_the_last_output() {
    let work = Work::new("defaults");
    work.write("in.md", b"Text.\n");
    work.write("d.yaml", b"output-file: c.html\n");
    let run = work.run(&[
        "--no-config",
        "in.md",
        "-o",
        "a.html",
        "-o",
        "b.md",
        "--defaults",
        "d.yaml",
    ]);
    assert_eq!(run.status.code(), Some(6), "{}", stderr(&run));
    assert!(
        stderr(&run).contains("sets output-file after the last -o"),
        "{}",
        stderr(&run)
    );
    for name in ["a.html", "b.md", "c.html"] {
        assert!(!work.exists(name), "{name}");
    }
    let run = work.run(&[
        "--no-config",
        "in.md",
        "--defaults",
        "d.yaml",
        "-o",
        "a.html",
        "-o",
        "b.md",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(work.exists("a.html") && work.exists("b.md") && !work.exists("c.html"));
}

fn assert_no_temporary_files(work: &Work) {
    let names: Vec<String> = fs::read_dir(&work.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".weavon-"))
        .collect();
    assert!(names.is_empty(), "temporary files stay: {names:?}");
}
