//! Tests of `weavon edit`: the Office operations, the copy and in-place
//! write safety, and compat mode.

#![allow(clippy::unwrap_used, reason = "a fixture error must stop the test")]

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

#[cfg(feature = "office-edit")]
use weavon::shared::sha256_hex;

struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("weavon-edit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let work = Self(dir);
        work.write(
            "doc.md",
            b"# Report\n\nDear {{name}}, the total is due.\n\n| Item | Cost |\n|------|------|\n| Pens | 4 |\n\nNet revenue rose.\n",
        );
        work.ok(&["doc.md", "-o", "doc.docx"]);
        work.write(
            "deck.md",
            b"# First\n\nNet revenue rose.\n\n# Second\n\nCosts fell.\n",
        );
        work.ok(&["deck.md", "-o", "deck.pptx"]);
        work
    }

    #[cfg(feature = "office-edit")]
    fn with_book(name: &str) -> Self {
        let work = Self::new(name);
        let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let kind = "application/vnd.openxmlformats-officedocument.spreadsheetml";
        let text = |at: &str, value: &str| {
            format!(r#"<c r="{at}" t="inlineStr"><is><t>{value}</t></is></c>"#)
        };
        let rows = [("Region", "Sales"), ("North", "12"), ("South", "19")];
        let sheet: String = rows
            .iter()
            .enumerate()
            .map(|(at, (name, value))| {
                let row = at + 1;
                let value = match at {
                    0 => text(&format!("B{row}"), value),
                    _ => format!(r#"<c r="B{row}"><v>{value}</v></c>"#),
                };
                format!(
                    r#"<row r="{row}">{}{value}</row>"#,
                    text(&format!("A{row}"), name)
                )
            })
            .collect();
        let parts = [
            (
                "[Content_Types].xml",
                format!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{kind}.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{kind}.worksheet+xml"/></Types>"#
                ),
            ),
            (
                "_rels/.rels",
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
                ),
            ),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{main}" xmlns:r="{rel}"><sheets><sheet name="Sales" sheetId="1" r:id="rId1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
                ),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(r#"<worksheet xmlns="{main}"><sheetData>{sheet}</sheetData></worksheet>"#),
            ),
        ];
        let mut zip = weavon_archive::zip::ArchiveWriter::new();
        for (name, xml) in parts {
            zip.write_deflated(name, xml.as_bytes()).unwrap();
        }
        work.write("book.xlsx", &zip.finish().unwrap());
        work
    }

    fn write(&self, name: &str, data: &[u8]) {
        fs::write(self.0.join(name), data).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.0.join(name)).unwrap()
    }

    fn exists(&self, name: &str) -> bool {
        self.0.join(name).exists()
    }

    fn run_with(&self, args: &[&str], stdin: &[u8]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
            .current_dir(&self.0)
            .env_remove("WEAVON_COMPAT")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        self.ok_with(args, b"")
    }

    fn ok_with(&self, args: &[&str], stdin: &[u8]) -> String {
        let result = self.run_with(args, stdin);
        assert!(
            result.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn fails(&self, args: &[&str]) -> String {
        self.fails_with(args, b"")
    }

    fn fails_with(&self, args: &[&str], stdin: &[u8]) -> String {
        let result = self.run_with(args, stdin);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty());
        String::from_utf8(result.stderr)
            .unwrap()
            .replace("\r\n", "\n")
    }

    #[cfg(feature = "office-edit")]
    fn plain(&self, name: &str) -> String {
        self.ok(&[name, "-t", "plain"])
    }

    #[cfg(feature = "office-edit")]
    fn leftovers(&self) -> Vec<String> {
        fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp") || name.ends_with(".lock"))
            .collect()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(feature = "office-edit")]
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn compat_mode_reads_edit_as_an_input_file() {
    let work = Work::new("compat");
    work.write("edit", b"Ordinary input\n");
    for compat in ["--compat=pandoc", "--compat=pandoc-3.14"] {
        assert_eq!(
            work.ok(&[compat, "-f", "markdown", "-t", "plain", "edit"]),
            "Ordinary input\n"
        );
    }
    assert_eq!(
        work.ok(&["--help"]).contains("    edit "),
        cfg!(feature = "office-edit")
    );
    assert_eq!(work.ok(&["help", "edit"]), work.ok(&["edit", "--help"]));
}

#[cfg(not(feature = "office-edit"))]
#[test]
fn edit_names_the_feature_that_it_needs() {
    let work = Work::new("feature");
    let doc = work.read("doc.docx");
    let error = work.fails(&[
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net",
        "--replace",
        "Gross",
    ]);
    assert!(error.contains("office-edit"), "{error}");
    assert_eq!(work.read("doc.docx"), doc);
    assert!(!work.exists("doc.edited.docx"));
}

#[cfg(feature = "office-edit")]
#[test]
fn an_edit_writes_a_new_copy_and_never_replaces_a_file() {
    let work = Work::new("copy");
    let doc = work.read("doc.docx");
    let edit = [
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net revenue",
        "--replace",
        "Gross revenue",
    ];
    work.ok(&edit);
    assert_eq!(work.read("doc.docx"), doc);
    assert!(
        work.plain("doc.edited.docx")
            .contains("Gross revenue rose.")
    );
    let edited = work.read("doc.edited.docx");
    assert!(work.fails(&edit).contains("doc.edited.docx exists"));
    assert_eq!(work.read("doc.edited.docx"), edited);
    let mut over_input = edit.to_vec();
    over_input.extend(["-o", "doc.docx"]);
    work.fails(&over_input);
    assert_eq!(work.read("doc.docx"), doc);
    let mut other = edit.to_vec();
    other.extend(["-o", "other.docx"]);
    work.ok(&other);
    assert_eq!(work.read("other.docx"), edited);
    assert_eq!(work.leftovers(), Vec::<String>::new());
}

#[cfg(feature = "office-edit")]
#[test]
fn an_in_place_edit_needs_the_current_sha256_and_keeps_an_undo_copy() {
    let work = Work::new("in-place");
    let doc = work.read("doc.docx");
    let hash = sha256_hex(&doc);
    let stale = "0".repeat(64);
    let edit = [
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net revenue",
        "--replace",
        "Gross revenue",
    ];
    for extra in [
        &["--in-place"][..],
        &["--in-place", "--expect-sha256", &stale],
        &["--in-place", "--expect-sha256", &hash, "-o", "other.docx"],
        &["--expect-sha256", &stale],
    ] {
        let mut args = edit.to_vec();
        args.extend(extra);
        work.fails(&args);
        assert_eq!(work.read("doc.docx"), doc, "{extra:?}");
        assert!(!work.exists("other.docx") && !work.exists("doc.edited.docx"));
        assert!(!work.exists(&format!("doc.{hash}.undo")));
    }
    let mut args = edit.to_vec();
    args.extend(["--in-place", "--expect-sha256", &hash]);
    work.ok(&args);
    assert!(work.plain("doc.docx").contains("Gross revenue rose."));
    assert_eq!(work.read(&format!("doc.{hash}.undo")), doc);
    assert!(!work.exists("doc.edited.docx"));
    let edited = work.read("doc.docx");
    assert!(work.fails(&args).contains("SHA-256"));
    assert_eq!(work.read("doc.docx"), edited);
    assert_eq!(work.leftovers(), Vec::<String>::new());
}

#[cfg(feature = "office-edit")]
#[test]
fn an_in_place_edit_stops_while_another_edit_holds_the_lock() {
    let work = Work::new("lock");
    let doc = work.read("doc.docx");
    let hash = sha256_hex(&doc);
    let args = [
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net",
        "--replace",
        "Gross",
        "--in-place",
        "--expect-sha256",
        &hash,
    ];
    work.write(".doc.docx.weavon.lock", b"held");
    let error = work.fails(&args);
    assert!(error.contains(".doc.docx.weavon.lock"), "{error}");
    assert_eq!(work.read("doc.docx"), doc);
    assert_eq!(work.read(".doc.docx.weavon.lock"), b"held");
    assert!(!work.exists(&format!("doc.{hash}.undo")));
    fs::remove_file(work.0.join(".doc.docx.weavon.lock")).unwrap();
    work.ok(&args);
    assert_eq!(work.read(&format!("doc.{hash}.undo")), doc);
    assert_eq!(work.leftovers(), Vec::<String>::new());
}

#[cfg(feature = "office-edit")]
#[test]
fn a_spec_applies_each_operation_or_none() {
    let work = Work::with_book("spec");
    let book = work.read("book.xlsx");
    let spec = br#"[
        {"op": "insert-row", "sheet": "Sales", "row": 2},
        {"op": "set-cell", "at": "Sales/A2", "value": "East"},
        {"op": "set-cell", "at": "Sales/B2", "value": 7}
    ]"#;
    work.write("ops.json", spec);
    work.ok(&["edit", "book.xlsx", "--ops", "ops.json"]);
    let rows: Vec<String> = work
        .plain("book.edited.xlsx")
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect();
    let at = |row: &str| rows.iter().position(|line| line == row);
    assert!(
        at("East 7").is_some() && at("East 7") < at("North 12"),
        "{rows:?}"
    );
    work.ok_with(
        &["edit", "book.xlsx", "--ops", "-", "-o", "stdin.xlsx"],
        spec,
    );
    assert_eq!(work.read("stdin.xlsx"), work.read("book.edited.xlsx"));
    let error = work.fails_with(
        &["edit", "book.xlsx", "--ops", "-", "-o", "half.xlsx"],
        br#"[{"op": "set-cell", "at": "Sales/A2", "value": "East"}, {"op": "replace-text", "at": "Sales/A1:B3", "find": "Missing", "replace": "x"}]"#,
    );
    assert!(error.contains("Operation 2: E_NOT_FOUND"), "{error}");
    assert!(!work.exists("half.xlsx"));
    let typo = work.fails(&[
        "edit",
        "set-cell",
        "book.xlsx",
        "--at",
        "Sales/A2",
        "--vlue",
        "1",
    ]);
    assert!(typo.contains("no field vlue"), "{typo}");
    let wrong = work.fails(&[
        "edit",
        "insert-slide",
        "book.xlsx",
        "--slide",
        "1",
        "--title",
        "T",
    ]);
    assert!(
        wrong.contains("XLSX files have no operation insert-slide"),
        "{wrong}"
    );
    assert_eq!(work.read("book.xlsx"), book);
    assert_eq!(work.leftovers(), Vec::<String>::new());
}

#[cfg(feature = "office-edit")]
#[test]
fn each_format_edits_through_its_engine() {
    let work = Work::with_book("formats");
    work.ok(&[
        "edit",
        "insert-paragraph",
        "doc.docx",
        "--at",
        "b2",
        "--text",
        "Added line.",
        "-o",
        "p.docx",
    ]);
    let text = work.plain("p.docx");
    assert!(
        text.find("total is due").unwrap() < text.find("Added line.").unwrap(),
        "{text}"
    );
    work.ok(&[
        "edit",
        "insert-table-row",
        "doc.docx",
        "--table",
        "1",
        "--after-row",
        "2",
        "--cell",
        "Ink",
        "--cell",
        "9",
        "-o",
        "row.docx",
    ]);
    assert!(work.plain("row.docx").contains("Ink"));
    work.write("data.json", br#"{"name": "Ada"}"#);
    work.ok(&[
        "edit",
        "fill",
        "doc.docx",
        "--data",
        "data.json",
        "-o",
        "fill.docx",
    ]);
    assert!(
        work.plain("fill.docx")
            .contains("Dear Ada, the total is due.")
    );

    work.ok(&[
        "edit",
        "insert-slide",
        "deck.pptx",
        "--slide",
        "2",
        "--title",
        "Middle",
        "--body",
        "Agenda",
        "-o",
        "s.pptx",
    ]);
    let slides = work.plain("s.pptx");
    assert!(slides.find("First").unwrap() < slides.find("Middle").unwrap());
    assert!(slides.find("Agenda").unwrap() < slides.find("Second").unwrap());
    work.ok(&[
        "edit",
        "replace-text",
        "deck.pptx",
        "--at",
        "p2",
        "--find",
        "Costs",
        "--replace",
        "Prices",
        "-o",
        "r.pptx",
    ]);
    assert!(work.plain("r.pptx").contains("Prices fell."));
    let chart = "type: line\nlabels: [Q1, Q2]\nseries:\n  - name: Revenue\n    values: [12, 19]";
    work.ok(&[
        "edit",
        "chart",
        "deck.pptx",
        "--slide",
        "1",
        "--spec",
        chart,
        "-o",
        "c.pptx",
    ]);
    assert!(contains(&work.read("c.pptx"), b"ppt/charts/chart1.xml"));

    work.ok(&[
        "edit",
        "chart",
        "book.xlsx",
        "--at",
        "Sales/A1:B3",
        "--type",
        "pie",
        "--title",
        "Share",
        "-o",
        "c.xlsx",
    ]);
    assert!(contains(&work.read("c.xlsx"), b"xl/charts/chart"));
    work.ok(&[
        "edit",
        "delete-row",
        "book.xlsx",
        "--sheet",
        "Sales",
        "--row",
        "2",
        "-o",
        "d.xlsx",
    ]);
    let rows = work.plain("d.xlsx");
    assert!(!rows.contains("North") && rows.contains("South"), "{rows}");
    work.ok(&[
        "edit",
        "replace-text",
        "book.xlsx",
        "--at",
        "Sales/A1:B3",
        "--find",
        "South",
        "--replace",
        "West",
        "-o",
        "t.xlsx",
    ]);
    assert!(work.plain("t.xlsx").contains("West"));
}
