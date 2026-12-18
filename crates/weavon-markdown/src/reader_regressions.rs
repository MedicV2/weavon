use crate::tests::read_with;
use weavon_ast::{
    Attr, Block, Format, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, QuoteType,
};

fn blocks(input: &str) -> Vec<Block> {
    read_with(input, "markdown").blocks
}

fn words(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for word in text.split_whitespace() {
        if !inlines.is_empty() {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str(word.into()));
    }
    inlines
}

#[test]
fn raw_tex_overlay_characters() {
    for (command, rest) in [
        (r"\lambda ", "< 1 $ and K > 0"),
        (r"\alpha ", "< x $ y > z"),
    ] {
        let mut expected = vec![Inline::raw_inline(Format::new("tex"), command.into())];
        expected.extend(words(rest));
        assert_eq!(blocks(&format!("{command}{rest}")), [Block::Para(expected)]);
    }
    for text in [r"\lambda < 1 and K > 0", r"\only<beamer><é:+٢-@,|>{x}"] {
        assert_eq!(
            blocks(text),
            [Block::raw_block(Format::new("tex"), text.into())]
        );
    }
    let tex = |s: &str| Inline::raw_inline(Format::new("tex"), s.into());
    let html = |s: &str| Inline::raw_inline(Format::new("html"), s.into());
    for (input, tail) in [
        (r"\foo<article>{x}", vec![tex(r"\foo<article>{x}")]),
        (
            r"\foo<a/b>{ok}",
            vec![tex(r"\foo"), html("<a/b>"), Inline::Str("{ok}".into())],
        ),
        (
            r"\foo<a<b>{ok}",
            vec![
                tex(r"\foo"),
                Inline::Str("<a".into()),
                html("<b>"),
                Inline::Str("{ok}".into()),
            ],
        ),
    ] {
        let mut expected = vec![Inline::Str("X".into()), Inline::Space];
        expected.extend(tail);
        assert_eq!(blocks(&format!("X {input}")), [Block::Para(expected)]);
    }
    let command = format!(r"\only<{}>", "1-".repeat(40));
    assert_eq!(
        blocks(&format!("X {command}!")),
        [Block::Para(vec![
            Inline::Str("X".into()),
            Inline::Space,
            Inline::raw_inline(Format::new("tex"), command.into()),
            Inline::Str("!".into())
        ])]
    );
    for body in ["?", "1.2", "1/2", "a_b", "a\nb", "xml", "", "x\u{a0}y"] {
        let input = weavon_ast::join_text!("X \\foo<", body, ">");
        let document = blocks(&input);
        assert!(
            matches!(&document[..], [Block::Para(xs)] if xs.get(2) == Some(&Inline::raw_inline(Format::new("tex"), "\\foo".into()))),
            "{input:?}"
        );
    }
}

#[test]
fn fence_after_nested_item() {
    let plain = |s| Block::Plain(words(s));
    let lists = |marker, items| match marker {
        "-" => Block::BulletList(items),
        _ => Block::ordered_list(
            ListAttributes {
                start: 1,
                style: ListNumberStyle::Decimal,
                delim: ListNumberDelim::Period,
            },
            items,
        ),
    };
    let code = Block::code_block(Attr::new("", vec!["sh".into()], vec![]), "x".into());
    for marker in ["-", "1."] {
        for fence in ["~~~", "```"] {
            let fence = weavon_ast::join_text!(fence, "sh\nx\n", fence);
            let indent = " ".repeat(marker.len() + 1);
            let nested = lists(marker, vec![vec![plain("b:")]]);
            let item = format!("{marker} a\n{indent}{marker} b:");
            assert_eq!(
                blocks(&format!("{item}\n{fence}")),
                [lists(
                    marker,
                    vec![vec![plain("a"), nested.clone(), code.clone()]]
                )]
            );
            assert_eq!(
                blocks(&format!("{item}\n\n{fence}")),
                [lists(marker, vec![vec![plain("a"), nested]]), code.clone()]
            );
            assert_eq!(
                blocks(&format!("{marker} a\n{fence}")),
                [lists(marker, vec![vec![plain("a")]]), code.clone()]
            );
        }
    }
}

#[test]
fn alternating_quote_context() {
    let double = |s| Inline::Quoted(QuoteType::DoubleQuote, words(s));
    for (input, first, between, second) in [
        (
            r#""He said 'yes" and "no' ok.""#,
            "He said ’yes",
            "and",
            "no’ ok.",
        ),
        (
            r#""say, 'They've got salt," Bible said, "Well, ok.""#,
            "say, ’They’ve got salt,",
            "Bible said,",
            "Well, ok.",
        ),
    ] {
        let mut expected = vec![double(first), Inline::Space];
        expected.extend(words(between));
        expected.extend([Inline::Space, double(second)]);
        assert_eq!(blocks(input), [Block::Para(expected)]);
    }
    let deepest = double("b");
    let inner = Inline::Quoted(
        QuoteType::SingleQuote,
        vec![Inline::Str("a".into()), Inline::Space, deepest],
    );
    assert_eq!(
        blocks(r#""outer 'a "b"' end""#),
        [Block::Para(vec![Inline::Quoted(
            QuoteType::DoubleQuote,
            vec![
                Inline::Str("outer".into()),
                Inline::Space,
                inner,
                Inline::Space,
                Inline::Str("end".into())
            ]
        )])]
    );
}

#[test]
fn single_quotes_around_punctuation() {
    for (input, prefix) in [
        ("a '-'", "a"),
        ("c == '-'", "c =="),
        ("c == '_' || c == '-'", "c == ’_’ || c =="),
    ] {
        let mut expected = words(prefix);
        expected.extend([
            Inline::Space,
            Inline::Quoted(QuoteType::SingleQuote, words("-")),
        ]);
        assert_eq!(blocks(input), [Block::Para(expected)]);
    }
}

#[test]
fn escaped_break_on_its_own_line() {
    for indent in ["", " ", "  "] {
        let input = weavon_ast::join_text!("- a\n", indent, "\\\n- b");
        assert_eq!(
            blocks(&input),
            [Block::BulletList(vec![
                vec![Block::Plain(vec![
                    Inline::Str("a".into()),
                    Inline::LineBreak
                ])],
                vec![Block::Plain(words("b"))]
            ])]
        );
    }
    for (input, breaks) in [("a\n\\\nb", 1), ("a\n\\\n\\\nb", 2), ("a  \n\\\nb", 2)] {
        let mut expected = words("a");
        expected.extend(std::iter::repeat_n(Inline::LineBreak, breaks));
        expected.extend(words("b"));
        assert_eq!(blocks(input), [Block::Para(expected)]);
    }
    let line = vec![
        Inline::Str("a".into()),
        Inline::LineBreak,
        Inline::Str("b".into()),
    ];
    assert_eq!(
        blocks("*a\n\\\nb*"),
        [Block::Para(vec![Inline::Emph(line.clone())])]
    );
    assert_eq!(
        blocks("\"a\n\\\nb\""),
        [Block::Para(vec![Inline::Quoted(
            QuoteType::DoubleQuote,
            line
        )])]
    );
}

/// `expected` is the output of the oracle `pandoc -f markdown -t json`.
fn assert_pandoc_json(input: &str, expected: &str) {
    let actual = weavon_ast::json::to_json(&read_with(input, "markdown"));
    assert_eq!(actual, expected, "input: {input:?}");
}

#[test]
fn a_closing_tag_after_a_void_or_self_closing_tag_stays_in_the_paragraph() {
    for (input, expected) in [
        (
            "<source>\ntext\n</source>\n",
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"RawBlock","c":["html","<source>"]},{"t":"Para","c":[{"t":"Str","c":"text"},{"t":"SoftBreak"},{"t":"RawInline","c":["html","</source>"]}]}]}"#,
        ),
        (
            "<embed attr=\"x\">\ntext\n</embed>\nafter\n",
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"RawBlock","c":["html","<embed attr=\"x\">"]},{"t":"Para","c":[{"t":"Str","c":"text"},{"t":"SoftBreak"},{"t":"RawInline","c":["html","</embed>"]},{"t":"SoftBreak"},{"t":"Str","c":"after"}]}]}"#,
        ),
        (
            "<track />\ntext\n</track>\n",
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"RawBlock","c":["html","<track />"]},{"t":"Para","c":[{"t":"Str","c":"text"},{"t":"SoftBreak"},{"t":"RawInline","c":["html","</track>"]}]}]}"#,
        ),
        (
            "<area>\ntext\n</area>\n",
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"RawBlock","c":["html","<area>"]},{"t":"Para","c":[{"t":"Str","c":"text"},{"t":"SoftBreak"},{"t":"RawInline","c":["html","</area>"]}]}]}"#,
        ),
        (
            "<video />\ntext\n</video>\n",
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"RawBlock","c":["html","<video />"]},{"t":"Para","c":[{"t":"Str","c":"text"},{"t":"SoftBreak"},{"t":"RawInline","c":["html","</video>"]}]}]}"#,
        ),
        (
            "<hr>\n- a\n</hr>\n",
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"RawBlock","c":["html","<hr>"]},{"t":"BulletList","c":[[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"RawBlock","c":["html","</hr>"]}]]}]}"#,
        ),
        (
            "<div>\n<source>\ntext\n</source>\n</div>\n",
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Div","c":[["",[],[]],[{"t":"RawBlock","c":["html","<source>"]},{"t":"Para","c":[{"t":"Str","c":"text"},{"t":"SoftBreak"},{"t":"RawInline","c":["html","</source>"]}]}]]}]}"#,
        ),
    ] {
        assert_pandoc_json(input, expected);
    }
}
