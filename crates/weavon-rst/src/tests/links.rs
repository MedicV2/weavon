//! The Pandoc oracle gave each expected text.

use weavon_ast::{Attr, Block, Inline, Target};
use weavon_core::WriterOptions;

use super::write;

fn s(text: &str) -> Inline {
    Inline::Str(text.into())
}

fn link(label: Vec<Inline>) -> Inline {
    Inline::link(Attr::default(), label, Target::new("u", ""))
}

fn image(label: Vec<Inline>, url: &str) -> Inline {
    Inline::image(Attr::default(), label, Target::new(url, ""))
}

fn span(inlines: Vec<Inline>) -> Inline {
    Inline::span(Attr::default(), inlines)
}

fn para(inlines: Vec<Inline>) -> Vec<Block> {
    vec![Block::Para(inlines)]
}

#[test]
fn a_label_is_inline_text_without_emphasis() {
    let icon = || image(vec![s("i")], "i.png");
    let cases = [
        (link(vec![s("a_"), s("b")]), "`a\\_b <u>`__\n"),
        (
            link(vec![s("a"), Inline::code(Attr::default(), "x_".into())]),
            "`a\\ ``x_`` <u>`__\n",
        ),
        (
            link(vec![s("a"), Inline::Emph(vec![s("b")]), s("c")]),
            "`a\\ b\\ c <u>`__\n",
        ),
        (
            link(vec![span(vec![Inline::Emph(vec![s("a")])])]),
            "`*a* <u>`__\n",
        ),
        (
            link(vec![s("a"), Inline::LineBreak, s("b")]),
            "`a\nb <u>`__\n",
        ),
        (
            link(vec![Inline::Emph(vec![s("x"), icon()])]),
            "`x\\ i <u>`__\n",
        ),
        (
            link(vec![s("x"), icon()]),
            "`x\\ |i| <u>`__\n\n.. |i| image:: i.png\n",
        ),
        (link(vec![Inline::Space]), "` <u>`__\n"),
        (link(vec![Inline::Space, s("a")]), "`a <u>`__\n"),
        (
            link(vec![Inline::Emph(vec![Inline::Space, s("a")])]),
            "`a <u>`__\n",
        ),
        (link(vec![s(" a ")]), "` a  <u>`__\n"),
        (
            image(vec![s("a_"), s("b")], "u"),
            "|a\\_b|\n\n.. |a\\_b| image:: u\n",
        ),
        (
            image(vec![s("x"), icon()], "u"),
            "|x\\ i|\n\n.. |x\\ i| image:: u\n",
        ),
        (
            image(vec![span(vec![icon()])], "u"),
            "||i||\n\n.. ||i|| image:: u\n.. |i| image:: i.png\n",
        ),
        (
            image(vec![Inline::Space], "u"),
            "|image1|\n\n.. |image1| image:: u\n",
        ),
        (
            image(vec![s("a"), Inline::Emph(vec![s("b"), Inline::Space])], "u"),
            "|a\\ b|\n\n.. |a\\ b| image:: u\n",
        ),
    ];
    for (inline, expected) in cases {
        let text = format!("{inline:?}");
        assert_eq!(
            write(para(vec![inline]), &WriterOptions::default()),
            expected,
            "{text}"
        );
    }
}

#[test]
fn a_reference_link_repeats_its_label() {
    let mut options = WriterOptions::default();
    options.reference_links = true;
    let cases = [
        (vec![s("a_"), s("b")], "`a\\_b`_\n\n.. _a\\_b: u"),
        (vec![s("a:b")], "`a:b`_\n\n.. _`a:b`: u"),
        (
            vec![Inline::Math(weavon_ast::MathType::InlineMath, "x".into())],
            "`:math:`x``_\n\n.. _`:math:`x``: u",
        ),
        (vec![Inline::Subscript(vec![s("x")])], "`x`_\n\n.. _x: u"),
    ];
    for (label, expected) in cases {
        assert_eq!(write(para(vec![link(label)]), &options), expected);
    }
}

#[test]
fn an_image_name_wraps_in_text_but_not_in_its_definition() {
    let mut options = WriterOptions::default();
    options.columns = 12;
    let words = vec![
        s("aaaa"),
        Inline::Space,
        s("bbbb"),
        Inline::Space,
        s("cccc"),
        Inline::Space,
        s("dddd"),
    ];
    let inlines = vec![
        s("xx"),
        Inline::Space,
        image(words, "u"),
        Inline::Space,
        s("yy"),
    ];
    assert_eq!(
        write(para(inlines), &options),
        "xx |aaaa\nbbbb cccc\ndddd| yy\n\n.. |aaaa bbbb cccc dddd| image:: u\n"
    );
}

#[test]
fn a_link_is_bare_when_its_label_is_its_uri() {
    let to = |label: Vec<Inline>, url: &str| {
        para(vec![Inline::link(
            Attr::default(),
            label,
            Target::new(url, ""),
        )])
    };
    let bare = [
        (vec![s("http://x.org")], "http://x.org"),
        (vec![s("HTTP://X.ORG")], "HTTP://X.ORG"),
        (vec![s("http:x")], "http:x"),
        (vec![s("http:")], "http:"),
        (vec![s("http://")], "http://"),
        (vec![s("http://x/a%20")], "http://x/a%20"),
        (vec![s("http://x/é")], "http://x/é"),
        (vec![s("http://x/a?b?c")], "http://x/a?b?c"),
        (vec![s("ftp://a:b@c:21/d?e#f")], "ftp://a:b@c:21/d?e#f"),
        (vec![s("a@b")], "mailto:a@b"),
        (
            vec![Inline::Emph(vec![Inline::Strong(vec![s("http://x.org")])])],
            "http://x.org",
        ),
        (
            vec![Inline::Space, s("http://x.org"), Inline::SoftBreak],
            "http://x.org",
        ),
        (vec![s(""), s("http://x.org")], "http://x.org"),
    ];
    for (label, url) in bare {
        let text = format!("{label:?}");
        let expected = format!("{}\n", url.strip_prefix("mailto:").unwrap_or(url));
        assert_eq!(
            write(to(label, url), &WriterOptions::default()),
            expected,
            "{text}"
        );
    }
    let explicit = [
        (vec![s("a")], "a"),
        (vec![s("a.html")], "a.html"),
        (vec![s("#a")], "#a"),
        (vec![s("//x.org")], "//x.org"),
        (vec![s("x:y")], "x:y"),
        (vec![s("mailto:a@b")], "mailto:a@b"),
        (vec![s("a b")], "mailto:a b"),
        (vec![s("a@b")], "MAILTO:a@b"),
        (vec![s("https://x.org/a b")], "https://x.org/a b"),
        (vec![s("http://x/a%zz")], "http://x/a%zz"),
        (vec![s("http://x/a{b")], "http://x/a{b"),
        (vec![s("http://x/a#b#c")], "http://x/a#b#c"),
        (vec![s("http://x:80a/")], "http://x:80a/"),
        (vec![s("http://a@b@c/")], "http://a@b@c/"),
        (vec![s("http://[::1]/")], "http://[::1]/"),
        (vec![s("http://x"), s(".org")], "http://x.org"),
        (vec![span(vec![s("http://x.org")])], "http://x.org"),
        (
            vec![Inline::code(Attr::default(), "http://x.org".into())],
            "http://x.org",
        ),
    ];
    for (label, url) in explicit {
        let text = format!("{label:?}");
        let out = write(to(label, url), &WriterOptions::default());
        assert!(
            out.starts_with('`') && out.ends_with(">`__\n"),
            "{text}: {out}"
        );
    }
}
