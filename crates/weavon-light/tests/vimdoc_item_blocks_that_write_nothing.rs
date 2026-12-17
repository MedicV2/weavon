//! Checks the blank lines between the blocks of a Vimdoc list item when some
//! blocks write nothing, as Pandoc does.

use weavon_ast::{
    Attr, Block, Caption, Inline, Meta, Pandoc, Table, TableBody, TableFoot, TableHead,
};
use weavon_core::{Context, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(item: Vec<Block>) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks: vec![Block::BulletList(vec![item])],
    };
    let writer = weavon_light::writer("vimdoc").ok_or("Missing writer.")?;
    let output = writer.write(&doc, &WriterOptions::default(), &mut Context::pure())?;
    Ok(String::from_utf8(output.into_bytes())?)
}

fn plain(text: &str) -> Block {
    Block::Plain(vec![Inline::Str(text.into())])
}

fn para(text: &str) -> Block {
    Block::Para(vec![Inline::Str(text.into())])
}

fn div(blocks: Vec<Block>) -> Block {
    Block::Div(Box::new((Attr::default(), blocks)))
}

fn code() -> Block {
    Block::CodeBlock(Box::new((Attr::default(), "c".into())))
}

fn table_without_rows() -> Block {
    Block::Table(Box::new(Table {
        attr: Attr::default(),
        caption: Caption::default(),
        col_specs: vec![Default::default()],
        head: TableHead::default(),
        bodies: vec![TableBody::default()],
        foot: TableFoot::default(),
    }))
}

#[test]
fn a_block_that_writes_nothing_keeps_the_blank_line_before_it_like_pandoc() -> TestResult {
    let empty = || Block::Plain(vec![]);
    let cases = [
        (
            vec![div(vec![Block::Para(vec![]), empty()]), plain("x")],
            "- \n\n  x\n",
        ),
        (
            vec![div(vec![Block::Para(vec![])]), empty(), plain("x")],
            "- \n\n  x\n",
        ),
        (
            vec![Block::Para(vec![]), empty(), plain("x")],
            "- \n\n  x\n",
        ),
        (vec![para("x"), empty(), plain("y")], "- x\n\n  y\n"),
        (
            vec![para("x"), div(vec![empty()]), plain("y")],
            "- x\n\n  y\n",
        ),
        (
            vec![div(vec![para("x"), empty()]), plain("y")],
            "- x\n\n  y\n",
        ),
        (vec![plain("x"), div(vec![]), plain("y")], "- x\n  y\n"),
    ];
    for (item, expected) in cases {
        assert_eq!(write(item.clone())?, expected, "{item:?}");
    }
    Ok(())
}

#[test]
fn a_table_without_rows_writes_the_blank_line_before_it_like_pandoc() -> TestResult {
    let cases = [
        (
            vec![div(vec![Block::Para(vec![])]), table_without_rows()],
            "- \n\n",
        ),
        (vec![Block::Para(vec![]), table_without_rows()], "- \n\n"),
        (vec![para("x"), table_without_rows()], "- x\n\n"),
        (
            vec![para("x"), Block::Plain(vec![]), table_without_rows()],
            "- x\n\n",
        ),
        (vec![plain("x"), table_without_rows()], "- x\n"),
        (vec![Block::Plain(vec![]), table_without_rows()], "- \n"),
    ];
    for (item, expected) in cases {
        assert_eq!(write(item.clone())?, expected, "{item:?}");
    }
    Ok(())
}

#[test]
fn code_or_a_line_block_at_the_end_of_a_div_is_plain_like_pandoc() -> TestResult {
    let line_block = Block::LineBlock(vec![vec![Inline::Str("x".into())]]);
    let cases = [
        (vec![div(vec![code()]), para("y")], "- >\n      c\n<\n  y\n"),
        (
            vec![div(vec![div(vec![code()])]), plain("y")],
            "- >\n      c\n<\n  y\n",
        ),
        (vec![div(vec![line_block]), plain("y")], "- x\n  y\n"),
    ];
    for (item, expected) in cases {
        assert_eq!(write(item.clone())?, expected, "{item:?}");
    }
    Ok(())
}
