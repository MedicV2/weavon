use weavon_archive::xml::XmlElement;
use weavon_ast::{Block, Inline};
use weavon_plugin_sdk::Failure;

use super::{Dialect, MAX_NODES, Role, Walker};
use crate::xml::parse;

struct Html;

impl Dialect for Html {
    fn role(&self, element: &XmlElement) -> Role {
        match element.name.local.as_str() {
            "section" => Role::Section,
            "num" | "h" => Role::Title,
            "p" | "div" => Role::Para,
            "ul" => Role::List { ordered: false },
            "ol" => Role::List { ordered: true },
            "li" => Role::Item,
            "dl" => Role::Definitions,
            "dt" => Role::Term,
            "dd" => Role::Definition,
            "table" => Role::Table,
            "thead" | "sthead" => Role::TableHead,
            "step" => Role::Step,
            "tr" => Role::Row,
            "td" => Role::Cell,
            "th" | "headcell" => Role::HeaderCell,
            "b" => Role::Strong,
            "a" => Role::Link("href"),
            "fact" => Role::Span("fact"),
            "todo" => Role::Custom,
            "script" => Role::Skip,
            _ => Role::Transparent,
        }
    }

    fn custom(&self, element: &XmlElement) -> Vec<Inline> {
        let checked = element.attr_unqualified("checked") == Some("true");
        vec![Inline::Str(
            if checked { "\u{2612}" } else { "\u{2610}" }.into(),
        )]
    }
}

fn blocks(xml: &str) -> Vec<Block> {
    let doc = parse(xml.as_bytes(), false).expect("the test XML parses");
    Walker::new(&Html)
        .blocks(&doc.root().children, 1)
        .expect("the walker converts the test XML")
}

fn text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => text.to_string(),
            Inline::Space => " ".to_owned(),
            Inline::Strong(inner) => format!("*{}*", text(inner)),
            Inline::Link(link) => format!("[{}]({})", text(&link.1), link.2.url),
            Inline::Span(span) => format!("{{{}:{}}}", span.0.attributes[0].1, text(&span.1)),
            other => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn section_titles_join_and_nest() {
    let out = blocks(
        "<r><section id='s1'><num>1.</num><h>Scope</h>Intro <b>bold</b><section><h>Inner</h><p>Text</p></section></section></r>",
    );
    let [
        Block::Header(first),
        Block::Para(intro),
        Block::Header(inner),
        Block::Para(body),
    ] = out.as_slice()
    else {
        panic!("{out:?}");
    };
    assert_eq!(
        (first.0, first.1.id.as_str(), text(&first.2).as_str()),
        (1, "s1", "1. Scope")
    );
    assert_eq!(text(intro), "Intro *bold*");
    assert_eq!((inner.0, text(&inner.2).as_str()), (2, "Inner"));
    assert_eq!(text(body), "Text");
}

#[test]
fn text_around_a_list_keeps_its_order() {
    let out =
        blocks("<r><p>Before<ul><li>one</li><li><p>two</p><p>more</p></li></ul>after</p></r>");
    let [
        Block::Para(before),
        Block::BulletList(items),
        Block::Para(after),
    ] = out.as_slice()
    else {
        panic!("{out:?}");
    };
    assert_eq!(
        (text(before).as_str(), text(after).as_str()),
        ("Before", "after")
    );
    assert!(matches!(items[0].as_slice(), [Block::Plain(_)]));
    assert_eq!(items[1].len(), 2);
}

#[test]
fn first_row_of_header_cells_is_the_header() {
    let out =
        blocks("<r><table><tr><th>Name</th><th>Value</th></tr><tr><td>a</td></tr></table></r>");
    let [Block::Table(table)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(table.head.rows.len(), 1);
    assert_eq!(table.bodies[0].body[0].cells.len(), 2);
}

#[test]
fn spans_keep_attributes_and_custom_roles_give_their_inlines() {
    let out = blocks(
        "<r><p><todo checked='true'/> Pay <fact id='f1' unit='usd'>12</fact> <a href='u'>here</a><script>x</script></p></r>",
    );
    let [Block::Para(inlines)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(text(inlines), "\u{2612} Pay {usd:12} [here](u)");
    let Inline::Span(span) = &inlines[4] else {
        panic!("{inlines:?}");
    };
    assert_eq!(span.0.id, "f1");
}

#[test]
fn definition_list_pairs_terms_and_definitions() {
    let out = blocks("<r><dl><x><dt>Term</dt><dd>One</dd><dd>Two</dd></x></dl></r>");
    let [Block::DefinitionList(entries)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].1.len(), 2);
}

#[test]
fn block_with_too_many_inlines_is_a_limit() {
    let xml = format!("<r><ul><li>{}</li></ul></r>", "w ".repeat(MAX_NODES));
    let doc = parse(xml.as_bytes(), false).expect("the test XML parses");
    let result = Walker::new(&Html).blocks(&doc.root().children, 1);
    assert_eq!(result.err(), Some(Failure::Limit));
}

#[test]
fn steps_next_to_each_other_make_a_numbered_list() {
    let out = blocks(
        "<r><p>Do this</p><step>One<step>One A</step></step> <step>Two</step><p>Done</p></r>",
    );
    let [Block::Para(_), Block::OrderedList(list), Block::Para(_)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(list.1.len(), 2);
    assert!(matches!(
        list.1[0].as_slice(),
        [Block::Para(_), Block::OrderedList(_)]
    ));
}

#[test]
fn head_of_cells_is_the_header_row() {
    let out = blocks(
        "<r><table><sthead><headcell>Name</headcell></sthead><tr><td>a</td></tr></table></r>",
    );
    let [Block::Table(table)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(table.head.rows.len(), 1);
    assert_eq!(table.bodies[0].body.len(), 1);
}

#[test]
fn spaces_at_the_edges_of_inline_elements_stay_between_words() {
    let out =
        blocks("<r><p>a<b> bold </b>b<x> plain</x><a href='u'>link </a>c<b>d<p>e</p>f</b></p></r>");
    let [Block::Para(inlines)] = out.as_slice() else {
        panic!("{out:?}");
    };
    assert_eq!(text(inlines), "a *bold* b plain[link](u) c*d e f*");
}
