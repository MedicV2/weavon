use super::*;

#[test]
fn pptx_native_keeps_language_changes_within_a_paragraph() {
    let make = |french| {
        zipped(&[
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
                    <p:sp><p:txBody><a:p>
                    <a:r><a:rPr lang="en-US"/><a:t>Say </a:t></a:r>
                    <a:r><a:rPr b="1"{french}/><a:t>Bonjour</a:t></a:r>
                    <a:r><a:t> today.</a:t></a:r>
                    </a:p></p:txBody></p:sp>
                    </p:spTree></p:cSld></p:sld>"#
                ),
            ),
        ])
    };
    let expected = |mixed| {
        let span = |language: &str, content: Vec<Inline>| {
            if mixed {
                Inline::span(
                    Attr::new("", vec![], vec![("lang".into(), language.into())]),
                    content,
                )
            } else {
                content.into_iter().next().unwrap()
            }
        };
        Block::Para(vec![
            span("en-US", words("Say")),
            Inline::Space,
            span("fr-FR", vec![Inline::Strong(words("Bonjour"))]),
            Inline::Space,
            Inline::Str("today.".into()),
        ])
    };
    for (attribute, mixed) in [
        (r#" lang="fr-FR""#, true),
        (r#" lang="EN-us""#, false),
        ("", false),
    ] {
        let bytes = make(attribute);
        let doc = read("pptx", &bytes, &mut native()).unwrap();
        assert_eq!(doc.blocks[1], expected(mixed), "{attribute}");
        let compat = read("pptx", &bytes, &mut Context::pure()).unwrap();
        assert_eq!(compat.blocks[1], expected(false), "{attribute}");
    }
}
