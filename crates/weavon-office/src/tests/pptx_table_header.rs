use super::*;

#[test]
fn pptx_native_keeps_first_row_in_body_without_header_row() {
    let row = |label: &str, value: &str| Row {
        cells: [label, value]
            .into_iter()
            .map(|text| Cell {
                content: vec![Block::Plain(words(text))],
                ..Cell::default()
            })
            .collect(),
        ..Row::default()
    };
    let rows = [row("North", "42"), row("South", "17")];
    let doc = Pandoc {
        blocks: vec![Block::Table(Box::new(weavon_ast::Table {
            col_specs: vec![weavon_ast::ColSpec::default(); 2],
            bodies: vec![weavon_ast::TableBody {
                body: rows.to_vec(),
                ..weavon_ast::TableBody::default()
            }],
            ..weavon_ast::Table::default()
        }))],
        ..Pandoc::default()
    };
    let bytes = write(&doc, &WriterOptions::default(), &mut native()).unwrap();
    let mut parts = pptx_parts(&bytes);
    let path = "ppt/slides/slide1.xml";
    let original = String::from_utf8(parts[path].clone()).unwrap();
    assert!(original.contains(r#" firstRow="0""#));
    for (flag, header) in [
        (r#" firstRow="0""#, false),
        ("", false),
        (r#" firstRow="1""#, true),
    ] {
        let slide = original.replace(r#" firstRow="0""#, flag);
        parts.insert(path.into(), slide.into_bytes());
        let mut zip = ArchiveWriter::new();
        for (path, bytes) in &parts {
            zip.write_deflated(path, bytes).unwrap();
        }
        let bytes = zip.finish().unwrap();
        for (mut context, has_header) in [(native(), header), (Context::pure(), true)] {
            let read_back = read("pptx", &bytes, &mut context).unwrap();
            let Block::Table(table) = &read_back.blocks[1] else {
                panic!("expected table");
            };
            let n = usize::from(has_header);
            assert_eq!(table.head.rows, rows[..n], "header state: {flag:?}");
            assert_eq!(table.bodies[0].body, rows[n..], "header state: {flag:?}");
        }
    }
}
