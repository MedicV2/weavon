//! Checks how the MediaWiki writer writes a heading with no text or with edge spaces.

use weavon_ast::{Attr, Block, Inline, Meta, Pandoc};
use weavon_core::{Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(blocks: Vec<Block>) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let writer = weavon_wiki::writer("mediawiki").ok_or("Missing writer.")?;
    let Output::Text(mut text) =
        writer.write(&doc, &WriterOptions::default(), &mut Context::pure())?
    else {
        return Err("Expected text output.".into());
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text.to_string())
}

fn heading(level: i64, id: &str, inlines: Vec<Inline>) -> Block {
    Block::header(level, Attr::new(id, vec![], vec![]), inlines)
}

#[test]
fn mediawiki_writer_writes_one_space_in_an_empty_heading_like_pandoc() -> TestResult {
    let cases = [
        (vec![heading(1, "", vec![])], "= =\n"),
        (vec![heading(2, "", vec![])], "== ==\n"),
        (vec![heading(1, "", vec![Inline::Str("".into())])], "= =\n"),
        (vec![heading(1, "", vec![Inline::Space])], "= =\n"),
        (
            vec![heading(1, "x", vec![])],
            "<span id=\"x\"></span>\n= =\n",
        ),
        (
            vec![
                Block::Para(vec![Inline::Str("a".into())]),
                heading(1, "", vec![]),
                Block::Para(vec![Inline::Str("b".into())]),
            ],
            "a\n\n= =\n\nb\n",
        ),
        (
            vec![heading(1, "", vec![Inline::Str("a".into())])],
            "= a =\n",
        ),
        (
            vec![heading(1, "", vec![Inline::LineBreak])],
            "= <br />\n=\n",
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(write(blocks)?, expected);
    }
    Ok(())
}

#[test]
fn mediawiki_writer_trims_a_heading_in_a_quote_like_pandoc() -> TestResult {
    let a = || Inline::Str("a".into());
    let quote = |blocks| vec![Block::BlockQuote(blocks)];
    let cases = [
        (
            quote(vec![heading(2, "", vec![Inline::Space, a()])]),
            "<blockquote>== a ==\n</blockquote>\n",
        ),
        (
            quote(vec![heading(
                1,
                "",
                vec![Inline::SoftBreak, a(), Inline::Space],
            )]),
            "<blockquote>= a =\n</blockquote>\n",
        ),
        (
            quote(vec![Block::div(
                Attr::default(),
                vec![heading(2, "", vec![Inline::Space, a()])],
            )]),
            "<blockquote><div>\n== a ==\n\n</div>\n</blockquote>\n",
        ),
        (
            quote(vec![Block::BulletList(vec![vec![heading(
                1,
                "",
                vec![Inline::Space, a()],
            )]])]),
            "<blockquote><ul>\n<li>= a =</li></ul>\n</blockquote>\n",
        ),
        (
            quote(vec![Block::Plain(vec![Inline::Space, a()])]),
            "<blockquote> a\n</blockquote>\n",
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(write(blocks)?, expected);
    }
    Ok(())
}
