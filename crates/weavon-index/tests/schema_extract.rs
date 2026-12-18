//! Extraction of JSON Schema fields from documents, checked against
//! hand-checked results and a generated corpus with known values.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use std::collections::BTreeMap;

use common::SplitMix64;
use weavon_ast::json::{JsonWriter, parse_value};
use weavon_core::CancelToken;
use weavon_index::{Conflict, DocumentText, Extraction, FieldValue, IndexError, Interrupt, Schema};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/schema/");

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{FIXTURES}{name}")).unwrap()
}

fn schema(name: &str) -> Schema {
    Schema::parse(&fixture(&format!("{name}.schema.json"))).unwrap()
}

fn document(text: &str) -> DocumentText {
    let (title, body) = text.split_once('\n').unwrap_or((text, ""));
    DocumentText::from_plain_text("text", title, body)
}

fn extract(schema: &Schema, path: &str, text: &str) -> Extraction {
    schema
        .extract(path, &document(text), &Interrupt::none())
        .unwrap()
}

fn compact(json: &str) -> String {
    let tape = parse_value(json, 64).unwrap();
    let mut out = JsonWriter::new();
    out.value(tape.root());
    out.into_string()
}

#[test]
fn each_fixture_gives_its_checked_result() {
    for (schema_name, name) in [
        ("invoice", "invoice-acme"),
        ("invoice", "invoice-northwind"),
        ("invoice", "receipt-berlin"),
        ("invoice", "invoice-faults"),
        ("contract", "contract-supply"),
    ] {
        let found = extract(
            &schema(schema_name),
            &format!("{name}.txt"),
            &fixture(&format!("{name}.txt")),
        );
        assert_eq!(
            found.to_json(),
            compact(&fixture(&format!("{name}.expected.json"))),
            "{name}"
        );
    }
}

#[test]
fn each_value_is_the_text_at_its_locator() {
    for name in [
        "invoice-acme",
        "invoice-northwind",
        "receipt-berlin",
        "invoice-faults",
    ] {
        let text = fixture(&format!("{name}.txt"));
        let document = document(&text);
        let found = extract(&schema("invoice"), "doc.txt", &text);
        for evidence in &found.evidence {
            let (_, locator) = evidence.locator.split_once('#').unwrap();
            let block = document
                .blocks
                .iter()
                .find(|block| block.locator.as_str() == locator)
                .unwrap();
            assert_eq!(block.text[evidence.span.clone()], evidence.text, "{name}");
            assert_eq!(
                found.get(&evidence.pointer),
                Some(&evidence.value),
                "{name}"
            );
        }
    }
}

#[test]
fn faults_give_conflicts_and_take_no_side() {
    let found = extract(
        &schema("invoice"),
        "invoice-faults.txt",
        &fixture("invoice-faults.txt"),
    );
    assert_eq!(found.get("/total"), None);
    assert!(found.missing_required.is_empty());
    let kinds: Vec<(&str, &str)> = found
        .conflicts
        .iter()
        .map(|conflict| match conflict {
            Conflict::Values { pointer, .. } => (pointer.as_str(), "values"),
            Conflict::Check { pointer, rule, .. } => (pointer.as_str(), *rule),
            _ => unreachable!("only two kinds exist"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("/line_items/1/amount", "x-product"),
            ("/total", "values"),
            ("/due_date", "x-not-before"),
        ]
    );
    assert_eq!(
        found.get("/line_items/1/amount"),
        Some(&FieldValue::Number("43".into()))
    );
}

#[test]
fn absent_values_stay_absent() {
    let invoice = schema("invoice");
    let found = extract(
        &invoice,
        "empty.txt",
        "INVOICE\n\nThank you for your order.",
    );
    assert_eq!(found.data, FieldValue::Object(Vec::new()));
    assert!(found.evidence.is_empty());
    assert_eq!(
        found.missing_required,
        ["/invoice_number", "/invoice_date", "/total"]
    );
    let found = extract(
        &invoice,
        "draft.txt",
        "INVOICE\n\nInvoice No: 12345\nInvoice Date: next week\nCurrency: CHF\nTotal: TBD\nPaid: maybe\n\nBill To:\nAttn: Accounts",
    );
    assert_eq!(found.data, FieldValue::Object(Vec::new()));
    assert_eq!(
        found.missing_required,
        ["/invoice_number", "/invoice_date", "/total"]
    );
    let found = extract(
        &invoice,
        "late.txt",
        "INVOICE\n\nTotal:\nsee the attached statement\n\nThe Total is about 400.",
    );
    assert_eq!(found.get("/total"), None);
}

#[test]
fn the_pairs_of_one_line_give_one_value_each() {
    let invoice = schema("invoice");
    let found = extract(
        &invoice,
        "a.pdf",
        "Invoice\nInvoice No.: INV-20023 Date of Issue: 2026-01-10 Subtotal: £ 10,615.44 \
         Sales Tax: £ 793.79 Total Due: £ 11,409.23",
    );
    assert_eq!(found.get("/invoice_number"), Some(&text("INV-20023")));
    assert_eq!(found.get("/invoice_date"), Some(&text("2026-01-10")));
    assert_eq!(found.get("/subtotal"), Some(&number("10615.44")));
    assert_eq!(found.get("/tax"), Some(&number("793.79")));
    assert_eq!(found.get("/total"), Some(&number("11409.23")));
    assert_eq!(found.conflicts, []);
    let total = found
        .evidence
        .iter()
        .find(|e| e.pointer == "/total")
        .unwrap();
    assert_eq!(total.text, "£ 11,409.23");
}

#[test]
fn a_remark_in_parentheses_after_an_amount_is_not_part_of_it() {
    let invoice = schema("invoice");
    let found = extract(
        &invoice,
        "a.txt",
        "Invoice\nSubtotal: £100.00\n\nSales Tax: £20.00 (20 %)\n\nTotal Due: £120.00 (incl. VAT)",
    );
    assert_eq!(found.get("/tax"), Some(&number("20")));
    assert_eq!(found.get("/total"), Some(&number("120")));
    let total = found
        .evidence
        .iter()
        .find(|e| e.pointer == "/total")
        .unwrap();
    assert_eq!(total.text, "£120.00");
    let found = extract(&invoice, "a.txt", "Invoice\nTotal Due: (incl. VAT)");
    assert_eq!(found.get("/total"), None);
    let found = extract(
        &invoice,
        "a.txt",
        "Invoice\nThe total due is £120.00 (incl. VAT).\n\nAmount Due £120.00 (incl. VAT)",
    );
    assert_eq!(found.get("/total"), Some(&number("120")));
    assert_eq!(found.evidence.len(), 1);
}

#[test]
fn the_same_input_gives_the_same_json() {
    let invoice = schema("invoice");
    let text = fixture("invoice-acme.txt");
    let first = extract(&invoice, "a.txt", &text).to_json();
    for _ in 0..3 {
        assert_eq!(extract(&schema("invoice"), "a.txt", &text).to_json(), first);
    }
}

#[test]
fn a_cancelled_interrupt_stops_the_extraction() {
    let token = CancelToken::new();
    token.cancel();
    let interrupt = Interrupt::none().with_cancel(token);
    let result =
        schema("invoice").extract("a.txt", &document(&fixture("invoice-acme.txt")), &interrupt);
    assert!(matches!(result, Err(IndexError::Cancelled)));
}

#[test]
fn a_schema_error_names_its_place() {
    let error = Schema::parse(
        r#"{"type": "object", "properties": {"total": {"type": "number", "x-sum": ["memo"]}, "memo": {"type": "string"}}}"#,
    )
    .err()
    .unwrap();
    let IndexError::InvalidSchema { pointer, .. } = &error else {
        panic!("{error}");
    };
    assert_eq!(pointer, "/properties/total");
}

const CUSTOMERS: &[&str] = &[
    "Northwind Traders",
    "Contoso Pharmacy",
    "Harbor Foods LLC",
    "Smith, Jones & Co.",
    "Blue Ridge Clinic",
    "Kestrel Labs GmbH",
    "Oak & Iron Works",
    "Lumen Retail Ltd.",
];
const ITEMS: &[&str] = &[
    "Consulting hours",
    "Hex bolts M8, box of 100",
    "Paper, A4, 500 sheets",
    "Annual support plan",
    "Pallet wrap",
    "Safety gloves, pair",
    "Server rack 42U",
    "Travel expenses",
    "Label printer ribbon",
    "Cable ties 200 mm",
];
const MONTHS: &[&str] = &[
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const TAX_RATES: &[(i64, &str)] = &[
    (0, "0%"),
    (500, "5%"),
    (725, "7.25%"),
    (800, "8%"),
    (1900, "19%"),
    (2000, "20%"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    Pipe,
    Columns,
    TabsEu,
    Lines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    Clean,
    NoTotal,
    TwoTotals,
    WrongAmount,
    DueBeforeIssue,
}

struct Case {
    text: String,
    truth: BTreeMap<String, FieldValue>,
    fault: Fault,
    wrong_item: usize,
}

fn money(cents: i64) -> String {
    let whole = cents / 100;
    let fraction = cents % 100;
    if fraction == 0 {
        whole.to_string()
    } else if fraction % 10 == 0 {
        format!("{whole}.{}", fraction / 10)
    } else {
        format!("{whole}.{fraction:02}")
    }
}

fn grouped(cents: i64, group: char, decimal: char) -> String {
    let whole = (cents / 100).to_string();
    let mut out = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            out.push(group);
        }
        out.push(digit);
    }
    format!("{out}{decimal}{:02}", cents % 100)
}

fn written_date(rng: &mut SplitMix64, layout: Layout, (y, m, d): (u32, u32, u32)) -> String {
    match (layout, rng.below(3)) {
        (Layout::TabsEu, _) if d > 12 => format!("{d:02}.{m:02}.{y}"),
        (Layout::TabsEu, _) => format!("{d} {} {y}", MONTHS[m as usize - 1]),
        (_, 0) => format!("{y}-{m:02}-{d:02}"),
        (_, 1) => format!("{} {d}, {y}", MONTHS[m as usize - 1]),
        _ => format!("{d} {} {y}", &MONTHS[m as usize - 1][..3]),
    }
}

fn number(value: &str) -> FieldValue {
    FieldValue::Number(value.to_owned())
}

fn text(value: &str) -> FieldValue {
    FieldValue::String(value.to_owned())
}

fn generate(rng: &mut SplitMix64, index: usize) -> Case {
    let layout = *rng.pick(&[Layout::Pipe, Layout::Columns, Layout::TabsEu, Layout::Lines]);
    let fault = match rng.below(100) {
        0..4 => Fault::NoTotal,
        4..7 => Fault::TwoTotals,
        7..10 if layout != Layout::Lines => Fault::WrongAmount,
        10..13 => Fault::DueBeforeIssue,
        _ => Fault::Clean,
    };
    let mut truth = BTreeMap::new();
    let invoice_number = format!("INV-{:05}", 10_000 + index * 7);
    truth.insert("/invoice_number".to_owned(), text(&invoice_number));
    let issued = (2024, 1 + rng.below(11) as u32, 2 + rng.below(27) as u32);
    let due = if fault == Fault::DueBeforeIssue {
        (issued.0, issued.1, issued.2 - 1)
    } else {
        (issued.0, issued.1 + 1, issued.2)
    };
    let iso = |(y, m, d): (u32, u32, u32)| format!("{y}-{m:02}-{d:02}");
    truth.insert("/invoice_date".to_owned(), text(&iso(issued)));
    truth.insert("/due_date".to_owned(), text(&iso(due)));
    let currency = if layout == Layout::TabsEu {
        "EUR"
    } else {
        "USD"
    };
    let with_currency = rng.below(2) == 0;
    if with_currency {
        truth.insert("/currency".to_owned(), text(currency));
    }
    let customer = *rng.pick(CUSTOMERS);
    truth.insert("/bill_to/name".to_owned(), text(customer));
    let email = format!(
        "ap{index}@{}.example",
        customer
            .split(' ')
            .next()
            .unwrap()
            .to_lowercase()
            .trim_end_matches(',')
    );
    truth.insert("/bill_to/email".to_owned(), text(&email));

    let count = if layout == Layout::Lines {
        0
    } else {
        1 + rng.below(6)
    };
    let mut items = Vec::new();
    let wrong_item = rng.below(count.max(1));
    for item in 0..count {
        let quantity = 1 + rng.below(40) as i64;
        let price = 50 + rng.below(250_000) as i64;
        let mut amount = quantity * price;
        if fault == Fault::WrongAmount && item == wrong_item {
            amount += 100 * (1 + rng.below(9) as i64);
        }
        let description = *rng.pick(ITEMS);
        let pointer = format!("/line_items/{item}");
        truth.insert(format!("{pointer}/description"), text(description));
        truth.insert(format!("{pointer}/quantity"), number(&quantity.to_string()));
        truth.insert(format!("{pointer}/unit_price"), number(&money(price)));
        truth.insert(format!("{pointer}/amount"), number(&money(amount)));
        items.push((description, quantity, price, amount));
    }
    let subtotal = if items.is_empty() {
        5_000 + rng.below(900_000) as i64
    } else {
        items.iter().map(|item| item.3).sum()
    };
    let &(rate, rate_text) = rng.pick(TAX_RATES);
    let tax = (subtotal * rate + 5_000) / 10_000;
    let total = subtotal + tax;
    truth.insert("/subtotal".to_owned(), number(&money(subtotal)));
    truth.insert("/tax".to_owned(), number(&money(tax)));
    if fault == Fault::Clean || fault == Fault::WrongAmount || fault == Fault::DueBeforeIssue {
        truth.insert("/total".to_owned(), number(&money(total)));
    }
    let paid = match rng.below(3) {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    };
    if let Some(paid) = paid {
        truth.insert("/paid".to_owned(), FieldValue::Bool(paid));
    }

    let eu = layout == Layout::TabsEu;
    let amount = |cents: i64, sign: bool| -> String {
        match (eu, sign) {
            (true, true) => format!("{} \u{20AC}", grouped(cents, '.', ',')),
            (true, false) => grouped(cents, '.', ','),
            (false, true) => format!("${}", grouped(cents, ',', '.')),
            (false, false) => grouped(cents, ',', '.'),
        }
    };
    let sign = rng.below(2) == 0;
    let number_label = *rng.pick(&[
        "Invoice No:",
        "Invoice #:",
        "Invoice Number:",
        "Invoice No.:",
    ]);
    let date_label = *rng.pick(&["Date of Issue:", "Issue Date:", "Invoice Date:"]);
    let due_label = *rng.pick(&["Due Date:", "Payment Due:"]);
    let total_label = *rng.pick(&["Total", "Total Due", "Amount Due", "Balance Due"]);
    let tax_label = match (eu, rate) {
        (true, _) => format!("VAT ({rate_text})"),
        (false, 0) => "Tax".to_owned(),
        (false, _) => format!("Sales Tax ({rate_text})"),
    };
    let name_label = *rng.pick(&["Company:", "Name:"]);

    let mut out = String::from("INVOICE\n\n");
    out.push_str("Remit to Ledger Supply Co., 9 Mill Road\n\n");
    out.push_str(&format!("{number_label} {invoice_number}\n"));
    out.push_str(&format!(
        "{date_label} {}\n",
        written_date(rng, layout, issued)
    ));
    out.push_str(&format!("{due_label} {}\n", written_date(rng, layout, due)));
    if with_currency {
        out.push_str(&format!("Currency: {currency}\n"));
    }
    if rng.below(2) == 0 {
        out.push_str(&format!("PO Number: PO-{}\n", 1000 + rng.below(9000)));
    }
    if rng.below(3) == 0 {
        out.push_str(&format!(
            "Order Date: {}\n",
            written_date(rng, layout, (2023, 12, 5))
        ));
    }
    out.push_str(&format!(
        "\nBill To:\n{name_label} {customer}\nEmail: {email}\n"
    ));
    if rng.below(2) == 0 {
        out.push_str(&format!(
            "Ship To:\n{name_label} {}\nEmail: dock{index}@ship.example\n",
            rng.pick(CUSTOMERS)
        ));
    }
    out.push('\n');
    match layout {
        Layout::Pipe => {
            out.push_str("| Description | Qty | Unit Price | Amount |\n|---|--:|--:|--:|\n");
            for (description, quantity, price, line) in &items {
                out.push_str(&format!(
                    "| {description} | {quantity} | {} | {} |\n",
                    amount(*price, sign),
                    amount(*line, sign)
                ));
            }
            out.push_str(&format!("| | | Subtotal | {} |\n", amount(subtotal, sign)));
            out.push_str(&format!("| | | {tax_label} | {} |\n", amount(tax, sign)));
        }
        Layout::Columns => {
            out.push_str(&format!(
                "{:<28}{:>10}{:>16}{:>16}\n",
                "Item", "Quantity", "Rate", "Line Total"
            ));
            for (description, quantity, price, line) in &items {
                out.push_str(&format!(
                    "{description:<28}{quantity:>10}{:>16}{:>16}\n",
                    amount(*price, sign),
                    amount(*line, sign)
                ));
            }
            out.push_str(&format!("\nSubtotal    {}\n", amount(subtotal, sign)));
            out.push_str(&format!("{tax_label}    {}\n", amount(tax, sign)));
        }
        Layout::TabsEu => {
            out.push_str("Item\tQty\tPrice\tLine Total\n");
            for (description, quantity, price, line) in &items {
                out.push_str(&format!(
                    "{description}\t{quantity}\t{}\t{}\n",
                    amount(*price, sign),
                    amount(*line, sign)
                ));
            }
            out.push_str(&format!("\nSubtotal: {}\n", amount(subtotal, sign)));
            out.push_str(&format!("{tax_label}: {}\n", amount(tax, sign)));
        }
        Layout::Lines => {
            out.push_str("Services for the period as agreed.\n\n");
            out.push_str(&format!("Subtotal: {}\n", amount(subtotal, sign)));
            out.push_str(&format!("{tax_label}: {}\n", amount(tax, sign)));
        }
    }
    if rng.below(3) == 0 {
        out.push_str(&format!("Previous Balance: {}\n", amount(total / 3, sign)));
    }
    if rng.below(3) == 0 {
        out.push_str(&format!("Total Weight: {} kg\n", 1 + rng.below(500)));
    }
    if fault != Fault::NoTotal {
        out.push_str(&format!("{total_label}: {}\n", amount(total, sign)));
    }
    if let Some(paid) = paid {
        out.push_str(if paid { "Paid: Yes\n" } else { "Paid: No\n" });
    }
    if fault == Fault::TwoTotals {
        out.push_str(&format!(
            "\n# Remittance\n\n{total_label}: {}\n",
            amount(total + 1_000, sign)
        ));
    }
    Case {
        text: out,
        truth,
        fault,
        wrong_item,
    }
}

fn leaves(value: &FieldValue, pointer: &str, out: &mut BTreeMap<String, FieldValue>) {
    match value {
        FieldValue::Object(entries) => {
            for (name, value) in entries {
                leaves(value, &format!("{pointer}/{name}"), out);
            }
        }
        FieldValue::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                leaves(value, &format!("{pointer}/{index}"), out);
            }
        }
        leaf => {
            out.insert(pointer.to_owned(), leaf.clone());
        }
    }
}

#[test]
fn a_generated_corpus_gives_its_known_values() {
    let invoice = schema("invoice");
    let mut rng = SplitMix64::new(0x5EED_0F1A_2B3C);
    let mut numbers = 0usize;
    let mut numbers_right = 0usize;
    let mut fields = 0usize;
    let mut fields_right = 0usize;
    let mut invented = Vec::new();
    let mut faults = BTreeMap::new();
    for index in 0..400 {
        let case = generate(&mut rng, index);
        *faults.entry(format!("{:?}", case.fault)).or_insert(0usize) += 1;
        let path = format!("gen/inv-{index:04}.txt");
        let found = extract(&invoice, &path, &case.text);
        let mut got = BTreeMap::new();
        leaves(&found.data, "", &mut got);
        assert_eq!(got.len(), found.evidence.len(), "{path}");
        for (pointer, value) in &got {
            if case.truth.get(pointer) != Some(value) {
                invented.push(format!("{path} {pointer} {value:?}"));
            }
        }
        for (pointer, value) in &case.truth {
            let right = got.get(pointer) == Some(value);
            fields += 1;
            fields_right += usize::from(right);
            if matches!(value, FieldValue::Number(_)) {
                numbers += 1;
                numbers_right += usize::from(right);
            }
        }
        let mut conflicts: Vec<(String, &str)> = found
            .conflicts
            .iter()
            .map(|conflict| match conflict {
                Conflict::Values { pointer, .. } => (pointer.clone(), "values"),
                Conflict::Check { pointer, rule, .. } => (pointer.clone(), *rule),
                _ => unreachable!("only two kinds exist"),
            })
            .collect();
        conflicts.sort();
        let want: Vec<(String, &str)> = match case.fault {
            Fault::Clean | Fault::NoTotal => Vec::new(),
            Fault::TwoTotals => vec![("/total".to_owned(), "values")],
            Fault::WrongAmount => vec![(
                format!("/line_items/{}/amount", case.wrong_item),
                "x-product",
            )],
            Fault::DueBeforeIssue => vec![("/due_date".to_owned(), "x-not-before")],
        };
        assert_eq!(conflicts, want, "{path}\n{}", case.text);
        let missing: &[&str] = if case.fault == Fault::NoTotal {
            &["/total"]
        } else {
            &[]
        };
        assert_eq!(found.missing_required, missing, "{path}");
    }
    assert!(invented.is_empty(), "{invented:#?}");
    assert!(faults.len() == 5, "{faults:?}");
    let accuracy = numbers_right as f64 / numbers as f64;
    println!(
        "numbers {numbers_right}/{numbers} ({:.2}%), fields {fields_right}/{fields}, invented 0, faults {faults:?}",
        accuracy * 100.0
    );
    assert!(accuracy >= 0.995, "{numbers_right}/{numbers}");
}
