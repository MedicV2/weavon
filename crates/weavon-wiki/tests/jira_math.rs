//! Checks how the Jira writer writes math and the text around it.

use weavon_ast::{Block, Inline, MathType, Meta, Pandoc};
use weavon_core::{Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(blocks: Vec<Block>) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let writer = weavon_wiki::writer("jira").ok_or("Missing writer.")?;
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

fn s(text: &str) -> Inline {
    Inline::Str(text.into())
}

fn display(tex: &str) -> Inline {
    Inline::Math(MathType::DisplayMath, tex.into())
}

#[test]
fn jira_writer_escapes_a_mark_by_the_str_items_around_it_like_pandoc() -> TestResult {
    let cases = [
        (vec![s("a"), s("+"), s("b")], "a+b\n"),
        (vec![s("a"), s("+"), s("+"), s("b")], "a\\+\\+b\n"),
        (vec![s("a"), s("\\"), s("b")], "a\\b\n"),
        (
            vec![s("a\u{2005}"), s("+"), s("\u{2005}b")],
            "a\u{2005}+\u{2005}b\n",
        ),
        (
            vec![s("a\u{2005}"), s("+"), Inline::Space, s("b")],
            "a\u{2005}\\+ b\n",
        ),
        (vec![s("a"), s(":"), s(")")], "a:)\n"),
        (
            vec![Inline::Math(MathType::InlineMath, "2+2=4".into())],
            "2\u{2005}+\u{2005}2\u{2004}=\u{2004}4\n",
        ),
    ];
    for (inlines, expected) in cases {
        assert_eq!(write(vec![Block::Para(inlines)])?, expected);
    }
    Ok(())
}

#[test]
fn jira_writer_keeps_a_mark_between_a_word_and_a_space_like_pandoc() -> TestResult {
    let cases = [
        ("a\u{2005}+b", "a\u{2005}+b\n"),
        ("a+\u{2005}b", "a+\u{2005}b\n"),
        ("a\u{a0}_b", "a\u{a0}_b\n"),
        ("a\u{2005}\\b", "a\u{2005}\\b\n"),
        ("a\u{2005}+-\u{2005}b", "a\u{2005}\\+\\-\u{2005}b\n"),
        ("a?+b", "a?\\+b\n"),
        ("+b", "\\+b\n"),
        ("a+", "a\\+\n"),
    ];
    for (text, expected) in cases {
        assert_eq!(write(vec![Block::Para(vec![s(text)])])?, expected);
    }
    Ok(())
}

#[test]
fn jira_writer_ends_a_list_item_after_display_math_like_pandoc() -> TestResult {
    let cases = [
        (
            vec![Block::BulletList(vec![
                vec![Block::Plain(vec![s("a:"), Inline::SoftBreak, display("x")])],
                vec![Block::Plain(vec![s("b")])],
            ])],
            "* a: \n_x_\n\n* b\n",
        ),
        (
            vec![
                Block::BulletList(vec![vec![Block::Plain(vec![display("x")])]]),
                Block::Para(vec![s("p")]),
            ],
            "* \n_x_\n\n\np\n",
        ),
        (
            vec![Block::BulletList(vec![
                vec![
                    Block::Plain(vec![display("x")]),
                    Block::BulletList(vec![vec![Block::Plain(vec![s("n")])]]),
                ],
                vec![Block::Plain(vec![s("b")])],
            ])],
            "* \n_x_\n\n** n\n* b\n",
        ),
        (
            vec![Block::BulletList(vec![
                vec![Block::Para(vec![display("x")]), Block::Para(vec![s("c")])],
                vec![Block::Plain(vec![s("b")])],
            ])],
            "* \n_x_\n\nc\n* b\n",
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(write(blocks)?, expected);
    }
    Ok(())
}
