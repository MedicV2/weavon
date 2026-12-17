//! The Pandoc oracle gave each expected text.

use weavon_ast::{Attr, Block, Inline};
use weavon_core::WriterOptions;

use super::write;

fn para(inline: Inline) -> Vec<Block> {
    vec![Block::Para(vec![inline])]
}

#[test]
fn inline_code_drops_the_white_space_at_its_ends() {
    let cases = [
        (" a ", "``a``\n"),
        ("\ta\n", "``a``\n"),
        ("\ra", "``a``\n"),
        ("  ", "````\n"),
        ("a  b", "``a  b``\n"),
        ("\u{a0}a\u{3000}", "``\u{a0}a\u{3000}``\n"),
        (" `a` ", ":literal:`\\`a\\``\n"),
        (" a`b ", ":literal:`a`b`\n"),
    ];
    for (code, expected) in cases {
        let inline = Inline::code(Attr::default(), code.into());
        assert_eq!(
            write(para(inline), &WriterOptions::default()),
            expected,
            "{code:?}"
        );
    }
}

#[test]
fn interpreted_text_keeps_its_value() {
    let cases = [
        ("a`b", ":ref:`a`b`\n"),
        ("`a`", ":ref:``a``\n"),
        (" a`b ", ":ref:` a`b `\n"),
        (" ``a`` ", ":ref:` ``a`` `\n"),
    ];
    for (value, expected) in cases {
        let attr = Attr::new(
            "",
            vec!["interpreted-text".into()],
            vec![("role".into(), "ref".into())],
        );
        let inline = Inline::code(attr, value.into());
        assert_eq!(
            write(para(inline), &WriterOptions::default()),
            expected,
            "{value:?}"
        );
    }
}
