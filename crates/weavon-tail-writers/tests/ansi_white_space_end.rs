//! The expected values are the output of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

use weavon_ast::{Attr, Block, Inline, Meta, Pandoc};
use weavon_core::{Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const END: &str = "\u{1b}[0m\u{1b}]8;;\u{1b}\\\n";

const RED: &str = "\u{1b}[22m\u{1b}[23m\u{1b}[31m\u{1b}[49m\u{1b}[24m\u{1b}[29m";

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
    Ok(format!("{text}\n"))
}

fn str(text: &str) -> Inline {
    Inline::Str(text.into())
}

fn para(items: Vec<Inline>) -> Block {
    Block::Para(items)
}

fn code(text: &str) -> Block {
    Block::CodeBlock(Box::new((Attr::default(), text.into())))
}

#[test]
fn a_last_paragraph_of_white_space_ends_with_a_line_break_like_pandoc() -> TestResult {
    let rule = format!("a¹\n\n{}────────────────────\n\n", " ".repeat(26));
    for white in [Inline::Space, Inline::SoftBreak] {
        assert_eq!(
            write(vec![para(vec![str("a")]), para(vec![white.clone()])])?,
            format!("a\n{END}")
        );
        let note = Inline::Note(vec![para(vec![str("b")]), para(vec![white])]);
        assert_eq!(
            write(vec![para(vec![str("a"), note])])?,
            format!("{rule}  1. b\n{END}")
        );
    }
    assert_eq!(
        write(vec![
            para(vec![str("a")]),
            para(vec![str("b"), Inline::LineBreak, Inline::Space]),
        ])?,
        format!("a\n\nb\n{END}")
    );
    assert_eq!(
        write(vec![
            para(vec![str("a")]),
            Block::LineBlock(vec![vec![str("b")], vec![Inline::Space]]),
        ])?,
        format!("a\n\nb\n{END}")
    );
    let x = format!("{RED}x\u{1b}[0m");
    for text in ["x", "x\n"] {
        assert_eq!(
            write(vec![
                para(vec![str("a")]),
                code(text),
                para(vec![Inline::Space])
            ])?,
            format!("a\n\n    {x}\n{END}")
        );
    }
    Ok(())
}

#[test]
fn white_space_without_text_before_it_adds_no_line_break() -> TestResult {
    assert_eq!(write(vec![para(vec![Inline::Space])])?, END);
    assert_eq!(
        write(vec![para(vec![Inline::Space]), para(vec![Inline::Space])])?,
        END
    );
    Ok(())
}
