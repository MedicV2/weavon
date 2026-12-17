use super::*;

const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";

fn smartart(parent: Option<&str>, children: &[Option<&str>]) -> Vec<u8> {
    let mut points = String::from(r#"<dgm:pt modelId="doc" type="doc" />"#);
    let mut edges = String::new();
    for (index, node) in [parent].iter().chain(children).enumerate() {
        let body = node.map_or(String::new(), |text| format!("<dgm:t>{text}</dgm:t>"));
        let source = if index == 0 { "doc" } else { "n0" };
        write!(points, r#"<dgm:pt modelId="n{index}">{body}</dgm:pt>"#).unwrap();
        write!(
            edges,
            r#"<dgm:cxn modelId="e{index}" srcId="{source}" destId="n{index}" />"#
        )
        .unwrap();
    }
    zipped(&[
        (
            "ppt/presentation.xml",
            &format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId r:id="slide" /></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            &format!(
                r#"<Relationships xmlns="{RELS}"><Relationship Id="slide" Type="{R}/slide" Target="slides/slide1.xml" /></Relationships>"#
            ),
        ),
        (
            "ppt/slides/slide1.xml",
            &format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}" xmlns:dgm="{DGM}"><p:cSld><p:spTree><p:graphicFrame><a:graphic><a:graphicData uri="{DGM}"><dgm:relIds r:dm="data" r:lo="layout" /></a:graphicData></a:graphic></p:graphicFrame></p:spTree></p:cSld></p:sld>"#
            ),
        ),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            &format!(
                r#"<Relationships xmlns="{RELS}"><Relationship Id="data" Type="{R}/diagramData" Target="../diagrams/data1.xml" /><Relationship Id="layout" Type="{R}/diagramLayout" Target="../diagrams/layout1.xml" /></Relationships>"#
            ),
        ),
        (
            "ppt/diagrams/data1.xml",
            &format!(
                r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}"><dgm:ptLst>{points}</dgm:ptLst><dgm:cxnLst>{edges}</dgm:cxnLst></dgm:dataModel>"#
            ),
        ),
        (
            "ppt/diagrams/layout1.xml",
            &format!(
                r#"<dgm:layoutDef xmlns:dgm="{DGM}" uniqueId="urn:microsoft.com/office/officeart/2005/8/layout/default" />"#
            ),
        ),
    ])
}

fn diagram(blocks: Vec<Block>) -> Block {
    Block::div(
        Attr::new(
            "",
            vec!["smartart".into(), "default".into()],
            vec![("layout".into(), "default".into())],
        ),
        blocks,
    )
}

fn title(text: &str) -> Block {
    Block::Para(vec![Inline::Strong(words(text))])
}

fn read_both(bytes: &[u8]) -> [Vec<Block>; 2] {
    [Context::pure(), native()]
        .map(|mut context| read("pptx", bytes, &mut context).unwrap().blocks[1..].to_vec())
}

#[test]
fn pptx_smartart_splits_node_text_into_words() {
    let bytes = smartart(
        Some("<a:p><a:r><a:t>Parent</a:t></a:r></a:p>"),
        &[
            Some("<a:p><a:r><a:t>a</a:t></a:r><a:r><a:t>b</a:t></a:r></a:p>"),
            Some("<a:p><a:r><a:t>x</a:t></a:r></a:p><a:p><a:r><a:t>y</a:t></a:r></a:p>"),
            Some("<a:p><a:r><a:t>c</a:t></a:r><a:br /><a:r><a:t>d</a:t></a:r></a:p>"),
            Some(r#"<a:p><a:r><a:t xml:space="preserve"> e  f </a:t></a:r></a:p>"#),
            Some(
                r#"<a:p><a:fld id="{1}" type="slidenum"><a:t>7</a:t></a:fld><a:r><a:t>z</a:t></a:r></a:p>"#,
            ),
            Some("<a:p><a:r><a:t>x\u{a0}y</a:t></a:r></a:p>"),
        ],
    );
    let expected = vec![diagram(vec![
        title("Parent"),
        Block::BulletList(vec![
            plain_item("ab"),
            plain_item("x y"),
            plain_item("c d"),
            plain_item("e f"),
            plain_item("7z"),
            plain_item("x\u{a0}y"),
        ]),
    ])];
    assert_eq!(read_both(&bytes), [expected.clone(), expected]);
}

#[test]
fn pptx_smartart_drops_nodes_without_words() {
    let blank = Some(r#"<a:p><a:r><a:t xml:space="preserve"> </a:t></a:r></a:p>"#);
    let bytes = smartart(
        Some("<a:p><a:r><a:t>Parent</a:t></a:r></a:p>"),
        &[blank, None],
    );
    let expected = vec![diagram(vec![title("Parent")])];
    assert_eq!(read_both(&bytes), [expected.clone(), expected]);

    let bytes = smartart(
        blank,
        &[
            Some("<a:p><a:r><a:t>a</a:t></a:r></a:p>"),
            Some("<a:p><a:r><a:t>b</a:t></a:r></a:p>"),
        ],
    );
    assert_eq!(
        read_both(&bytes),
        [
            vec![diagram(vec![])],
            vec![diagram(vec![Block::BulletList(vec![
                plain_item("a"),
                plain_item("b"),
            ])])],
        ]
    );
}
