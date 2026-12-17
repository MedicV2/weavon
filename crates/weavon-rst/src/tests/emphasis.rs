//! The Pandoc oracle gave each expected document.

use weavon_ast::{Block, Inline};
use weavon_core::{Context, PureHost};

use super::read;

fn inlines(input: &str) -> Vec<Inline> {
    let doc = read(input, &mut Context::new(Box::new(PureHost::default()))).expect("read");
    match <[Block; 1]>::try_from(doc.blocks) {
        Ok([Block::Para(inlines)]) => inlines,
        other => panic!("unexpected blocks {other:?}"),
    }
}

fn s(text: &str) -> Inline {
    Inline::Str(text.into())
}

#[test]
fn emphasis_ends_at_the_first_marker() {
    let emph = Inline::Emph;
    let strong = Inline::Strong;
    let cases = [
        ("*a *b", vec![emph(vec![s("a")]), s("b")]),
        (
            "*a ** b*",
            vec![emph(vec![s("a")]), s("*"), Inline::Space, s("b*")],
        ),
        (
            "*a*b c*",
            vec![emph(vec![s("a")]), s("b"), Inline::Space, s("c*")],
        ),
        ("*a\n*b*", vec![emph(vec![s("a")]), s("b*")]),
        ("(*a *)", vec![s("("), emph(vec![s("a")]), s(")")]),
        (
            "*a ``b*c`` d*",
            vec![
                emph(vec![s("a"), Inline::Space, s("``b")]),
                s("c``"),
                Inline::Space,
                s("d*"),
            ],
        ),
        (
            "*a :sub:`x` *",
            vec![emph(vec![s("a"), Inline::Space, s(":sub:`x`")])],
        ),
        (
            "**a **b** c**",
            vec![strong(vec![s("a")]), s("b**"), Inline::Space, s("c**")],
        ),
        ("***a***", vec![strong(vec![s("*a")]), s("*")]),
        (
            "*a ***b*** c*",
            vec![
                emph(vec![s("a")]),
                strong(vec![s("b")]),
                s("*"),
                Inline::Space,
                s("c*"),
            ],
        ),
        ("**a *b*", vec![s("**a"), Inline::Space, emph(vec![s("b")])]),
    ];
    for (input, expected) in cases {
        assert_eq!(inlines(input), expected, "{input}");
    }
}

#[test]
fn adjacent_inlines_of_one_kind_join() {
    let emph = Inline::Emph;
    let cases = [
        (
            "*a **b** c*",
            vec![emph(vec![s("a"), s("b")]), s("*"), Inline::Space, s("c*")],
        ),
        ("*a*\\ *b*\\ *c*", vec![emph(vec![s("a"), s("b"), s("c")])]),
        (
            ":sub:`a`\\ :sub:`b`",
            vec![Inline::Subscript(vec![s("a"), s("b")])],
        ),
        (
            ":sup:`a`\\ :sup:`b`",
            vec![Inline::Superscript(vec![s("a"), s("b")])],
        ),
        ("**a**\\ **b**", vec![Inline::Strong(vec![s("a"), s("b")])]),
        (
            "**a**\\ *b*",
            vec![Inline::Strong(vec![s("a")]), emph(vec![s("b")])],
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(inlines(input), expected, "{input}");
    }
}
