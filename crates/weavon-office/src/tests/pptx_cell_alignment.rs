use super::*;
use weavon_ast::Alignment;

#[test]
fn pptx_native_keeps_explicit_cell_alignment() {
    let make_cell = |paragraphs: &str| format!(r#"<a:tc><a:txBody>{paragraphs}</a:txBody></a:tc>"#);
    let line = |align, text| format!(r#"<a:p><a:pPr{align}/><a:r><a:t>{text}</a:t></a:r></a:p>"#);
    let plain = make_cell(&line("", "Team"));
    let center = make_cell(&line(r#" algn="ctr""#, "Ready"));
    let right = make_cell(&(line(r#" algn="r""#, "72") + &line(r#" algn="r""#, "18")));
    let mixed = make_cell(&(line(r#" algn="l""#, "North") + &line(r#" algn="r""#, "South")));
    let bytes = zipped(&[
        (
            "ppt/presentation.xml",
            &format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId r:id="slide"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            &format!(
                r#"<Relationships xmlns="{RELS}"><Relationship Id="slide" Type="{R}/slide" Target="slides/slide1.xml"/></Relationships>"#
            ),
        ),
        (
            "ppt/slides/slide1.xml",
            &format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree>
                <p:graphicFrame><a:graphic><a:graphicData><a:tbl><a:tr>
                {plain}{center}{right}{mixed}
                </a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>
                </p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ]);
    for (mut context, expected) in [
        (
            native(),
            [
                Alignment::AlignDefault,
                Alignment::AlignCenter,
                Alignment::AlignRight,
                Alignment::AlignDefault,
            ],
        ),
        (Context::pure(), [Alignment::AlignDefault; 4]),
    ] {
        let doc = read("pptx", &bytes, &mut context).unwrap();
        let Block::Table(table) = &doc.blocks[1] else {
            panic!("expected a table");
        };
        let row = &table.head.rows[0];
        let alignments = row.cells.iter().map(|cell| cell.align).collect::<Vec<_>>();
        assert_eq!(alignments, expected);
    }
}
