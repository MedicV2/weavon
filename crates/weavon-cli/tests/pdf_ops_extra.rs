//! Tests of the PDF form, stamp, optimize and redaction commands.

#![cfg(feature = "pdf-edit")]
#![allow(clippy::unwrap_used, reason = "a fixture error must stop the test")]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use weavon::ast::json::{JsonKind, parse_value};
use weavon::byte_source::SliceSource;
use weavon::shared::sha256_hex;
use weavon_cos::{CosDoc, CosLimits, Indirect, Object, Page};

struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("weavon-pdf-extra-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn tagged(name: &str) -> Self {
        let work = Self::new(name);
        work.write(
            "input.md",
            b"---\ntitle: Tagged pages\nlang: en\n---\n\n# Heading\n\nThe code is Zebra42 today.\n",
        );
        work.ok(&[
            "input.md",
            "--pdf-engine=embedded",
            "--pdf-standard=pdfua-1",
            "-o",
            "input.pdf",
        ]);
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

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_weavon"))
            .current_dir(&self.0)
            .env_remove("WEAVON_COMPAT")
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let result = self.run(args);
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
        let result = self.run(args);
        assert!(!result.status.success(), "{args:?}");
        assert!(result.stdout.is_empty(), "{args:?}");
        String::from_utf8(result.stderr)
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn untouched(&self, file: &str, bytes: &[u8]) {
        assert_eq!(self.read(file), bytes);
        let names: Vec<String> = fs::read_dir(&self.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !names
                .iter()
                .any(|n| n.ends_with(".tmp") || n.ends_with(".edited.pdf") || n == "out.pdf"),
            "{names:?}"
        );
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build(objects: &[(u32, &str, Option<&[u8]>)]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let size = objects.iter().map(|o| o.0).max().unwrap() + 1;
    let mut offsets = vec![None; size as usize];
    for (num, body, data) in objects {
        offsets[*num as usize] = Some(out.len());
        out.extend(format!("{num} 0 obj\n").as_bytes());
        match data {
            Some(data) => {
                out.extend(format!("<<{body} /Length {}>>\nstream\n", data.len()).as_bytes());
                out.extend(*data);
                out.extend(b"\nendstream");
            }
            None => out.extend(body.as_bytes()),
        }
        out.extend(b"\nendobj\n");
    }
    let start = out.len();
    out.extend(format!("xref\n0 {size}\n").as_bytes());
    for offset in &offsets {
        match offset {
            Some(at) => out.extend(format!("{at:010} 00000 n\r\n").as_bytes()),
            None => out.extend(b"0000000000 65535 f\r\n"),
        }
    }
    out.extend(
        format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n").as_bytes(),
    );
    out
}

const FONT: &str =
    "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>";
const BOX: &str = "/Type /XObject /Subtype /Form /BBox [0 0 20 20]";

#[test]
fn reorder_moves_tagged_content_in_physical_and_logical_order() {
    let work = Work::new("reading-order");
    let input = build(&[
        (
            1,
            "<</Type /Catalog /Pages 2 0 R /StructTreeRoot 8 0 R /MarkInfo <</Marked true>>>>",
            None,
        ),
        (
            2,
            "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 612 792] /Resources <</Font <</F1 7 0 R>>>>>>",
            None,
        ),
        (
            3,
            "<</Type /Page /Parent 2 0 R /Contents 5 0 R /StructParents 0>>",
            None,
        ),
        (
            4,
            "<</Type /Page /Parent 2 0 R /Contents 6 0 R /StructParents 1>>",
            None,
        ),
        (
            5,
            "",
            Some(b"/P <</MCID 0>> BDC BT /F1 12 Tf 72 720 Td (Alpha) Tj ET EMC"),
        ),
        (
            6,
            "",
            Some(b"/P <</MCID 0>> BDC BT /F1 12 Tf 72 720 Td (Beta) Tj ET EMC"),
        ),
        (7, FONT, None),
        (
            8,
            "<</Type /StructTreeRoot /K 9 0 R /ParentTree <</Nums [0 [10 0 R] 1 [11 0 R]]>>>>",
            None,
        ),
        (
            9,
            "<</Type /StructElem /S /Document /P 8 0 R /K [10 0 R 11 0 R]>>",
            None,
        ),
        (
            10,
            "<</Type /StructElem /S /P /P 9 0 R /Pg 3 0 R /K 0>>",
            None,
        ),
        (
            11,
            "<</Type /StructElem /S /P /P 9 0 R /Pg 4 0 R /K 0>>",
            None,
        ),
    ]);
    work.write("tagged.pdf", &input);
    work.ok(&["pdf", "reorder", "tagged.pdf", "2,1", "-o", "out.pdf"]);
    let bytes = work.read("out.pdf");
    assert!(bytes.starts_with(&input));
    let (source, limits) = open(&bytes);
    let doc = CosDoc::open(&source, limits).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!([pages[0].r.num, pages[1].r.num], [4, 3]);
    for (page, word) in pages.iter().zip(["Beta", "Alpha"]) {
        assert!(String::from_utf8_lossy(&decoded_contents(&doc, page)[0]).contains(word));
    }
    for (tool, args) in [
        ("pdftotext", ["out.pdf", "-"]),
        ("pdfinfo", ["-struct-text", "out.pdf"]),
    ] {
        let result = Command::new(tool).current_dir(&work.0).args(args).output();
        if matches!(&result, Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            continue;
        }
        let result = result.unwrap();
        assert!(result.status.success(), "{tool}: {result:?}");
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(
            text.find("Beta").unwrap() < text.find("Alpha").unwrap(),
            "{tool}: {text}"
        );
    }
    let tree = doc
        .resolve(&catalog_entry(&doc, b"StructTreeRoot").unwrap())
        .unwrap();
    let tree = tree.dict().unwrap();
    let document = doc.resolve(tree.get(b"K").unwrap()).unwrap();
    let kids = document
        .dict()
        .unwrap()
        .get(b"K")
        .unwrap()
        .as_array()
        .unwrap();
    let nums = tree
        .get(b"ParentTree")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Nums")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(kids.len(), pages.len());
    for (page, kid) in pages.iter().zip(kids) {
        let elem = doc.resolve(kid).unwrap();
        assert_eq!(elem.dict().unwrap().get_ref(b"Pg"), Some(page.r));
        let key = page.dict.get_int(b"StructParents").unwrap();
        let pair = nums
            .as_chunks::<2>()
            .0
            .iter()
            .find(|pair| pair[0].as_int() == Some(key))
            .unwrap();
        assert_eq!(pair[1].as_array().unwrap(), std::slice::from_ref(kid));
    }
}

fn form_pdf(signed: bool) -> Vec<u8> {
    let (annots, fields) = if signed {
        (
            "10 0 R 11 0 R 12 0 R 13 0 R 14 0 R 15 0 R",
            "10 0 R 11 0 R 12 0 R 13 0 R 14 0 R 15 0 R",
        )
    } else {
        (
            "10 0 R 11 0 R 12 0 R 13 0 R 14 0 R",
            "10 0 R 11 0 R 12 0 R 13 0 R 14 0 R",
        )
    };
    let page = format!(
        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R \
         /Resources <</Font <</F1 21 0 R>>>> /Annots [{annots}]>>"
    );
    let form = format!(
        "<</Fields [{fields}] /DA (/Helv 0 Tf 0 g) /DR <</Font <</Helv 21 0 R>>>> /SigFlags 3>>"
    );
    let mut objects: Vec<(u32, &str, Option<&[u8]>)> = vec![
        (1, "<</Type /Catalog /Pages 2 0 R /AcroForm 20 0 R>>", None),
        (2, "<</Type /Pages /Kids [3 0 R] /Count 1>>", None),
        (3, &page, None),
        (4, "", Some(b"BT /F1 12 Tf 72 750 Td (Form page) Tj ET")),
        (
            10,
            "<</Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (old) /Ff 2 \
             /Rect [72 700 272 720] /DA (/Helv 12 Tf 0 g) /P 3 0 R>>",
            None,
        ),
        (
            11,
            "<</Type /Annot /Subtype /Widget /FT /Btn /T (agree) /V /Off /AS /Off \
             /Rect [72 660 92 680] /AP <</N <</Yes 40 0 R /Off 41 0 R>>>>>>",
            None,
        ),
        (
            12,
            "<</Type /Annot /Subtype /Widget /FT /Ch /T (size) /Ff 131072 \
             /Opt [(S) (M) [(L) (Large)]] /Rect [72 620 172 640] /DA (/Helv 10 Tf 0 g)>>",
            None,
        ),
        (
            13,
            "<</Type /Annot /Subtype /Widget /FT /Ch /T (langs) /Ff 2097152 \
             /Opt [(en) (fr) (de)] /Rect [72 540 172 600] /DA (/Helv 10 Tf 0 g)>>",
            None,
        ),
        (
            14,
            "<</Type /Annot /Subtype /Widget /FT /Tx /T (id) /V (A-1) /Ff 1 \
             /Rect [300 700 400 720] /DA (/Helv 12 Tf 0 g)>>",
            None,
        ),
        (20, &form, None),
        (21, FONT, None),
        (40, BOX, Some(b"0 g 4 4 12 12 re f")),
        (41, BOX, Some(b"")),
    ];
    if signed {
        objects.extend([
            (
                15,
                "<</Type /Annot /Subtype /Widget /FT /Sig /T (sig) /V 50 0 R \
                 /Rect [300 100 500 150]>>",
                None,
            ),
            (
                50,
                "<</Type /Sig /Filter /Adobe.PPKLite /Contents <00>>>",
                None,
            ),
        ]);
    }
    objects.sort_by_key(|o| o.0);
    build(&objects)
}

fn text_pdf(text: &str, extra: Option<(&str, &[u8])>) -> Vec<u8> {
    let content = format!("BT /F1 12 Tf 72 700 Td ({text}) Tj ET");
    let catalog = match extra {
        Some(_) => "<</Type /Catalog /Pages 2 0 R /Extra 6 0 R>>",
        None => "<</Type /Catalog /Pages 2 0 R>>",
    };
    let mut objects: Vec<(u32, &str, Option<&[u8]>)> = vec![
        (1, catalog, None),
        (2, "<</Type /Pages /Kids [3 0 R] /Count 1>>", None),
        (
            3,
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R \
             /Resources <</Font <</F1 5 0 R>>>>>>",
            None,
        ),
        (4, "", Some(content.as_bytes())),
        (5, FONT, None),
    ];
    if let Some((dict, data)) = extra {
        objects.push((6, dict, Some(data)));
    }
    build(&objects)
}

fn open(bytes: &[u8]) -> (SliceSource<&[u8]>, CosLimits) {
    (SliceSource(bytes), CosLimits::default())
}

fn decoded_contents(doc: &CosDoc<'_>, page: &Page) -> Vec<Vec<u8>> {
    let stream = |item: &Object| match doc.resolve(item).unwrap() {
        Indirect::Stream(stream) => Some(stream),
        Indirect::Object(_) => None,
    };
    let contents = page.get(b"Contents").unwrap();
    let refs: Vec<_> = match doc.resolve(contents).unwrap() {
        Indirect::Object(Object::Array(items)) => {
            items.iter().map(|i| stream(i).unwrap()).collect()
        }
        _ => vec![stream(contents).unwrap()],
    };
    refs.iter().map(|s| doc.decode_stream(s).unwrap()).collect()
}

fn catalog_entry(doc: &CosDoc<'_>, key: &[u8]) -> Option<Object> {
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    catalog.dict().unwrap().get(key).cloned()
}

const FORM_TEXT: &str = "Field: name
Type: text
Value: old
Flags: required

Field: agree
Type: checkbox
Value: Off
Options: Yes

Field: size
Type: choice
Options: S, M, L (Large)

Field: langs
Type: choice
Options: en, fr, de

Field: id
Type: text
Value: A-1
Flags: read-only
";

#[test]
fn forms_lists_each_field_as_text_and_as_json() {
    let work = Work::new("forms");
    work.write("form.pdf", &form_pdf(true));
    let text = work.ok(&["pdf", "forms", "form.pdf"]);
    assert_eq!(
        text,
        format!("{FORM_TEXT}\nField: sig\nType: signature\nValue: signed\n")
    );
    let json = work.ok(&["pdf", "forms", "form.pdf", "--format", "json"]);
    let tape = parse_value(&json, 16).unwrap();
    let fields: Vec<_> = tape.root().lookup("fields").unwrap().items().collect();
    assert_eq!(fields.len(), 6);
    let get = |i: usize, key: &str| fields[i].lookup(key).unwrap().kind();
    assert_eq!(get(0, "name"), JsonKind::String("name"));
    assert_eq!(get(0, "value"), JsonKind::String("old"));
    assert_eq!(get(0, "required"), JsonKind::Bool(true));
    assert_eq!(get(0, "readOnly"), JsonKind::Bool(false));
    assert_eq!(get(1, "type"), JsonKind::String("checkbox"));
    assert_eq!(get(2, "value"), JsonKind::Null);
    let options: Vec<_> = fields[2]
        .lookup("options")
        .unwrap()
        .items()
        .map(|o| {
            let value = o.lookup("value").unwrap().as_str().unwrap();
            (value, o.lookup("label").unwrap().as_str())
        })
        .collect();
    assert_eq!(options, [("S", None), ("M", None), ("L", Some("Large"))]);
    assert_eq!(get(4, "readOnly"), JsonKind::Bool(true));
    assert_eq!(get(5, "signed"), JsonKind::Bool(true));
    assert!(fields[0].lookup("signed").is_none());
    let widget = fields[0].lookup("widgets").unwrap().items().next().unwrap();
    assert_eq!(widget.lookup("page").unwrap().kind(), JsonKind::Number("1"));
    let rect: Vec<_> = widget.lookup("rect").unwrap().items().collect();
    assert_eq!(rect.len(), 4);
    work.write("plain.pdf", &text_pdf("Hello", None));
    assert_eq!(
        work.ok(&["pdf", "forms", "plain.pdf"]),
        "The file has no form fields.\n"
    );
    work.fails(&["pdf", "forms", "form.pdf", "--format", "xml"]);
    work.fails(&["pdf", "forms", "form.pdf", "--format", "sarif"]);
    assert_eq!(
        work.ok(&["pdf", "forms", "form.pdf", "--format", "human"]),
        work.ok(&["pdf", "forms", "form.pdf"])
    );
    work.fails(&["pdf", "forms", "form.pdf", "-o", "out.pdf"]);
}

#[test]
fn fill_sets_values_that_survive_a_reopen_and_refuses_an_unknown_field() {
    let work = Work::new("fill");
    let form = form_pdf(false);
    work.write("form.pdf", &form);
    work.write(
        "values.json",
        br#"{"langs": ["en", "de"], "agree": true, "name": 7}"#,
    );
    work.ok(&[
        "pdf",
        "fill",
        "form.pdf",
        "--set=size=Large",
        "--data",
        "values.json",
        "-o",
        "filled.pdf",
    ]);
    let filled = work.read("filled.pdf");
    assert!(filled.starts_with(&form));
    assert_eq!(
        work.ok(&["pdf", "forms", "filled.pdf"]),
        "Field: name\nType: text\nValue: 7\nFlags: required\n\n\
         Field: agree\nType: checkbox\nValue: Yes\nOptions: Yes\n\n\
         Field: size\nType: choice\nValue: L\nOptions: S, M, L (Large)\n\n\
         Field: langs\nType: choice\nValue: en, de\nOptions: en, fr, de\n\n\
         Field: id\nType: text\nValue: A-1\nFlags: read-only\n"
    );

    for (args, named) in [
        (&["--set", "nope=1"][..], "nope"),
        (&["--set", "size=XL"], "size"),
        (&["--data", "bad.json"], "name"),
        (&["--set", "id=7"], "read-only"),
    ] {
        work.write("bad.json", br#"{"name": true}"#);
        let mut all = vec!["pdf", "fill", "form.pdf"];
        all.extend(args);
        let error = work.fails(&all);
        assert!(error.contains(named), "{error}");
        work.untouched("form.pdf", &form);
    }
    work.fails(&["pdf", "fill", "form.pdf"]);
    work.fails(&["pdf", "fill", "form.pdf", "--set", "=x"]);
    work.fails(&[
        "pdf",
        "fill",
        "form.pdf",
        "--flatten=yes",
        "--set",
        "name=x",
    ]);
    work.untouched("form.pdf", &form);

    work.ok(&[
        "pdf",
        "fill",
        "form.pdf",
        "--set",
        "name=Ada",
        "--flatten",
        "-o",
        "flat.pdf",
    ]);
    assert_eq!(
        work.ok(&["pdf", "forms", "flat.pdf"]),
        "The file has no form fields.\n"
    );
    let shown = work.fails(&["pdf", "verify-redaction", "flat.pdf", "--term", "Ada"]);
    assert!(
        shown.contains("Term 1 remains in the text of page 1."),
        "{shown}"
    );
}

#[test]
fn fill_flatten_with_no_value_draws_the_values_that_the_form_holds() {
    let work = Work::new("flatten-only");
    let form = form_pdf(false);
    work.write("form.pdf", &form);
    work.ok(&["pdf", "fill", "form.pdf", "--flatten", "-o", "flat.pdf"]);
    assert!(work.read("flat.pdf").starts_with(&form));
    assert_eq!(
        work.ok(&["pdf", "forms", "flat.pdf"]),
        "The file has no form fields.\n"
    );
    let shown = work.fails(&["pdf", "verify-redaction", "flat.pdf", "--term", "A-1"]);
    assert!(
        shown.contains("Term 1 remains in the text of page 1."),
        "{shown}"
    );
    work.fails(&["pdf", "fill", "form.pdf", "-o", "out.pdf"]);
    work.untouched("form.pdf", &form);
}

#[test]
fn fill_in_place_keeps_an_undo_copy_and_needs_the_current_digest() {
    let work = Work::new("fill-in-place");
    let form = form_pdf(false);
    work.write("form.pdf", &form);
    let hash = sha256_hex(&form);
    let stale = "0".repeat(64);
    let args = |hash| {
        [
            "pdf",
            "fill",
            "form.pdf",
            "--set",
            "name=Grace",
            "--in-place",
            "--expect-sha256",
            hash,
        ]
    };
    work.fails(&args(&stale));
    work.untouched("form.pdf", &form);
    work.ok(&args(&hash));
    assert_eq!(work.read(&format!("form.{hash}.undo")), form);
    assert!(work.read("form.pdf").starts_with(&form));
    assert!(
        work.ok(&["pdf", "forms", "form.pdf"])
            .contains("Value: Grace\n")
    );
}

#[test]
fn a_signed_form_refuses_flatten_and_optimize_and_writes_nothing() {
    let work = Work::new("signed");
    let signed = form_pdf(true);
    work.write("form.pdf", &signed);
    for args in [
        &["pdf", "fill", "form.pdf", "--set", "name=Ada", "--flatten"][..],
        &[
            "pdf",
            "fill",
            "form.pdf",
            "--set",
            "name=Ada",
            "--flatten",
            "-o",
            "out.pdf",
        ],
        &["pdf", "optimize", "form.pdf"],
        &["pdf", "optimize", "form.pdf", "-o", "out.pdf"],
    ] {
        let error = work.fails(args);
        assert!(error.contains("signature"), "{error}");
        work.untouched("form.pdf", &signed);
    }
    work.write("plain.pdf", &form_pdf(false));
    work.ok(&["pdf", "optimize", "plain.pdf", "-o", "out.pdf"]);
    assert!(work.exists("out.pdf"));
}

#[test]
fn stamp_draws_on_the_selected_pages_and_keeps_the_structure_tree() {
    let work = Work::tagged("stamp");
    let input = work.read("input.pdf");
    work.ok(&["pdf", "merge", "input.pdf", "input.pdf", "-o", "pair.pdf"]);
    let pair = work.read("pair.pdf");
    work.ok(&[
        "pdf",
        "stamp",
        "pair.pdf",
        "--text",
        "DRAFT",
        "--pages",
        "2",
        "--position",
        "diagonal",
        "--opacity",
        "0.5",
        "-o",
        "stamped.pdf",
    ]);
    let stamped = work.read("stamped.pdf");
    assert!(stamped.starts_with(&pair));
    let (source, limits) = open(&pair);
    let before = CosDoc::open(&source, limits).unwrap();
    let (source, limits) = open(&stamped);
    let after = CosDoc::open(&source, limits).unwrap();
    assert!(catalog_entry(&before, b"StructTreeRoot").is_some());
    assert_eq!(
        catalog_entry(&before, b"StructTreeRoot"),
        catalog_entry(&after, b"StructTreeRoot")
    );
    let shows = |doc: &CosDoc<'_>, page: &Page| {
        decoded_contents(doc, page)
            .iter()
            .any(|data| data.windows(13).any(|w| w == b"/Artifact BMC"))
    };
    let pages = after.pages().unwrap();
    assert!(!shows(&after, &pages[0]));
    assert!(shows(&after, &pages[1]));
    assert_eq!(
        decoded_contents(&after, &pages[0]),
        decoded_contents(&before, &before.pages().unwrap()[0])
    );
    work.ok(&[
        "pdf",
        "stamp",
        "input.pdf",
        "--text",
        "Page",
        "--position",
        "72,40",
    ]);
    assert!(work.read("input.edited.pdf").starts_with(&input));
    fs::remove_file(work.0.join("input.edited.pdf")).unwrap();
    for bad in [
        &["--opacity", "1.5"][..],
        &["--opacity", "half"],
        &["--position", "middle"],
        &["--pages", "3"],
        &["--size", "0"],
    ] {
        let mut args = vec![
            "pdf", "stamp", "pair.pdf", "--text", "DRAFT", "-o", "out.pdf",
        ];
        args.extend(bad);
        work.fails(&args);
        work.untouched("pair.pdf", &pair);
    }
    work.fails(&["pdf", "stamp", "pair.pdf", "-o", "out.pdf"]);
}

#[test]
fn optimize_keeps_the_page_count_and_the_content() {
    let work = Work::tagged("optimize");
    work.ok(&["pdf", "merge", "input.pdf", "input.pdf", "-o", "pair.pdf"]);
    let pair = work.read("pair.pdf");
    work.ok(&["pdf", "optimize", "pair.pdf", "-o", "small.pdf"]);
    let small = work.read("small.pdf");
    assert_eq!(work.read("pair.pdf"), pair);
    let (source, limits) = open(&pair);
    let before = CosDoc::open(&source, limits).unwrap();
    let (source, limits) = open(&small);
    let after = CosDoc::open(&source, limits).unwrap();
    let old = before.pages().unwrap();
    let new = after.pages().unwrap();
    assert_eq!(old.len(), 2);
    assert_eq!(new.len(), 2);
    for (a, b) in old.iter().zip(&new) {
        assert_eq!(decoded_contents(&before, a), decoded_contents(&after, b));
    }
    assert_eq!(after.revisions().len(), 1);
}

#[test]
fn redact_removes_a_term_and_verify_redaction_proves_it() {
    let work = Work::tagged("redact");
    let input = work.read("input.pdf");
    let error = work.fails(&["pdf", "verify-redaction", "input.pdf", "--term", "zebra42"]);
    assert!(
        error.contains("Term 1 remains in the text of page 1."),
        "{error}"
    );
    assert!(!error.to_lowercase().contains("zebra42"), "{error}");
    work.ok(&[
        "pdf",
        "redact",
        "input.pdf",
        "--term",
        "ZEBRA42",
        "-o",
        "clean.pdf",
    ]);
    assert_eq!(work.read("input.pdf"), input);
    let report = work.ok(&["pdf", "verify-redaction", "clean.pdf", "--term", "Zebra42"]);
    assert_eq!(report.lines().count(), 1);
    let error = work.fails(&[
        "pdf",
        "verify-redaction",
        "clean.pdf",
        "--term",
        "Zebra42",
        "--term",
        "today",
    ]);
    assert!(
        error.contains("Term 2 remains in the text of page 1."),
        "{error}"
    );
    assert!(!error.contains("Term 1"), "{error}");
    work.fails(&["pdf", "verify-redaction", "clean.pdf"]);
    work.fails(&["pdf", "redact", "input.pdf", "-o", "out.pdf"]);
    work.fails(&[
        "pdf",
        "redact",
        "input.pdf",
        "--rect",
        "1:0,0",
        "-o",
        "out.pdf",
    ]);
    work.fails(&[
        "pdf",
        "redact",
        "input.pdf",
        "--rect",
        "2:0,0,612,792",
        "-o",
        "out.pdf",
    ]);
    work.untouched("input.pdf", &input);
}

#[test]
fn redact_by_region_and_in_place_keeps_an_undo_copy() {
    let work = Work::new("region");
    let input = text_pdf("Hello Zebra42 world", None);
    work.write("input.pdf", &input);
    work.fails(&["pdf", "verify-redaction", "input.pdf", "--term", "Hello"]);
    work.ok(&[
        "pdf",
        "redact",
        "input.pdf",
        "--rect",
        "1:0,600,612,792",
        "-o",
        "region.pdf",
    ]);
    work.ok(&[
        "pdf",
        "verify-redaction",
        "region.pdf",
        "--term",
        "Hello",
        "--term",
        "Zebra42",
    ]);
    let hash = sha256_hex(&input);
    let result = work.run(&[
        "pdf",
        "redact",
        "input.pdf",
        "--term",
        "Zebra42",
        "--in-place",
        "--expect-sha256",
        &hash,
    ]);
    assert!(result.status.success());
    let note = String::from_utf8(result.stderr).unwrap();
    let undo = format!("input.{hash}.undo");
    assert!(note.contains(&undo), "{note}");
    assert_eq!(work.read(&undo), input);
    work.ok(&["pdf", "verify-redaction", "input.pdf", "--term", "Zebra42"]);
    work.fails(&["pdf", "verify-redaction", "input.pdf", "--term", "Hello"]);
}

fn clipped_pdf() -> Vec<u8> {
    let content = b"q 0 0 1 1 re W n BT /F1 12 Tf 300 300 Td (Clipped) Tj ET Q \
        BT /F1 12 Tf 72 700 Td (Hello Zebra42 world) Tj ET";
    build(&[
        (1, "<</Type /Catalog /Pages 2 0 R>>", None),
        (2, "<</Type /Pages /Kids [3 0 R] /Count 1>>", None),
        (
            3,
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R \
             /Resources <</Font <</F1 5 0 R>>>>>>",
            None,
        ),
        (4, "", Some(&content[..])),
        (5, FONT, None),
    ])
}

#[test]
fn verify_redaction_reports_only_the_requested_checks() {
    let work = Work::new("verify-scope");
    work.write("input.pdf", &clipped_pdf());
    let area = "No glyph, image, shading or annotation overlaps the specified page rectangles.\n";
    let terms = "The specified terms were not found in file bytes, object strings, decoded streams or page text.\n";
    let check = |targets: &[&str]| {
        work.ok(&[&["pdf", "verify-redaction", "input.pdf"][..], targets].concat())
    };
    assert_eq!(check(&["--rect", "1:0,0,50,50"]), area);
    assert_eq!(check(&["--term", "Absent"]), terms);
    assert_eq!(
        check(&["--term", "Absent", "--rect", "1:0,0,50,50"]),
        format!("{terms}{area}")
    );
}

#[test]
fn verify_redaction_finds_a_clipped_or_overlapping_glyph_in_a_rect() {
    let work = Work::new("area");
    let input = clipped_pdf();
    work.write("input.pdf", &input);
    let clipped = "1:290,290,400,320";
    let descender = "1:72,697,80,698";
    for rect in [clipped, descender] {
        let error = work.fails(&["pdf", "verify-redaction", "input.pdf", "--rect", rect]);
        assert_eq!(
            error,
            "The file did not pass the redaction check.\nArea 1 of page 1 still holds content.\n"
        );
    }
    let error = work.fails(&[
        "pdf",
        "verify-redaction",
        "input.pdf",
        "--term",
        "clipped",
        "--rect",
        "1:0,0,50,50",
        "--rect",
        clipped,
    ]);
    assert_eq!(
        error,
        "The file did not pass the redaction check.\n\
         Term 1 remains at byte offset 311.\n\
         Term 1 remains in the data of stream 4 0.\n\
         Term 1 remains in the text of page 1.\n\
         Area 2 of page 1 still holds content.\n"
    );
    let error = work.fails(&[
        "pdf",
        "verify-redaction",
        "input.pdf",
        "--rect",
        "2:0,0,9,9",
    ]);
    assert!(
        error.starts_with("Cannot check input.pdf because "),
        "{error}"
    );
    work.ok(&[
        "pdf",
        "redact",
        "input.pdf",
        "--rect",
        clipped,
        "--rect",
        descender,
        "-o",
        "area.pdf",
    ]);
    work.ok(&[
        "pdf",
        "verify-redaction",
        "area.pdf",
        "--rect",
        clipped,
        "--rect",
        descender,
    ]);
    work.fails(&["pdf", "verify-redaction", "area.pdf", "--term", "Zebra42"]);
    work.untouched("input.pdf", &input);
}

#[test]
fn a_redaction_that_cannot_read_a_stream_is_refused() {
    let work = Work::new("unchecked");
    let hidden = text_pdf(
        "Hello world",
        Some(("/Filter /FooDecode", b"Zebra42 inside")),
    );
    let plain = text_pdf("Hello world", Some(("", b"Zebra42 inside")));
    work.write("hidden.pdf", &hidden);
    work.write("plain.pdf", &plain);
    let error = work.fails(&[
        "pdf",
        "redact",
        "hidden.pdf",
        "--term",
        "Zebra42",
        "-o",
        "out.pdf",
    ]);
    assert!(error.contains("could not read 1 stream"), "{error}");
    work.untouched("hidden.pdf", &hidden);
    work.ok(&[
        "pdf",
        "redact",
        "plain.pdf",
        "--term",
        "Zebra42",
        "-o",
        "out.pdf",
    ]);
    work.ok(&["pdf", "verify-redaction", "out.pdf", "--term", "Zebra42"]);

    let error = work.fails(&["pdf", "verify-redaction", "hidden.pdf", "--term", "Hello"]);
    assert!(
        error.contains("Object 6 0 could not be checked."),
        "{error}"
    );
    work.write(
        "unread.pdf",
        &text_pdf("Hello world", Some(("/Filter /FooDecode", b"x"))),
    );
    let error = work.fails(&["pdf", "verify-redaction", "unread.pdf", "--term", "Zebra42"]);
    assert!(
        error.contains("Object 6 0 could not be checked."),
        "{error}"
    );
    work.write("read.pdf", &text_pdf("Hello world", Some(("", b"x"))));
    work.ok(&["pdf", "verify-redaction", "read.pdf", "--term", "Zebra42"]);
}
