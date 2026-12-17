//! Checks that the ANSI writer ends the output with an extra line break when
//! the last block with text ends with one, as Pandoc does. The writer checks
//! the last note, or the document when it has no notes.

use weavon_ast::{Attr, Block, Caption, Format, Inline, Meta, Pandoc};
use weavon_core::{Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(blocks: Vec<Block>) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let writer = weavon_tail_writers::writer("ansi").ok_or("Missing writer.")?;
    let Output::Text(text) = writer.write(&doc, &WriterOptions::default(), &mut Context::pure())?
    else {
        return Err("Expected text output.".into());
    };
    // Drop the escape sequences so only the visible text is compared.
    let mut visible = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            visible.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else if chars.next_if_eq(&']').is_some() {
            while let Some(c) = chars.next() {
                if c == '\u{1b}' {
                    chars.next();
                    break;
                }
            }
        }
    }
    Ok(visible)
}

fn str(text: &str) -> Inline {
    Inline::Str(text.into())
}

fn note(blocks: Vec<Block>) -> Inline {
    Inline::Note(blocks)
}

fn code() -> Block {
    Block::CodeBlock(Box::new((Attr::default(), "".into())))
}

fn div(blocks: Vec<Block>) -> Block {
    Block::Div(Box::new((Attr::default(), blocks)))
}

const NOTES: &str = "a¹\n\n                          ────────────────────\n\n  1.";
const RULE: &str = "────────────────────";

#[test]
fn ansi_writer_adds_line_break_after_last_note_like_pandoc() -> TestResult {
    let header = || Block::header(1, Attr::default(), vec![str("a")]);
    let cases = [
        vec![header()],
        vec![Block::Plain(vec![str("b"), Inline::LineBreak])],
        vec![Block::BlockQuote(vec![Block::Para(vec![str("q")])])],
    ];
    for blocks in cases {
        let text = write(vec![Block::Para(vec![str("a"), note(blocks)])])?;
        assert!(text.ends_with('\n'), "{text:?}");
    }
    let text = write(vec![Block::Para(vec![
        str("a"),
        note(vec![Block::Plain(vec![str("b")])]),
        str("c"),
        note(vec![Block::HorizontalRule]),
    ])])?;
    assert!(text.ends_with('\n'), "{text:?}");
    Ok(())
}

#[test]
fn ansi_writer_adds_no_line_break_after_plain_last_note() -> TestResult {
    let text = write(vec![
        Block::Para(vec![str("a"), note(vec![Block::HorizontalRule])]),
        Block::Para(vec![str("c"), note(vec![Block::Plain(vec![str("b")])])]),
    ])?;
    assert!(text.ends_with("2. b"), "{text:?}");
    assert!(!text.ends_with('\n'), "{text:?}");
    let text = write(vec![Block::Para(vec![str("a"), note(vec![code()])])])?;
    assert!(!text.ends_with('\n'), "{text:?}");
    Ok(())
}

#[test]
fn ansi_writer_ends_note_at_its_last_block_with_text_like_pandoc() -> TestResult {
    let ruled = format!("{NOTES} \n\n     {RULE}\n");
    let cases = [
        (vec![div(vec![code()])], NOTES.to_owned()),
        (
            vec![Block::BulletList(vec![vec![code()]])],
            format!("{NOTES} • "),
        ),
        (
            vec![Block::Figure(Box::new((
                Attr::default(),
                Caption::default(),
                vec![code()],
            )))],
            NOTES.to_owned(),
        ),
        (vec![Block::HorizontalRule, code()], ruled.clone()),
        (
            vec![div(vec![Block::HorizontalRule, code()])],
            ruled.clone(),
        ),
        (
            vec![Block::HorizontalRule, div(vec![Block::Para(vec![])])],
            ruled,
        ),
        (
            vec![
                Block::HorizontalRule,
                Block::CodeBlock(Box::new((
                    Attr::new("", vec!["python".into()], vec![]),
                    "".into(),
                ))),
            ],
            format!("{NOTES} \n\n     {RULE}\n\n         "),
        ),
    ];
    for (blocks, expected) in cases {
        let text = write(vec![Block::Para(vec![str("a"), note(blocks.clone())])])?;
        assert_eq!(text, expected, "{blocks:?}");
    }
    Ok(())
}

#[test]
fn ansi_writer_ends_document_at_its_last_block_with_text_like_pandoc() -> TestResult {
    let para = || Block::Para(vec![str("a")]);
    let ruled = format!("{RULE}\n");
    let cases = [
        (vec![para(), code()], "a".to_owned()),
        (vec![para(), div(vec![code()])], "a".to_owned()),
        (
            vec![Block::HorizontalRule, Block::Para(vec![])],
            ruled.clone(),
        ),
        (vec![Block::HorizontalRule, div(vec![])], ruled.clone()),
        (
            vec![Block::HorizontalRule, Block::Para(vec![str("")])],
            ruled.clone(),
        ),
        (
            vec![
                Block::HorizontalRule,
                Block::RawBlock(Box::new((Format("html".into()), "x".into()))),
            ],
            ruled,
        ),
    ];
    for (blocks, expected) in cases {
        let text = write(blocks.clone())?;
        assert_eq!(text, expected, "{blocks:?}");
    }
    Ok(())
}
