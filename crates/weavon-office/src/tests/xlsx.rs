use super::*;

#[test]
fn xlsx_reads_serials_sparse_cells_and_fonts() {
    let bytes = xlsx(
        r#"<c r="C3" t="s"><v>0</v></c><c r="D3" s="0"><v>43363</v></c><c r="D4"><v>35287</v></c><c r="E6" />"#,
        "<si><r><t>00</t></r><r><t>1</t></r></si>",
        "worksheets/sheet.xml",
    );
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        doc.blocks[0],
        Block::header(
            2,
            Attr::new("sheet-1", vec![], vec![]),
            vec![
                Inline::Str("Data".into()),
                Inline::Space,
                Inline::Str("Set".into())
            ]
        )
    );
    let Block::Table(table) = &doc.blocks[1] else {
        panic!("table")
    };
    assert_eq!(table.col_specs.len(), 3);
    assert_eq!(table.bodies[0].body.len(), 1);
    assert_eq!(
        table.head.rows[0].cells[0].content,
        [Block::Plain(vec![Inline::Str("001".into())])]
    );
    assert_eq!(
        table.head.rows[0].cells[1].content,
        [Block::Plain(vec![Inline::Str("43363".into())])]
    );
    assert_eq!(
        table.bodies[0].body[0].cells[1].content,
        [Block::Plain(vec![Inline::Str("35287".into())])]
    );
    assert_eq!(
        table.bodies[0].body[0].cells[2].content,
        [Block::Plain(vec![])]
    );
}

#[test]
fn xlsx_resolves_absolute_targets_and_reports_missing_entries() {
    let bytes = xlsx("", "", "/xl/worksheets/sheet.xml");
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(doc.blocks.len(), 1);
    let missing = xlsx("", "", "/xl/worksheets/missing.xml");
    let error = read("xlsx", &missing, &mut Context::pure()).unwrap_err();
    assert_eq!(error.exit_code(), 64);
    assert!(
        error
            .to_string()
            .contains("Entry not found: xl/worksheets/missing.xml")
    );
}

#[test]
fn xlsx_checks_full_extent_before_filling_gaps() {
    let bytes = xlsx(
        r#"<c r="A1"><v>1</v></c><c r="XFD1048576"><v>2</v></c>"#,
        "",
        "worksheets/sheet.xml",
    );
    let error = read("xlsx", &bytes, &mut Context::pure()).unwrap_err();
    assert!(error.to_string().contains("cell limit"));
}

#[test]
fn xlsx_charges_decoded_shared_string_for_each_reference() {
    let strings = format!("<si><t>{}</t></si>", "x".repeat(1024));
    let mut cells = String::new();
    for row in 1..=32 {
        write!(cells, r#"<c r="A{row}" t="s"><v>0</v></c>"#).unwrap();
    }
    let bytes = xlsx(&cells, &strings, "worksheets/sheet.xml");
    let mut context = Context::pure();
    context.limits.max_input_size = 8 * 1024;
    assert!(
        read("xlsx", &bytes, &mut context)
            .unwrap_err()
            .to_string()
            .contains("Shared strings exceed")
    );
}

#[test]
fn xlsx_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = Context::pure();
        context.set_conversion_limits(ConversionLimits::restricted());
        context.limits.max_nesting_depth = 2100;
        let deep = |depth| {
            format!(
                "<si>{}<t>ignored</t>{}</si>",
                "<x>".repeat(depth),
                "</x>".repeat(depth)
            )
        };
        let cells = r#"<c r="A1" t="s"><v>0</v></c>"#;
        let doc = read(
            "xlsx",
            &xlsx(cells, &deep(2000), "worksheets/sheet.xml"),
            &mut context,
        )
        .unwrap();
        assert_eq!(doc.blocks.len(), 2);
        drop(doc);
        assert!(
            read(
                "xlsx",
                &xlsx(cells, &deep(2100), "worksheets/sheet.xml"),
                &mut context
            )
            .is_err()
        );
    });
}

#[test]
fn xlsx_accepts_dense_sheet_with_zero_padding_budget() {
    let mut cells = String::new();
    for row in 1..=450 {
        for col in 1..=450 {
            let (first, second) = ((col - 1) / 26, (col - 1) % 26);
            let second = char::from(b'A' + second as u8);
            let first = if first == 0 {
                String::new()
            } else {
                char::from(b'A' + (first - 1) as u8).to_string()
            };
            write!(cells, r#"<c r="{first}{second}{row}"><v>1</v></c>"#).unwrap();
        }
    }
    let bytes = xlsx(&cells, "", "worksheets/sheet.xml");
    let mut context = Context::pure();
    context.limits.max_table_cells = 0;
    let doc = read("xlsx", &bytes, &mut context).unwrap();
    let Block::Table(table) = &doc.blocks[1] else {
        panic!("table")
    };
    let rows = table.head.rows.iter().chain(&table.bodies[0].body);
    assert_eq!(rows.clone().count(), 450);
    assert!(rows.clone().all(|row| row.cells.len() == 450));
    assert_eq!(
        rows.last().unwrap().cells[449].content,
        [Block::Plain(vec![Inline::Str("1".into())])]
    );
}

#[test]
fn xlsx_trims_trailing_rows_without_visible_text() {
    let bytes = xlsx(
        concat!(
            r#"<c r="A1" /><c r="A2"><v>2</v></c><c r="B2" s="0" />"#,
            r#"<c r="A3" s="0" /><c r="A4" s="0" t="str"><v> </v></c>"#,
            r#"<c r="C5" t="str"><v> &#xA; </v></c>"#,
        ),
        "",
        "worksheets/sheet.xml",
    );
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    let Block::Table(table) = &doc.blocks[1] else {
        panic!("table")
    };
    assert_eq!(table.head.rows[0].cells[0].content, [Block::Plain(vec![])]);
    assert_eq!(table.col_specs.len(), 3);
    assert_eq!(table.bodies[0].body.len(), 1);
    assert_eq!(
        table.bodies[0].body[0].cells[1].content,
        [Block::Plain(vec![])]
    );
}

#[test]
fn xlsx_native_resolves_absolute_targets() {
    let bytes = xlsx(r#"<c r="A1"><v>1</v></c>"#, "", "/xl/worksheets/sheet.xml");
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(first_row(&doc), [plain(&["1"])]);
    // An absolute target outside the package root is still an error.
    let bytes = xlsx("", "", "/../sheet.xml");
    assert!(read("xlsx", &bytes, &mut native()).is_err());
}

#[test]
fn xlsx_native_reads_inline_strings_and_rich_text_runs() {
    let cells = concat!(
        r#"<c r="A1" t="inlineStr"><is><t>Hello world</t></is></c>"#,
        r#"<c r="B1" t="inlineStr"><is><r><t>Hel</t></r><r><rPr><b /></rPr><t>lo</t></r></is></c>"#,
        r#"<c r="C1" t="s"><v>0</v></c>"#,
    );
    let strings =
        r#"<si><r><t xml:space="preserve">Big </t></r><r><t>Data</t></r><rPh><t>x</t></rPh></si>"#;
    let bytes = xlsx(cells, strings, "worksheets/sheet.xml");
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(
        first_row(&doc),
        [
            plain(&["Hello", "world"]),
            plain(&["Hello"]),
            plain(&["Big", "Data"]),
        ]
    );
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compat mode also reads inline strings and rich text runs.
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        first_row(&doc),
        [
            plain(&["Hello", "world"]),
            plain(&["Hello"]),
            plain(&["Big", "Data"]),
        ]
    );
}

#[test]
fn native_xlsx_uses_the_font_of_the_cell_format() {
    let bytes = xlsx_with_styles(
        r#"<c r="A1" s="1"><v>1</v></c><c r="B1" s="2"><v>2</v></c>"#,
        "",
        "worksheets/sheet.xml",
        concat!(
            r#"<fonts><font/><font><b/></font></fonts>"#,
            r#"<cellXfs><xf fontId="0"/><xf fontId="0" numFmtId="2"/><xf fontId="1" applyFont="1"/></cellXfs>"#,
        ),
    );
    let bold = |value: &str| {
        vec![Block::Plain(vec![Inline::Strong(vec![Inline::Str(
            value.into(),
        )])])]
    };
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(first_row(&doc), [plain(&["1"]), bold("2")]);
    let rows =
        crate::extract_sheet_rows(&bytes, None, None, None, &mut native(), |_| Ok(vec![0, 1]))
            .unwrap();
    assert_eq!(rows[0].cells[0].content, plain(&["1.0"]));
    assert_eq!(rows[0].cells[1].content, bold("2.0"));
    let compat = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(first_row(&compat), [plain(&["1"]), bold("2")]);
}

#[test]
fn xlsx_native_preserves_cached_string_results() {
    let cells = concat!(
        r#"<c r="A1" t="str"><f>TEXT(B1,"00000")</f><v>00123</v></c>"#,
        r#"<c r="B1"><v>123</v></c>"#,
    );
    let bytes = xlsx(cells, "", "worksheets/sheet.xml");
    let expected = [plain(&["00123"]), plain(&["123"])];
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(first_row(&doc), expected);
    let rows =
        crate::extract_sheet_rows(&bytes, None, None, None, &mut native(), |_| Ok(vec![0, 1]))
            .unwrap();
    assert_eq!(rows[0].cells[0].content, expected[0]);
    let compat = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(first_row(&compat), expected);
}

#[test]
fn xlsx_native_charges_inline_strings_to_the_text_budget() {
    let mut cells = String::new();
    for row in 1..=32 {
        write!(
            cells,
            r#"<c r="A{row}" t="inlineStr"><is><t>{}</t></is></c>"#,
            "x".repeat(1024)
        )
        .unwrap();
    }
    let bytes = xlsx(&cells, "", "worksheets/sheet.xml");
    let mut context = native();
    context.limits.max_input_size = 8 * 1024;
    assert!(
        read("xlsx", &bytes, &mut context)
            .unwrap_err()
            .to_string()
            .contains("Cell text exceeds")
    );
}

/// Regression: native mode read a boolean cell as `1.0` or `0.0` and an
/// integral number as `10.0`. Compat mode keeps the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> text.
#[test]
fn xlsx_native_reads_booleans_and_integral_numbers() {
    let cells = concat!(
        r#"<c r="A1" t="b"><v>1</v></c><c r="B1" t="b"><v>0</v></c>"#,
        r#"<c r="C1"><v>10</v></c><c r="D1" t="n"><v>-3</v></c><c r="E1"><v>2.5</v></c>"#,
        r#"<c r="F1"><v>1E3</v></c><c r="G1"><v>1E20</v></c>"#,
    );
    let bytes = xlsx(cells, "", "worksheets/sheet.xml");
    let expected = [
        plain(&["TRUE"]),
        plain(&["FALSE"]),
        plain(&["10"]),
        plain(&["-3"]),
        plain(&["2.5"]),
        plain(&["1000"]),
        plain(&["1E+20"]),
    ];
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(first_row(&doc), expected);
    let compat = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(first_row(&compat), expected);
}

#[test]
fn xlsx_displays_builtin_percentages_in_native_mode() {
    let bytes = xlsx_with_styles(
        concat!(
            r#"<c r="A1" s="1"><v>0.745</v></c>"#,
            r#"<c r="B1" s="2"><v>0.075</v></c>"#,
            r#"<c r="C1" s="2"><v>-0.025</v></c>"#,
            r#"<c r="D1" s="2"><v>0</v></c>"#,
            r#"<c r="E1"><v>0.075</v></c>"#,
            r#"<c r="F1" s="3"><v>0.075</v></c>"#,
            r#"<c r="G1" s="1"><v>0.145</v></c>"#,
            r#"<c r="H1" s="2"><v>0.00015</v></c>"#,
            r#"<c r="I1" s="2"><v>-0.000001</v></c>"#,
        ),
        "",
        "worksheets/sheet.xml",
        concat!(
            r#"<numFmts><numFmt numFmtId="164" formatCode="0.00&quot;%&quot;"/></numFmts>"#,
            r#"<cellXfs><xf/><xf numFmtId="9"/><xf numFmtId="10"/><xf numFmtId="164"/></cellXfs>"#,
        ),
    );
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(
        first_row(&doc),
        [
            plain(&["75%"]),
            plain(&["7.50%"]),
            plain(&["-2.50%"]),
            plain(&["0.00%"]),
            plain(&["0.075"]),
            plain(&["0.075"]),
            plain(&["15%"]),
            plain(&["0.02%"]),
            plain(&["0.00%"]),
        ]
    );
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        first_row(&doc),
        [
            plain(&["0.745"]),
            plain(&["0.075"]),
            plain(&["-0.025"]),
            plain(&["0"]),
            plain(&["0.075"]),
            plain(&["0.075"]),
            plain(&["0.145"]),
            plain(&["0.00015"]),
            plain(&["-0.000001"]),
        ]
    );
}

#[test]
fn xlsx_elapsed_formats_do_not_wrap_at_one_day() {
    let bytes = xlsx_with_styles(
        concat!(
            r#"<c r="A1" s="1"><v>1.25</v></c>"#,
            r#"<c r="B1" s="2"><v>1.25</v></c>"#,
            r#"<c r="C1" s="3"><v>1.25</v></c>"#,
            r#"<c r="D1" s="4"><v>1.25</v></c>"#,
            r#"<c r="E1" s="5"><v>1.25</v></c>"#,
            r#"<c r="F1" s="6"><v>1.25</v></c>"#,
            r#"<c r="G1" s="7"><v>1.25</v></c>"#,
            r#"<c r="H1" s="8"><v>1.25</v></c>"#,
        ),
        "",
        "worksheets/sheet.xml",
        concat!(
            r#"<numFmts><numFmt numFmtId="164" formatCode="[h]:mm"/>"#,
            r#"<numFmt numFmtId="165" formatCode="[m]:ss"/>"#,
            r#"<numFmt numFmtId="166" formatCode="[mm]:ss"/>"#,
            r#"<numFmt numFmtId="167" formatCode="[ss]"/></numFmts>"#,
            r#"<cellXfs><xf/><xf numFmtId="46"/><xf numFmtId="164"/>"#,
            r#"<xf numFmtId="21"/><xf numFmtId="165"/><xf numFmtId="166"/>"#,
            r#"<xf numFmtId="167"/><xf numFmtId="45"/><xf numFmtId="47"/></cellXfs>"#,
        ),
    );
    let doc = read("xlsx", &bytes, &mut native()).unwrap();
    assert_eq!(
        first_row(&doc),
        [
            plain(&["30:00:00"]),
            plain(&["30:00"]),
            plain(&["06:00:00"]),
            plain(&["1800:00"]),
            plain(&["1800:00"]),
            plain(&["108000"]),
            plain(&["06:00:00"]),
            plain(&["06:00:00"]),
        ]
    );
    let doc = read("xlsx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        first_row(&doc),
        [
            plain(&["1.25"]),
            plain(&["1.25"]),
            plain(&["06:00:00"]),
            plain(&["1.25"]),
            plain(&["1.25"]),
            plain(&["1.25"]),
            plain(&["06:00:00"]),
            plain(&["06:00:00"]),
        ]
    );
}
