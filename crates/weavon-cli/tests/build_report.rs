//! `weavon build` makes a PDF, a Word document, a website and an EPUB of
//! one report from Markdown, CSV and SVG files in one run.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "a failed program start, file read or archive entry stops the test"
)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use weavon_archive::zip::{Archive, ArchiveLimits};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

const REPORT: &str =
    "---\ntitle: Quarterly report\n---\n# Summary\n\nSales rose in the third quarter.\n";
const SALES: &str = "Region,Sales\nNorth,10\nSouth,20\n";
const CHART: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"50\"><rect width=\"100\" height=\"50\" fill=\"#36c\"/></svg>\n";

const FORMAT_FILTER: &str = "function Table(table)
  if FORMAT == 'html' then return {} end
end
function Pandoc(doc)
  doc.blocks:insert(pandoc.Para{pandoc.Str('only-' .. FORMAT)})
  return doc
end
";

struct Work(PathBuf);

impl Work {
    fn report(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weavon-build-report-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let work = Self(dir);
        work.write("report.md", REPORT);
        work.write("sales.csv", SALES);
        work.write("chart.svg", CHART);
        work.write("format.lua", FORMAT_FILTER);
        work
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(WEAVON)
            .current_dir(&self.0)
            .args(args)
            .env("SOURCE_DATE_EPOCH", "1700000000")
            .env("HOME", self.0.join(".home"))
            .env("XDG_STATE_HOME", self.0.join(".state"))
            .env_remove("WEAVON_COMPAT")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    }

    fn build(&self, extra: &[&str]) -> Output {
        let mut args = vec![
            "build",
            "--no-config",
            "--target",
            "pdf,docx,html,epub",
            "--cache-dir",
            "cache",
            "--diagnostics=json",
        ];
        args.extend(extra);
        args.extend(["report.md", "sales.csv", "chart.svg"]);
        let run = self.run(&args);
        assert!(run.status.success(), "{}", stderr(&run));
        run
    }

    fn plain(&self, name: &str) -> String {
        let run = self.run(&["--no-config", name, "-t", "plain"]);
        assert!(run.status.success(), "{name}: {}", stderr(&run));
        String::from_utf8(run.stdout).unwrap()
    }

    fn entry(&self, archive: &str, name: &str) -> Option<Vec<u8>> {
        let bytes = self.read(archive);
        let mut zip = Archive::open(&bytes, ArchiveLimits::default()).unwrap();
        zip.read(name).unwrap()
    }

    fn entry_with_suffix(&self, archive: &str, suffix: &str) -> Vec<u8> {
        let bytes = self.read(archive);
        let mut zip = Archive::open(&bytes, ArchiveLimits::default()).unwrap();
        let name = zip
            .entry_names()
            .into_iter()
            .find(|name| name.ends_with(suffix))
            .map(str::to_owned)
            .unwrap_or_else(|| panic!("{archive} has no {suffix} entry"));
        zip.read(&name).unwrap().unwrap()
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

fn utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

#[test]
fn one_run_builds_each_output_of_a_report_from_markdown_csv_and_svg() {
    let work = Work::report("four");
    let run = work.build(&[]);
    assert!(
        !stderr(&run).contains("W_PDF_RAW_HTML_IGNORED"),
        "{}",
        stderr(&run)
    );

    let pdf = work.read("dist/book.pdf");
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(pdf.trim_ascii_end().ends_with(b"%%EOF"));
    let pages = String::from_utf8_lossy(&pdf);
    assert!(
        pages.contains("/Type /Pages /Kids [5 0 R] /Count 1"),
        "{pages}"
    );
    let text = work.plain("dist/book.pdf");
    for expected in ["Sales rose in the third quarter.", "North", "20", "[chart]"] {
        assert!(
            text.contains(expected),
            "book.pdf has no {expected}: {text}"
        );
    }

    let document = utf8(work.entry("dist/book.docx", "word/document.xml").unwrap());
    for expected in ["Sales rose in the third quarter.", "North", "<pic:pic"] {
        assert!(document.contains(expected), "book.docx: {document}");
    }
    assert_eq!(
        work.entry_with_suffix("dist/book.docx", ".svg"),
        CHART.as_bytes()
    );

    let html = utf8(work.read("dist/index.html"));
    assert!(html.trim_end().ends_with("</html>"), "{html}");
    assert!(html.contains("<td>North</td>"), "{html}");
    assert!(
        html.contains("<img src=\"chart.svg\" alt=\"chart\" />"),
        "{html}"
    );
    assert!(!html.contains("<svg"), "{html}");
    assert_eq!(work.read("dist/chart.svg"), CHART.as_bytes());

    let container = utf8(
        work.entry("dist/book.epub", "META-INF/container.xml")
            .unwrap(),
    );
    assert!(container.contains("full-path="), "{container}");
    assert_eq!(
        work.entry("dist/book.epub", "mimetype").unwrap(),
        b"application/epub+zip"
    );
    assert_eq!(
        work.entry_with_suffix("dist/book.epub", ".svg"),
        CHART.as_bytes()
    );
    let epub = work.plain("dist/book.epub");
    for expected in ["Sales rose in the third quarter.", "North", "[chart]"] {
        assert!(
            epub.contains(expected),
            "book.epub has no {expected}: {epub}"
        );
    }
}

#[test]
fn each_text_chapter_is_parsed_one_time_for_all_targets() {
    let work = Work::report("parses");
    let first = utf8(work.build(&[]).stdout);
    assert!(
        first.contains("\"total\":4") && first.contains("\"ast\":{\"hits\":0,\"misses\":2}"),
        "{first}"
    );
    let again = utf8(work.build(&[]).stdout);
    assert!(
        again.contains("\"ast\":{\"hits\":2,\"misses\":0}"),
        "{again}"
    );
}

#[test]
fn a_filter_change_for_one_target_stays_in_that_target() {
    let work = Work::report("filters");
    work.build(&["--lua-filter", "format.lua"]);
    let outputs = [
        ("dist/book.pdf", "latex"),
        ("dist/book.docx", "docx"),
        ("dist/index.html", "html"),
        ("dist/book.epub", "epub"),
    ];
    for (name, format) in outputs {
        let text = work.plain(name);
        let own = format!("only-{format}");
        assert_eq!(text.matches("only-").count(), 1, "{name}: {text}");
        assert!(text.contains(&own), "{name}: {text}");
        assert_eq!(text.contains("North"), format != "html", "{name}: {text}");
    }
}
