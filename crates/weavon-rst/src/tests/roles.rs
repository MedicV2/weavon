//! The Pandoc oracle gave each expected link.

use weavon_ast::{Attr, Block, Inline, Target};
use weavon_core::{Context, PureHost};

use super::read;

#[test]
fn rfc_and_pep_roles_link_any_value() {
    let cases = [
        (
            ":RFC:`2822#s`",
            "RFC 2822#s",
            "http://www.faqs.org/rfcs/rfc2822#s.html",
        ),
        (
            ":rfc-reference:`a b`",
            "RFC a b",
            "http://www.faqs.org/rfcs/rfca b.html",
        ),
        (
            ":PEP:`x`",
            "PEP x",
            "http://www.python.org/dev/peps/pep-000x/",
        ),
        (
            ":pep-reference:`ab`",
            "PEP ab",
            "http://www.python.org/dev/peps/pep-00ab/",
        ),
        (
            ":PEP:`-1`",
            "PEP -1",
            "http://www.python.org/dev/peps/pep-00-1/",
        ),
        (
            ":PEP:`日本`",
            "PEP 日本",
            "http://www.python.org/dev/peps/pep-00日本/",
        ),
    ];
    for (input, name, url) in cases {
        let doc = read(input, &mut Context::new(Box::new(PureHost::default()))).expect("read");
        let link = Inline::link(
            Attr::default(),
            vec![Inline::Str(name.into())],
            Target::new(url, name),
        );
        assert_eq!(doc.blocks, [Block::Para(vec![link])], "{input}");
    }
}
