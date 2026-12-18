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
    fn with_book(name: &str, sheet_name: &str) -> Self {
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
                    r#"<workbook xmlns="{main}" xmlns:r="{rel}"><sheets><sheet name="{sheet_name}" sheetId="1" r:id="rId1"/></sheets></workbook>"#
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
        self.run_env(args, stdin, &[])
    }

    fn run_env(&self, args: &[&str], stdin: &[u8], env: &[(&str, &str)]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
            .current_dir(&self.0)
            .env_remove("WEAVON_COMPAT")
            .env_remove("SOURCE_DATE_EPOCH")
            .envs(env.iter().copied())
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
    fn native(&self, name: &str, track_changes: &str) -> String {
        self.ok(&[
            name,
            "-t",
            "native",
            &format!("--track-changes={track_changes}"),
        ])
    }

    #[cfg(feature = "office-edit")]
    fn check_package(&self, name: &str) {
        let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/check_ooxml_package.py");
        let result = Command::new("python3")
            .arg("-I")
            .arg(&checker)
            .arg(self.0.join(name))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{name}: {}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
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
    assert_eq!(
        work.ok(&["completions", "zsh"]).contains("'edit:"),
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

#[cfg(all(unix, feature = "office-edit"))]
#[test]
fn edits_preserve_permissions_and_keep_the_undo_copy_private() {
    use std::os::unix::fs::PermissionsExt;

    let work = Work::new("permissions");
    let input = work.0.join("doc.docx");
    let hash = sha256_hex(&work.read("doc.docx"));
    let undo = input.with_extension(format!("{hash}.undo"));
    fs::set_permissions(&input, fs::Permissions::from_mode(0o644)).unwrap();

    work.ok(&[
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net",
        "--replace",
        "Gross",
    ]);
    work.ok(&[
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net",
        "--replace",
        "Gross",
        "-o",
        "out.docx",
    ]);
    for name in ["doc.edited.docx", "out.docx"] {
        let permissions = work.0.join(name).metadata().unwrap().permissions();
        assert_eq!(permissions.mode() & 0o7777, 0o644, "{name}");
    }

    work.ok(&[
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net revenue",
        "--replace",
        "Gross revenue",
        "--in-place",
        "--expect-sha256",
        &hash,
    ]);

    assert_eq!(
        undo.metadata().unwrap().permissions().mode() & 0o7777,
        0o600
    );
    assert_eq!(
        input.metadata().unwrap().permissions().mode() & 0o7777,
        0o644
    );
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
    let work = Work::with_book("spec", "Sales");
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
    let work = Work::with_book("formats", "Sales");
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

#[cfg(feature = "office-edit")]
const ADA: [&str; 4] = ["--author", "Ada", "--date", "2026-12-17T09:30:00Z"];

#[cfg(feature = "office-edit")]
fn tracked_replace<'a>(file: &'a str, find: &'a str, replace: &'a str) -> Vec<&'a str> {
    let mut args = vec![
        "edit",
        "replace-text",
        file,
        "--find",
        find,
        "--replace",
        replace,
        "--track-changes",
    ];
    args.extend(ADA);
    args
}

#[cfg(feature = "office-edit")]
#[test]
fn a_tracked_replacement_accepts_to_the_edit_and_rejects_to_the_source() {
    let work = Work::new("track");
    let doc = work.read("doc.docx");
    work.ok(&tracked_replace("doc.docx", "Net revenue", "Gross income"));
    assert_eq!(work.read("doc.docx"), doc);
    work.check_package("doc.edited.docx");
    work.ok(&[
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net revenue",
        "--replace",
        "Gross income",
        "-o",
        "plain.docx",
    ]);
    assert_eq!(
        work.native("doc.edited.docx", "accept"),
        work.native("plain.docx", "accept")
    );
    assert_eq!(
        work.native("doc.edited.docx", "reject"),
        work.native("doc.docx", "reject")
    );
    let all = work.native("doc.edited.docx", "all");
    for class in ["deletion", "insertion"] {
        let span = all.find(&format!(r#"[ "{class}" ]"#)).unwrap();
        let attributes = &all[span..span + 120];
        assert!(
            attributes.contains(r#"( "author" , "Ada" )"#)
                && attributes.contains(r#"( "date" , "2026-12-17T09:30:00Z" )"#),
            "{all}"
        );
    }

    let hash = sha256_hex(&doc);
    work.ok(&[
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "the total",
        "--replace",
        "the sum",
        "--track-changes",
        "--author",
        "Ada",
        "--date",
        "2026-12-17",
        "--in-place",
        "--expect-sha256",
        &hash,
    ]);
    assert_eq!(work.read(&format!("doc.{hash}.undo")), doc);
    work.check_package("doc.docx");
    assert!(
        work.plain("doc.docx")
            .contains("Dear {{name}}, the sum is due.")
    );
    assert!(
        work.ok(&["doc.docx", "-t", "plain", "--track-changes=reject"])
            .contains("Dear {{name}}, the total is due.")
    );
    assert_eq!(work.leftovers(), Vec::<String>::new());
}

#[cfg(feature = "office-edit")]
#[test]
fn a_second_tracked_replacement_keeps_each_revision_and_comment() {
    let work = Work::new("track-twice");
    work.ok(&tracked_replace("doc.docx", "Net revenue", "Gross income"));
    let mut comment = vec![
        "edit",
        "comment",
        "doc.edited.docx",
        "--find",
        "rose",
        "--text",
        "Since when?",
        "-o",
        "commented.docx",
    ];
    comment.extend(ADA);
    work.ok(&comment);
    let second = [
        "edit",
        "replace-text",
        "commented.docx",
        "--find",
        "income rose",
        "--replace",
        "income fell",
        "--track-changes",
        "--author",
        "Bob",
        "--date",
        "2026-12-18T10:00:00Z",
        "-o",
        "twice.docx",
    ];
    work.ok(&second);
    work.check_package("twice.docx");
    let all = work.native("twice.docx", "all");
    assert!(all.contains(r#"( "author" , "Bob" )"#), "{all}");
    assert_eq!(all.matches(r#"[ "comment-start" ]"#).count(), 1, "{all}");
    assert_eq!(all.matches(r#"[ "deletion" ]"#).count(), 4, "{all}");
    assert_eq!(all.matches(r#"[ "insertion" ]"#).count(), 2, "{all}");
    assert!(
        work.plain("twice.docx").contains("Gross income fell."),
        "{}",
        work.plain("twice.docx")
    );
    assert!(
        work.ok(&["twice.docx", "-t", "plain", "--track-changes=reject"])
            .contains("Net revenue rose.")
    );
}

#[cfg(feature = "office-edit")]
#[test]
fn a_comment_marks_text_or_a_paragraph_and_keeps_each_comment() {
    let work = Work::new("comment");
    let doc = work.read("doc.docx");
    let mut first = vec![
        "edit",
        "comment",
        "doc.docx",
        "--find",
        "total",
        "--text",
        "Add the tax.",
    ];
    first.extend(ADA);
    work.ok(&first);
    assert_eq!(work.read("doc.docx"), doc);
    work.check_package("doc.edited.docx");
    assert_eq!(
        work.native("doc.edited.docx", "accept"),
        work.native("doc.docx", "accept")
    );
    let spec = br#"[
        {"op": "comment", "at": "b1", "text": "Which year?", "author": "Bob", "date": "2026-12-18"},
        {"op": "replace-text", "find": "Pens", "replace": "Pencils", "track-changes": true, "author": "Bob", "date": "2026-12-18"}
    ]"#;
    work.write("ops.json", spec);
    work.ok(&[
        "edit",
        "doc.edited.docx",
        "--ops",
        "ops.json",
        "-o",
        "two.docx",
    ]);
    work.check_package("two.docx");
    let all = work.native("two.docx", "all");
    let starts: Vec<usize> = all
        .match_indices(r#"[ "comment-start" ]"#)
        .map(|(at, _)| at)
        .collect();
    assert_eq!(starts.len(), 2, "{all}");
    assert!(
        all[starts[0]..].contains(r#"( "author" , "Ada" )"#),
        "{all}"
    );
    assert!(
        all[starts[1]..].contains(r#"( "author" , "Bob" )"#),
        "{all}"
    );
    assert!(
        all.contains(r#"Str "Add" , Space , Str "the" , Space , Str "tax.""#),
        "{all}"
    );
    assert!(
        all.contains(r#"Str "Which" , Space , Str "year?""#),
        "{all}"
    );
    assert!(all.contains(r#"[ "insertion" ]"#), "{all}");
    let entry = |name: &str, part: &str| {
        let bytes = work.read(name);
        let mut archive = weavon_archive::zip::Archive::open(
            &bytes,
            weavon_archive::zip::ArchiveLimits::default(),
        )
        .unwrap();
        String::from_utf8(archive.read(part).unwrap().unwrap()).unwrap()
    };
    let one = entry("doc.edited.docx", "word/comments.xml");
    let two = entry("two.docx", "word/comments.xml");
    assert!(
        two.starts_with(one.trim_end_matches("</w:comments>")),
        "{one}\n{two}"
    );
}

#[cfg(feature = "office-edit")]
#[test]
fn the_default_date_is_source_date_epoch() {
    let work = Work::new("epoch");
    let args = [
        "edit",
        "comment",
        "doc.docx",
        "--at",
        "b2",
        "--text",
        "Whole paragraph.",
        "--author",
        "Ada",
    ];
    let result = work.run_env(&args, b"", &[("SOURCE_DATE_EPOCH", "1797499800")]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let all = work.native("doc.edited.docx", "all");
    assert!(
        all.contains(r#"( "date" , "2026-12-17T09:30:00Z" )"#),
        "{all}"
    );
}

#[cfg(feature = "office-edit")]
#[test]
fn tracking_and_comment_fields_are_checked_before_any_write() {
    let work = Work::new("collab-fields");
    let doc = work.read("doc.docx");
    let replace = [
        "edit",
        "replace-text",
        "doc.docx",
        "--find",
        "Net",
        "--replace",
        "Gross",
    ];
    let comment = ["edit", "comment", "doc.docx", "--text", "Note."];
    for (extra, base, message) in [
        (
            &["--author", "Ada"][..],
            &replace[..],
            "Give author and date only with track-changes.",
        ),
        (
            &["--date", "2026-12-17"],
            &replace,
            "Give author and date only with track-changes.",
        ),
        (&["--track-changes"], &replace, "Give author."),
        (
            &["--track-changes", "--author", "Ada", "--date", "17/12/2026"],
            &replace,
            "is not an ISO 8601 date",
        ),
        (
            &["--track-changes", "--author", ""],
            &replace,
            "the author is empty",
        ),
        (&["--author", "Ada"], &comment, "Give find, at or para-id."),
        (&["--find", "Net"], &comment, "Give author."),
        (
            &[
                "--find",
                "Net",
                "--author",
                "Ada",
                "--part",
                "word/header1.xml",
            ],
            &comment,
            "no field part",
        ),
        (
            &["--find", "Absent", "--author", "Ada"],
            &comment,
            "the text to find does not occur",
        ),
    ] {
        let mut args = base.to_vec();
        args.extend(extra);
        let error = work.fails(&args);
        assert!(error.contains(message), "{extra:?}: {error}");
    }
    assert_eq!(work.read("doc.docx"), doc);
    assert!(!work.exists("doc.edited.docx"));
    assert_eq!(work.leftovers(), Vec::<String>::new());
}

#[cfg(feature = "office-edit")]
#[test]
fn sheet_names_accept_literal_and_encoded_number_signs() {
    let work = Work::with_book("number-sign", "Sales #1");
    for (at, name) in [
        ("Sales #1/A2", "raw.xlsx"),
        ("Sales %231/A2:A2", "encoded.xlsx"),
    ] {
        work.ok(&[
            "edit",
            "set-cell",
            "book.xlsx",
            "--at",
            at,
            "--value",
            "West",
            "-o",
            name,
        ]);
        assert!(work.plain(name).contains("West"));
    }
}

#[cfg(feature = "office-edit")]
#[test]
fn inline_flags_accept_only_boolean_values() {
    let work = Work::new("booleans");
    let mut args = tracked_replace("doc.docx", "Net", "Gross");
    args[7] = "--track-changes=true";
    args.push("--all=true");
    work.ok(&args);
    assert!(work.native("doc.edited.docx", "reject").contains("Net"));
    assert!(work.native("doc.edited.docx", "accept").contains("Gross"));
    let plain = &args[..7];
    work.ok(&[
        plain,
        &["--track-changes=false", "--all=false", "-o", "plain.docx"],
    ]
    .concat());
    assert!(work.native("plain.docx", "reject").contains("Gross"));
    let result = work.run_with(&[plain, &["--all=1"]].concat(), b"");
    assert_eq!(result.status.code(), Some(6));
}

#[cfg(feature = "office-edit")]
#[test]
fn inline_notes_flag_selects_the_notes_or_the_slide() {
    let work = Work::new("notes");
    let mut args = [
        "edit",
        "replace-text",
        "deck.pptx",
        "--slide",
        "1",
        "--shape",
        "3",
        "--find",
        "Net",
        "--replace",
        "Gross",
        "--notes=true",
    ];
    let notes = work.run_with(&args, b"");
    assert_eq!(notes.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&notes.stderr).contains("no notes"));
    args[11] = "--notes=false";
    work.ok(&args);
    assert!(
        work.plain("deck.edited.pptx")
            .contains("Gross revenue rose.")
    );
}
