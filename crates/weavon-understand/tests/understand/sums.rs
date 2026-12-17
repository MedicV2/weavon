use weavon_pages::Page;
use weavon_understand::{
    Amount, SumAxis, SumCheck, TableReport, UnderstandOptions, understand_page,
};

use crate::common::{SERIF, SERIF_BOLD, context, page, rule, text};

#[test]
fn printed_numbers_read_as_exact_amounts() {
    let cases = [
        ("(1,234.50)", Some("-1234.5")),
        ("-$1,234.5", Some("-1234.5")),
        ("$ 12", Some("12")),
        ("\u{2212}7", Some("-7")),
        ("45%", Some("45")),
        ("1.234,5", Some("1234.5")),
        ("1\u{a0}234,5", Some("1234.5")),
        ("\u{20ac} 3,00", Some("3")),
        ("1,234", Some("1234")),
        ("12,5", Some("12.5")),
        ("1.234", Some("1.234")),
        ("1.234.567", Some("1234567")),
        (".5", Some("0.5")),
        ("1.", None),
        ("--5", None),
        ("1,23,456", None),
        ("1.2,3.4", None),
        ("12 apples", None),
        ("", None),
    ];
    for (text, expected) in cases {
        let read = Amount::parse(text).map(|amount| amount.to_string());

        assert_eq!(read.as_deref(), expected, "{text:?}");
    }
}

fn ledger(rows: &[[&str; 4]]) -> Page {
    let mut page = page(1);
    let bottom = 100.0 + 20.0 * rows.len() as f32;
    for index in 0..=rows.len() {
        let y = 100.0 + 20.0 * index as f32;
        rule(&mut page, 72.0, y, 472.0, y);
    }
    for x in [72.0, 172.0, 272.0, 372.0, 472.0] {
        rule(&mut page, x, 100.0, x, bottom);
    }
    for (index, row) in rows.iter().enumerate() {
        let font = if index == 0 { SERIF_BOLD } else { SERIF };
        let baseline = 114.0 + 20.0 * index as f32;
        for (column, cell) in row.iter().enumerate() {
            text(
                &mut page,
                font,
                10.0,
                76.0 + 100.0 * column as f32,
                baseline,
                cell,
            );
        }
    }
    page
}

fn report(page: &Page, check_table_sums: bool) -> TableReport {
    let mut options = UnderstandOptions::default();
    options.check_table_sums = check_table_sums;
    let understood = understand_page(page, None, &options, &context()).unwrap();
    understood
        .blocks
        .into_iter()
        .find_map(|block| block.table)
        .unwrap()
}

fn checks(report: &TableReport) -> Vec<(SumAxis, usize, usize, String, String, bool)> {
    report
        .sums
        .iter()
        .map(|check: &SumCheck| {
            (
                check.axis,
                check.row,
                check.column,
                check.stated.to_string(),
                check.computed.to_string(),
                check.holds(),
            )
        })
        .collect()
}

const QUARTERS: [[&str; 4]; 4] = [
    ["Item", "Q1", "Q2", "Total"],
    ["Apples", "1,200.50", "300", "1,500.50"],
    ["Pears", "(200)", "50", "(150)"],
    ["Total", "1,000.50", "350", "1,350.50"],
];

#[test]
fn the_totals_of_a_table_match_their_rows_and_columns() {
    let report = report(&ledger(&QUARTERS), true);

    let ok = |axis, row, column, value: &str| (axis, row, column, value.into(), value.into(), true);
    assert_eq!(
        checks(&report),
        [
            ok(SumAxis::Column, 3, 1, "1000.5"),
            ok(SumAxis::Column, 3, 2, "350"),
            ok(SumAxis::Column, 3, 3, "1350.5"),
            ok(SumAxis::Row, 1, 3, "1500.5"),
            ok(SumAxis::Row, 2, 3, "-150"),
            ok(SumAxis::Row, 3, 3, "1350.5"),
        ]
    );
}

#[test]
fn a_wrong_total_fails_its_row_and_its_column() {
    let mut rows = QUARTERS;
    rows[3][2] = "340";

    let report = report(&ledger(&rows), true);

    let failed: Vec<_> = checks(&report)
        .into_iter()
        .filter(|check| !check.5)
        .collect();
    assert_eq!(
        failed,
        [
            (SumAxis::Column, 3, 2, "340".into(), "350".into(), false),
            (SumAxis::Row, 3, 3, "1350.5".into(), "1340.5".into(), false),
        ]
    );
}

#[test]
fn a_grand_total_sums_the_rows_above_its_subtotals() {
    let rows = [
        ["Item", "Cost", "", ""],
        ["Rent", "10", "", ""],
        ["Power", "20", "", ""],
        ["Subtotal", "30", "", ""],
        ["Travel", "5", "", ""],
        ["Grand total", "35", "", ""],
    ];

    let report = report(&ledger(&rows), true);

    assert_eq!(
        checks(&report),
        [
            (SumAxis::Column, 3, 1, "30".into(), "30".into(), true),
            (SumAxis::Column, 5, 1, "35".into(), "35".into(), true),
        ]
    );
}

#[test]
fn table_totals_are_checked_only_on_request() {
    assert!(report(&ledger(&QUARTERS), false).sums.is_empty());
}

#[test]
fn a_table_with_columns_out_of_order_gets_no_sum_checks() {
    let mut page = ledger(&QUARTERS);
    let wide = "overflow".repeat(13);
    let cell = text(&mut page, SERIF, 10.0, 40.0, 154.0, &wide);
    assert!((272.0..372.0).contains(&cell.center().x()));

    let report = report(&page, true);

    assert!(!report.columns_in_order);
    assert!(report.sums.is_empty());
}
