//! Checks that the ANSI writer keeps the empty lines inside a code block.
//! The expected values are the output of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

use weavon_ast::{Attr, Block, Inline, Meta, Pandoc};
use weavon_core::{Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const END: &str = "\u{1b}[0m\u{1b}]8;;\u{1b}\\\n";

const RED: &str = "\u{1b}[22m\u{1b}[23m\u{1b}[31m\u{1b}[49m\u{1b}[24m\u{1b}[29m";

const RESET: &str = "\u{1b}[0m";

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

fn code(text: &str) -> Block {
    Block::CodeBlock(Box::new((Attr::default(), text.into())))
}

fn para(text: &str) -> Block {
    Block::Para(vec![Inline::Str(text.into())])
}

fn red(line: &str) -> String {
    format!("{RED}{line}{RESET}")
}

#[test]
fn a_code_block_keeps_its_empty_lines_like_pandoc() -> TestResult {
    let (a, b, c) = (red("a"), red("b"), red("c"));
    let cases = [
        ("a\n\nb", format!("    {a}\n\n    {b}\n\nd")),
        ("a\n\n\nb", format!("    {a}\n\n\n    {b}\n\nd")),
        ("a\n\n\n\nb", format!("    {a}\n\n\n\n    {b}\n\nd")),
        ("a\n\nb\n\nc", format!("    {a}\n\n    {b}\n\n    {c}\n\nd")),
        ("a\n\nb\n", format!("    {a}\n\n    {b}\n\nd")),
    ];
    for (text, body) in cases {
        assert_eq!(write(vec![code(text), para("d")])?, format!("{body}{END}"));
    }
    assert_eq!(
        write(vec![Block::BulletList(vec![
            vec![code("a\n\nb")],
            vec![Block::Plain(vec![Inline::Str("c".into())])]
        ]),])?,
        format!("• {a}\n\n      {b}\n\n• c{END}")
    );
    assert_eq!(
        write(vec![Block::BlockQuote(vec![code("a\n\nb")])])?,
        format!("│     {a}\n│\n│     {b}\n{END}")
    );
    Ok(())
}

#[test]
fn a_code_block_without_empty_lines_is_unchanged() -> TestResult {
    let (a, b) = (red("a"), red("b"));
    assert_eq!(
        write(vec![code("a\nb"), para("d")])?,
        format!("    {a}\n    {b}\n\nd{END}")
    );
    assert_eq!(
        write(vec![code("a\n \nb"), para("d")])?,
        format!("    {a}\n    {}\n    {b}\n\nd{END}", red(" "))
    );
    Ok(())
}

#[test]
fn a_code_block_keeps_its_first_and_last_empty_lines_like_pandoc() -> TestResult {
    let x = red("x");
    let rule = format!("x¹\n\n{}────────────────────\n\n", " ".repeat(26));
    let note = |blocks| Block::Para(vec![Inline::Str("x".into()), Inline::Note(blocks)]);
    assert_eq!(write(vec![para("a"), code("\n")])?, format!("a\n\n\n{END}"));
    assert_eq!(
        write(vec![para("a"), code("\n\n")])?,
        format!("a\n\n\n\n{END}")
    );
    assert_eq!(
        write(vec![para("a"), code("\n"), para("d")])?,
        format!("a\n\n\nd{END}")
    );
    assert_eq!(
        write(vec![code("\nx"), para("d")])?,
        format!("\n    {x}\n\nd{END}")
    );
    assert_eq!(
        write(vec![para("a"), code("x\n\n")])?,
        format!("a\n\n    {x}\n\n{END}")
    );
    assert_eq!(
        write(vec![Block::BlockQuote(vec![code("x\n\n")]), para("d")])?,
        format!("│     {x}\n│\nd{END}")
    );
    assert_eq!(
        write(vec![note(vec![para("a"), code("\n")])])?,
        format!("{rule}  1. a\n\n\n{END}")
    );
    assert_eq!(
        write(vec![note(vec![code("\n")])])?,
        format!("{rule}  1. \n{END}")
    );
    Ok(())
}
