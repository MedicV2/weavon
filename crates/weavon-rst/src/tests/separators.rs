//! The Pandoc oracle gave each expected text.

use weavon_ast::{Block, Format, Inline};
use weavon_core::WriterOptions;

use super::write;

fn para(text: &str) -> Block {
    Block::Para(vec![Inline::Str(text.into())])
}

fn quote(text: &str) -> Block {
    Block::BlockQuote(vec![para(text)])
}

fn raw(text: &str) -> Block {
    Block::raw_block(Format::new("rst"), text.into())
}

#[test]
fn a_comment_separates_one_pair_of_blocks() {
    let list = Block::BulletList(vec![vec![Block::Plain(vec![Inline::Str("a".into())])]]);
    let code = Block::code_block(Default::default(), "x".into());
    let cases = [
        (
            vec![quote("a"), quote("b"), quote("c"), quote("d")],
            "   a\n\n..\n\n   b\n\n   c\n\n..\n\n   d\n",
        ),
        (
            vec![list, quote("b"), quote("c")],
            "- a\n\n..\n\n   b\n\n   c\n",
        ),
        (
            vec![code, quote("b"), quote("c")],
            "::\n\n   x\n\n..\n\n   b\n\n   c\n",
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(write(blocks, &WriterOptions::default()), expected);
    }
}

#[test]
fn an_empty_block_keeps_the_blank_line_before_it() {
    let cases = [
        (vec![para("p"), raw(""), para("q")], "p\n\nq\n"),
        (
            vec![quote("a"), raw(""), quote("b")],
            "   a\n\n..\n\n   b\n",
        ),
        (
            vec![
                quote("a"),
                raw(""),
                Block::Plain(vec![Inline::Str("q".into())]),
            ],
            "   a\n\nq\n",
        ),
        (
            vec![quote("a"), Block::Plain(Vec::new()), quote("b")],
            "   a\n\n   b\n",
        ),
    ];
    for (blocks, expected) in cases {
        assert_eq!(write(blocks, &WriterOptions::default()), expected);
    }
}
