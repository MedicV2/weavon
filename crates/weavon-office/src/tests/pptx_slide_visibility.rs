use super::*;

#[test]
fn pptx_native_accepts_both_false_slide_visibility_values() {
    for (attribute, native_hidden, compat_hidden) in [
        (r#"show="0""#, true, true),
        (r#"show="false""#, true, false),
        (r#"show="1""#, false, false),
        (r#"show="true""#, false, false),
        ("", false, false),
    ] {
        let bytes = zipped(&[
            (
                "ppt/presentation.xml",
                &format!(
                    r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                &format!(
                    r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/slide" Target="slides/slide1.xml"/></Relationships>"#
                ),
            ),
            (
                "ppt/slides/slide1.xml",
                &format!(
                    r#"<p:sld xmlns:p="{P}" {attribute}><p:cSld><p:spTree/></p:cSld></p:sld>"#
                ),
            ),
        ]);
        for (mut context, hidden) in [(native(), native_hidden), (Context::pure(), compat_hidden)] {
            let doc = read("pptx", &bytes, &mut context).unwrap();
            let [Block::Header(header)] = doc.blocks.as_slice() else {
                panic!("expected one slide heading");
            };
            assert_eq!(
                header.1.classes.iter().any(|class| class == "hidden"),
                hidden,
                "{attribute}"
            );
        }
    }
}
