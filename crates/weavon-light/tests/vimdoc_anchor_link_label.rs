//! Checks that the Vimdoc writer writes a link to `#id` whose label is the
//! id as the label followed by the target, as Pandoc does.

use weavon_ast::{Attr, Block, Inline, Meta, Pandoc, Target};
use weavon_core::{Context, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(blocks: Vec<Block>) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let writer = weavon_light::writer("vimdoc").ok_or("Missing writer.")?;
    let output = writer.write(&doc, &WriterOptions::default(), &mut Context::pure())?;
    let mut text = String::from_utf8(output.into_bytes())?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn link(label: Vec<Inline>, url: &str) -> Inline {
    Inline::Link(Box::new((Attr::default(), label, Target::new(url, ""))))
}

fn str(text: &str) -> Inline {
    Inline::Str(text.into())
}

#[test]
fn vimdoc_writer_repeats_anchor_after_id_label_like_pandoc() -> TestResult {
    let cases = [
        (vec![link(vec![str("a")], "#a")], "a #a\n"),
        (
            vec![link(vec![Inline::Emph(vec![str("a")])], "#a")],
            "a #a\n",
        ),
        (
            vec![link(vec![str("a"), Inline::Space, str("b")], "#a b")],
            "a b #a b\n",
        ),
        (
            vec![
                Inline::Span(Box::new((Attr::new("a", vec![], vec![]), vec![str("s")]))),
                link(vec![str("a")], "#a"),
            ],
            "sa #a\n",
        ),
    ];
    for (inlines, expected) in cases {
        assert_eq!(write(vec![Block::Para(inlines)])?, expected);
    }
    Ok(())
}

#[test]
fn vimdoc_writer_keeps_other_anchor_links() -> TestResult {
    assert_eq!(
        write(vec![Block::Para(vec![link(vec![str("b")], "#a")])])?,
        "b #a\n"
    );
    assert_eq!(write(vec![Block::Para(vec![link(vec![], "#a")])])?, "#a\n");
    Ok(())
}
