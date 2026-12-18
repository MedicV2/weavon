use weavon_core::revision::EditChange;

use super::xlsx::{SALES, code, edit, string, values};
use super::{STRICT, TRANSITIONAL, changed_entries, loc, part, patched, workbook};
use crate::edit::{CellTarget, XlsxEdit};

const STRINGS: &str = "xl/sharedStrings.xml";

fn replace(target: &str, find: &str, new: &str, all: bool) -> XlsxEdit {
    XlsxEdit::ReplaceText {
        target: CellTarget::Part(loc(&format!("book.xlsx#{target}")).part().clone()),
        find: find.to_owned(),
        replace: new.to_owned(),
        all,
    }
}

#[test]
fn replace_text_cuts_the_runs_of_a_shared_string_into_a_new_item() {
    for names in [TRANSITIONAL, STRICT] {
        let input = workbook(names, false);
        let outcome = edit(
            &input,
            &replace("Sales/A1:B2", "lo {{name", "p {{who", false),
        );
        let output = outcome.bytes();
        let strings = part(output, STRINGS);
        assert!(
            strings.contains(r#"count="4" uniqueCount="5""#),
            "{strings}"
        );
        assert!(strings.ends_with(
            r#"<si><t>{{amount}}</t></si><si><r><rPr><b/></rPr><t xml:space="preserve">Help {{who</t></r><r><t>}}</t></r></si></sst>"#
        ), "{strings}");
        assert!(strings.contains(
            r#"<si><r><rPr><b/></rPr><t xml:space="preserve">Hello </t></r><r><t>{{name}}</t></r></si>"#
        ));
        assert!(part(output, SALES).contains(r#"<c r="A2" s="1" t="s"><v>4</v></c>"#));
        let rows = values(output, "Sales");
        assert_eq!(rows[1][0], string("Help {{who}}"));
        assert_eq!(rows[0][0], string("Region"));
        assert_eq!(changed_entries(&input, output), [STRINGS, SALES]);
        assert!(matches!(
            outcome.receipt().changes.as_slice(),
            [EditChange::Replaced { .. }]
        ));
    }
}

#[test]
fn replace_text_keeps_the_text_of_other_cells_that_share_the_string() {
    let base = workbook(TRANSITIONAL, false);
    let sales = part(&base, SALES).replace(
        r#"<c r="C1" s="1"><v>45000</v></c>"#,
        r#"<c r="C1" t="s"><v>0</v></c>"#,
    );
    let input = patched(&base, &[(SALES, Some(&sales))]);
    let output = edit(&input, &replace("Sales/A1:A1", "Region", "Area", false)).into_bytes();
    let rows = values(&output, "Sales");
    assert_eq!(rows[0][0], string("Area"));
    assert_eq!(rows[0][2], string("Region"));
    assert!(part(&output, STRINGS).ends_with("<si><t>Area</t></si></sst>"));
}

#[test]
fn replace_text_edits_an_inline_string_in_place() {
    let input = workbook(TRANSITIONAL, false);
    let output = edit(&input, &replace("Sales/A5:A5", "owes", "pays", false)).into_bytes();
    assert!(part(&output, SALES).contains(
        r#"<c r="A5" t="inlineStr"><is><t>Note: {{ name }} pays {{amount}}</t></is></c>"#
    ));
    assert_eq!(changed_entries(&input, &output), [SALES]);
}

#[test]
fn replace_text_with_all_changes_each_match_in_the_range() {
    let input = workbook(TRANSITIONAL, false);
    let outcome = edit(&input, &replace("Sales/A1:C5", "{{", "<<", true));
    let rows = values(outcome.bytes(), "Sales");
    assert_eq!(rows[1][0], string("Hello <<name}}"));
    assert_eq!(rows[1][1], string("<<amount}}"));
    assert_eq!(rows[4][0], string("Note: << name }} owes <<amount}}"));
    assert_eq!(outcome.receipt().changes.len(), 3);
    assert!(part(outcome.bytes(), STRINGS).contains(r#"uniqueCount="6""#));
}

#[test]
fn replace_text_refuses_a_missing_a_repeated_or_an_unsafe_match() {
    let input = workbook(TRANSITIONAL, false);
    assert_eq!(
        code(&input, &replace("Sales/A1:C5", "absent", "x", false)),
        "E_NOT_FOUND"
    );
    assert_eq!(
        code(&input, &replace("Sales/A1:C5", "{{", "<<", false)),
        "E_AMBIGUOUS_LOCATOR"
    );
    assert_eq!(
        code(&input, &replace("Sales/A1:C5", "", "x", false)),
        "E_INVALID_VALUE"
    );
    assert_eq!(
        code(&input, &replace("Sales/A1:A1", "Region", "\u{1}", false)),
        "E_INVALID_VALUE"
    );
    let strings = part(&input, STRINGS).replace(
        "<si><t>Region</t></si>",
        r#"<si><t>Region</t><rPh sb="0" eb="6"><t>reejon</t></rPh></si>"#,
    );
    let phonetic = patched(&input, &[(STRINGS, Some(&strings))]);
    assert_eq!(
        code(&phonetic, &replace("Sales/A1:A1", "Region", "Area", false)),
        "E_UNSUPPORTED_EDIT"
    );
}

#[test]
fn replace_text_requests_recalculation_on_open() {
    let input = workbook(TRANSITIONAL, true);
    let output = edit(&input, &replace("Sales/A1:A1", "Region", "Area", false));
    let book = part(output.bytes(), "xl/workbook.xml");
    assert!(book.contains(r#"fullCalcOnLoad="1""#), "{book}");
}

#[test]
fn replace_text_inserts_shared_strings_before_extensions() {
    let base = workbook(TRANSITIONAL, false);
    let strings = part(&base, STRINGS).replace("</sst>", "<extLst/></sst>");
    let input = patched(&base, &[(STRINGS, Some(&strings))]);
    let output = edit(&input, &replace("Sales/A1:A1", "Region", "Area", false));
    let strings = part(output.bytes(), STRINGS);
    assert!(
        strings.ends_with("<si><t>Area</t></si><extLst/></sst>"),
        "{strings}"
    );
}
