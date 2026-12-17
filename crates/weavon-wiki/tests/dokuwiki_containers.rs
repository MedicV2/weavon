//! Checks DokuWiki headings, rules, and lists inside quotes, list items, and
//! divs against <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

use weavon_ast::{
    Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Meta, Pandoc,
};
use weavon_core::{Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(blocks: Vec<Block>) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let writer = weavon_wiki::writer("dokuwiki").ok_or("Missing writer.")?;
    let Output::Text(text) = writer.write(&doc, &WriterOptions::default(), &mut Context::pure())?
    else {
        return Err("Expected text output.".into());
    };
    Ok(text.to_string())
}

fn check<const N: usize>(cases: [(Vec<Block>, &str); N]) -> TestResult {
    for (blocks, expected) in cases {
        assert_eq!(write(blocks.clone())?, expected, "{blocks:?}");
    }
    Ok(())
}

fn text(value: &str) -> Vec<Inline> {
    if value.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Str(value.into())]
    }
}

fn para(value: &str) -> Block {
    Block::Para(text(value))
}

fn plain(value: &str) -> Block {
    Block::Plain(text(value))
}

fn heading(level: i64, value: &str) -> Block {
    Block::header(level, Attr::default(), text(value))
}

fn ordered(start: i64, items: Vec<Vec<Block>>) -> Block {
    let attr = ListAttributes {
        start,
        style: ListNumberStyle::Decimal,
        delim: ListNumberDelim::Period,
    };
    Block::ordered_list(attr, items)
}

fn note_in(value: &str, note: &str) -> Block {
    let mut inlines = text(value);
    inlines.push(Inline::Note(vec![para(note)]));
    Block::Para(inlines)
}

#[test]
fn headings_in_quotes_and_list_items_match_pandoc() -> TestResult {
    let cases = [
        (
            vec![Block::BlockQuote(vec![heading(2, "a")])],
            "===== a =====\n",
        ),
        (
            vec![Block::BlockQuote(vec![heading(1, "")])],
            "======  ======\n",
        ),
        (
            vec![Block::BulletList(vec![vec![heading(2, "a")]])],
            "  * <WRAP>\n===== a =====\n\n</WRAP>\n",
        ),
        (
            vec![Block::BulletList(vec![vec![heading(2, "")]])],
            "  * <WRAP>\n=====  =====\n\n</WRAP>\n",
        ),
        (
            vec![ordered(1, vec![vec![para("p"), heading(3, "a")]])],
            "  - <WRAP>\np\n==== a ====\n\n</WRAP>\n",
        ),
        (
            vec![Block::DefinitionList(vec![(
                text("t"),
                vec![vec![heading(2, "a")]],
            )])],
            "  * **t** <WRAP>\n===== a =====\n\n</WRAP>\n",
        ),
        (
            vec![Block::BulletList(vec![vec![Block::BlockQuote(vec![
                para("p"),
                heading(2, "a"),
            ])]])],
            "  * <WRAP>\n> p\n===== a =====\n\n</WRAP>\n",
        ),
        (
            vec![
                Block::div(
                    Attr::default(),
                    vec![Block::BlockQuote(vec![heading(2, "a")])],
                ),
                para("z"),
            ],
            "===== a =====\n\n\nz\n",
        ),
    ];
    check(cases)
}

#[test]
fn quote_marks_follow_pandoc_into_lists_rules_and_notes() -> TestResult {
    let cases = [
        (
            vec![Block::BlockQuote(vec![
                Block::BulletList(vec![vec![para("p")], vec![plain("q")]]),
                Block::code_block(Attr::default(), "c".into()),
            ])],
            ">   * > p\n>   * q\n\n> <code>\nc\n</code>\n",
        ),
        (
            vec![Block::BlockQuote(vec![
                para("p"),
                Block::HorizontalRule,
                para("q"),
            ])],
            "> p\n\n\n----\n\n> q\n",
        ),
        (
            vec![Block::BlockQuote(vec![
                Block::BlockQuote(vec![para("p")]),
                ordered(1, vec![vec![para("q")]]),
            ])],
            ">> p\n\n>   - q\n",
        ),
        (
            vec![Block::BlockQuote(vec![note_in("x", "n")])],
            "> x((n\n))\n",
        ),
    ];
    check(cases)
}

#[test]
fn items_with_nested_lists_wrap_as_pandoc_does() -> TestResult {
    let cases = [
        (
            vec![Block::BulletList(vec![vec![
                plain("c"),
                ordered(2, vec![vec![plain("s")]]),
            ]])],
            "  * <WRAP>\nc\n    - s\n</WRAP>\n",
        ),
        (
            vec![Block::BulletList(vec![vec![
                plain("c"),
                Block::BulletList(vec![vec![para("p"), para("q")]]),
            ]])],
            "  * <WRAP>\nc\n    * <WRAP>\np\nq\n</WRAP>\n</WRAP>\n",
        ),
        (
            vec![Block::BulletList(vec![vec![
                plain("c"),
                ordered(1, vec![vec![plain("s")]]),
            ]])],
            "  * c\n    - s\n",
        ),
    ];
    check(cases)
}
