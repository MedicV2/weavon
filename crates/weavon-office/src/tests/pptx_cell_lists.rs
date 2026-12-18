use super::*;

#[test]
fn pptx_native_keeps_lists_inside_table_cells() {
    let attributes = ListAttributes {
        start: 3,
        style: weavon_ast::ListNumberStyle::Decimal,
        delim: weavon_ast::ListNumberDelim::Period,
    };
    let expected = vec![
        Block::Para(words("Procedure")),
        Block::ordered_list(
            attributes,
            vec![
                vec![
                    Block::Plain(words("Check the gauge")),
                    Block::BulletList(vec![vec![Block::Plain(words("Record the serial"))]]),
                ],
                vec![Block::Plain(words("Close the valve"))],
            ],
        ),
        Block::Para(words("Sign the checklist")),
    ];
    let bytes = grouped_pptx(concat!(
        r#"<p:graphicFrame><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1"/><a:tblGrid><a:gridCol w="1000"/><a:gridCol w="1000"/></a:tblGrid><a:tr h="1000"><a:tc><a:txBody><a:bodyPr/>"#,
        r#"<a:p><a:r><a:t>Procedure</a:t></a:r></a:p>"#,
        r#"<a:p><a:pPr><a:buAutoNum type="arabicPeriod" startAt="3"/></a:pPr><a:r><a:t>Check the gauge</a:t></a:r></a:p>"#,
        r#"<a:p><a:pPr lvl="1"><a:buChar char="•"/></a:pPr><a:r><a:t>Record the serial</a:t></a:r></a:p>"#,
        r#"<a:p><a:pPr><a:buAutoNum type="arabicPeriod"/></a:pPr><a:r><a:t>Close the valve</a:t></a:r></a:p>"#,
        r#"<a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>Sign the checklist</a:t></a:r></a:p>"#,
        r#"</a:txBody><a:tcPr/></a:tc><a:tc><a:txBody><a:bodyPr/><a:p><a:r><a:t>Ready</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
    ));
    let table = |mode: &mut Context| -> Box<weavon_ast::Table> {
        read("pptx", &bytes, mode)
            .unwrap()
            .blocks
            .into_iter()
            .find_map(|block| match block {
                Block::Table(table) => Some(table),
                _ => None,
            })
            .expect("slide table")
    };
    let native = table(&mut native());
    assert_eq!(native.head.rows[0].cells[0].content, expected);
    assert_eq!(
        native.head.rows[0].cells[1].content,
        [Block::Plain(words("Ready"))]
    );
    let compat = table(&mut Context::pure());
    assert_eq!(
        compat.head.rows[0].cells[0].content,
        [
            Block::Para(words("Procedure")),
            Block::Para(words("Check the gauge")),
            Block::Para(words("Record the serial")),
            Block::Para(words("Close the valve")),
            Block::Para(words("Sign the checklist")),
        ]
    );
}
