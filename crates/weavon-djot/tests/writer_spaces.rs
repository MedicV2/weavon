//! Checks how the Djot writer writes spaces, as Pandoc does.

use weavon_ast::{Attr, Block, Inline, Meta, Pandoc, Target};
use weavon_core::{Context, WrapOption, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(blocks: Vec<Block>, columns: i64, wrap: WrapOption) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let mut options = WriterOptions::default();
    options.columns = columns;
    options.wrap_text = wrap;
    let writer = weavon_djot::writer("djot").ok_or("Missing writer.")?;
    let output = writer.write(&doc, &options, &mut Context::pure())?;
    Ok(String::from_utf8(output.into_bytes())?)
}

fn s(text: &str) -> Inline {
    Inline::Str(text.into())
}

fn para(items: Vec<Inline>) -> Vec<Block> {
    vec![Block::Para(items)]
}

#[test]
fn each_space_after_a_space_is_a_literal_space_like_pandoc() -> TestResult {
    let space = || Inline::Space;
    let cases = [
        (vec![s("a"), space(), space(), s("b")], 72, "a  b"),
        (vec![s("a"), space(), space(), space(), s("b")], 72, "a   b"),
        (
            vec![s("aaaa"), space(), space(), s("bbbb")],
            6,
            "aaaa\n bbbb",
        ),
        (
            vec![s("aaaa"), space(), space(), space(), s("bbbb")],
            6,
            "aaaa\n  bbbb",
        ),
        (vec![s("a"), Inline::SoftBreak, space(), s("b")], 72, "a  b"),
        (vec![s("a"), space(), Inline::SoftBreak, s("b")], 72, "a b"),
    ];
    for (items, columns, expected) in cases {
        let output = write(para(items.clone()), columns, WrapOption::WrapAuto)?;
        assert_eq!(
            output,
            format!("{expected}\n"),
            "{items:?} at {columns} columns"
        );
    }
    let items = vec![s("aaaa"), space(), space(), s("bbbb")];
    assert_eq!(write(para(items), 6, WrapOption::WrapNone)?, "aaaa  bbbb\n");
    Ok(())
}

#[test]
fn a_line_breaks_at_a_space_in_a_string_like_pandoc() -> TestResult {
    let link = Inline::Link(Box::new((
        Attr::default(),
        vec![s("aaaa bbbb")],
        Target {
            url: "u".into(),
            title: Default::default(),
        },
    )));
    let cases = [
        (para(vec![s("aaa bbb ccc")]), "aaa\nbbb\nccc"),
        (para(vec![s("aaaa  bbbb")]), "aaaa\n bbbb"),
        (para(vec![s(" 1. a")]), "{} 1.\na"),
        (para(vec![link]), "[aaaa\nbbbb](u)"),
        (
            vec![Block::OrderedList(Box::new((
                Default::default(),
                vec![
                    vec![Block::Para(vec![s("x")])],
                    vec![Block::Para(vec![s(" 1. a")])],
                ],
            )))],
            "1. x\n\n2.  1.\n   a",
        ),
    ];
    for (blocks, expected) in cases {
        let output = write(blocks.clone(), 6, WrapOption::WrapAuto)?;
        assert_eq!(output, format!("{expected}\n"), "{blocks:?}");
    }
    let wide = [
        (vec![s("a  b")], "a  b"),
        (vec![s("a "), Inline::Space, s("b")], "a  b"),
        (vec![s("a  ")], "a  "),
        (vec![s("a  "), Inline::SoftBreak, s("b")], "a   b"),
        (vec![s("a\n b")], "a\n{} b"),
    ];
    for (items, expected) in wide {
        let output = write(para(items.clone()), 72, WrapOption::WrapAuto)?;
        assert_eq!(output, format!("{expected}\n"), "{items:?}");
    }
    let items = vec![s("aaaa bbbb cccc")];
    assert_eq!(
        write(para(items.clone()), 6, WrapOption::WrapNone)?,
        "aaaa bbbb cccc\n"
    );
    assert_eq!(
        write(para(items), 6, WrapOption::WrapPreserve)?,
        "aaaa bbbb cccc\n"
    );
    Ok(())
}

#[test]
fn a_space_that_starts_a_line_in_a_string_is_breakable_like_pandoc() -> TestResult {
    let ordered = |item: Vec<Block>| Block::OrderedList(Box::new((Default::default(), vec![item])));
    let cases = [
        (para(vec![s(" aaaa")]), 6, "{}\naaaa"),
        (para(vec![s("  a")]), 4, "{}\n a"),
        (para(vec![s(" "), s("x")]), 3, "{}\nx"),
        (para(vec![s("x\n aaaa")]), 6, "x\n{}\naaaa"),
        (
            para(vec![s("x"), Inline::LineBreak, s(" aaaa")]),
            6,
            "x\\\n{}\naaaa",
        ),
        (
            vec![ordered(vec![
                Block::Para(vec![s("x")]),
                Block::Para(vec![s(" a")]),
            ])],
            6,
            "1. x\n\n   {}\n   a",
        ),
        (
            vec![ordered(vec![Block::Para(vec![s(" a")])])],
            4,
            "1. \n   a",
        ),
        (
            vec![Block::BulletList(vec![vec![Block::Para(vec![s(" aaaa")])]])],
            6,
            "- \n  aaaa",
        ),
        (
            vec![Block::BlockQuote(vec![Block::Para(vec![s(" aaaa")])])],
            6,
            "> {}\n> aaaa",
        ),
        (para(vec![s(" a")]), 72, "{} a"),
        (para(vec![s(" ")]), 72, "{}"),
        (vec![ordered(vec![Block::Para(vec![s(" a")])])], 72, "1.  a"),
    ];
    for (blocks, columns, expected) in cases {
        let output = write(blocks.clone(), columns, WrapOption::WrapAuto)?;
        assert_eq!(
            output,
            format!("{expected}\n"),
            "{blocks:?} at {columns} columns"
        );
    }
    Ok(())
}

#[test]
fn a_space_after_a_soft_break_stays_breakable_like_pandoc() -> TestResult {
    let soft = || Inline::SoftBreak;
    let cases = [
        (vec![s("aa"), soft(), Inline::Space, s("bb")], 3, "aa \nbb"),
        (vec![s("aa"), soft(), s(" bb")], 3, "aa \nbb"),
        (
            vec![s("aa"), soft(), Inline::Space, Inline::Space, s("bb")],
            3,
            "aa \n bb",
        ),
        (vec![s("a"), soft(), Inline::Space], 72, "a "),
        (vec![s("a"), soft(), s(" ")], 72, "a "),
        (
            vec![s("a"), soft(), Inline::Space, soft(), s("b")],
            72,
            "a  b",
        ),
    ];
    for (items, columns, expected) in cases {
        let output = write(para(items.clone()), columns, WrapOption::WrapAuto)?;
        assert_eq!(
            output,
            format!("{expected}\n"),
            "{items:?} at {columns} columns"
        );
    }
    Ok(())
}
