use super::xlsx::{code, edit, insert};
use super::{SML, TRANSITIONAL, TYPES, changed_entries, names, part, rels, sheet_part, xml, zip};

const DATA: &str = "xl/worksheets/sheet1.xml";
const NOTES: &str = "xl/worksheets/sheet2.xml";

fn book(data_rows: &str, notes_rows: &str) -> Vec<u8> {
    let n = TRANSITIONAL;
    let types = format!(
        r#"<Types xmlns="{TYPES}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{SML}.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="{SML}.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="{SML}.worksheet+xml"/><Override PartName="/xl/calcChain.xml" ContentType="{SML}.calcChain+xml"/></Types>"#
    );
    zip(vec![
        xml("[Content_Types].xml", types),
        xml(
            "_rels/.rels",
            rels(n, &[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        xml(
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{}" xmlns:r="{}"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Notes" sheetId="2" r:id="rId2"/></sheets><calcPr calcId="191029"/></workbook>"#,
                n.s, n.r
            ),
        ),
        xml(
            "xl/_rels/workbook.xml.rels",
            rels(
                n,
                &[
                    ("rId1", "worksheet", "worksheets/sheet1.xml"),
                    ("rId2", "worksheet", "worksheets/sheet2.xml"),
                    ("rId3", "calcChain", "calcChain.xml"),
                ],
            ),
        ),
        xml(
            DATA,
            sheet_part(n, &format!("<sheetData>{data_rows}</sheetData>")),
        ),
        xml(
            NOTES,
            sheet_part(n, &format!("<sheetData>{notes_rows}</sheetData>")),
        ),
        xml(
            "xl/calcChain.xml",
            format!(
                r#"<calcChain xmlns="{}"><c r="D2" i="1"/><c r="A1" i="2"/></calcChain>"#,
                n.s
            ),
        ),
    ])
}

const DATA_ROWS: &str = concat!(
    r#"<row r="2"><c r="B2"><v>10</v></c><c r="C2"><v>20</v></c><c r="D2"><f>SUM(B2:C2)</f><v>30</v></c></row>"#,
    r#"<row r="3"><c r="B3"><v>1</v></c><c r="C3"><v>2</v></c><c r="D3"><f>SUM(B3:C3)</f><v>3</v></c></row>"#,
    r#"<row r="4"><c r="B4"><f>SUM(B2:B3)</f><v>11</v></c><c r="C4" t="str"><f>"B3"&amp;LOG10(B3)&amp;SUM($A:$A)&amp;SUM(2:3)</f><v>B30</v></c><c r="D4"><f t="array" ref="D4:D5">B2:B3*2</f><v>20</v></c></row>"#,
    r#"<row r="5"><c r="D5"><v>2</v></c></row>"#,
);

#[test]
fn insert_rows_moves_the_references_of_each_formula_that_names_the_sheet() {
    let input = book(
        DATA_ROWS,
        r#"<row r="1"><c r="A1"><f>Data!B3+'Data'!$C$4+Notes!A9+B3</f><v>0</v></c></row>"#,
    );
    let outcome = edit(&input, &insert("Data", 3, 1));
    let data = part(outcome.bytes(), DATA);
    for formula in [
        "<f>SUM(B2:C2)</f>",
        "<f>SUM(B4:C4)</f>",
        "<f>SUM(B2:B4)</f>",
        r#"<f>"B3"&amp;LOG10(B4)&amp;SUM($A:$A)&amp;SUM(2:4)</f>"#,
        r#"<f t="array" ref="D5:D6">B2:B4*2</f>"#,
    ] {
        assert!(data.contains(formula), "{formula} is not in {data}");
    }
    assert!(part(outcome.bytes(), NOTES).contains("<f>Data!B4+'Data'!$C$5+Notes!A9+B3</f>"));
    assert!(!names(outcome.bytes()).contains(&"xl/calcChain.xml".to_owned()));
    assert!(part(outcome.bytes(), "xl/workbook.xml").contains(r#"fullCalcOnLoad="1""#));
}

#[test]
fn insert_rows_keeps_formulas_that_name_other_sheets() {
    let input = book(
        r#"<row r="1"><c r="A1"><v>1</v></c></row><row r="2"><c r="A2"><v>2</v></c></row>"#,
        r#"<row r="1"><c r="A1"><f>SUM(A2:A9)</f><v>0</v></c></row>"#,
    );
    let outcome = edit(&input, &insert("Data", 2, 1));
    assert_eq!(changed_entries(&input, outcome.bytes()), [DATA]);
}

#[test]
fn row_edits_refuse_formulas_they_cannot_move() {
    let shared = DATA_ROWS.replace(
        "<f>SUM(B3:C3)</f>",
        r#"<f t="shared" ref="D3:D4" si="0">SUM(B3:C3)</f>"#,
    );
    let notes = r#"<row r="1"><c r="A1"><v>0</v></c></row>"#;
    assert_eq!(
        code(&book(&shared, notes), &insert("Data", 3, 1)),
        "E_UNSUPPORTED_EDIT"
    );
    let span = r#"<row r="1"><c r="A1"><f>SUM(Data:Notes!B3)</f><v>0</v></c></row>"#;
    assert_eq!(
        code(&book(DATA_ROWS, span), &insert("Data", 3, 1)),
        "E_UNSUPPORTED_EDIT"
    );
    let last = r#"<row r="1"><c r="A1"><f>SUM(Data!B1048576)</f><v>0</v></c></row>"#;
    assert_eq!(
        code(&book(DATA_ROWS, last), &insert("Data", 3, 1)),
        "E_INVALID_VALUE"
    );
    assert_eq!(
        code(&book(DATA_ROWS, notes), &super::xlsx::delete("Data", 3, 1)),
        "E_UNSUPPORTED_EDIT"
    );
}
