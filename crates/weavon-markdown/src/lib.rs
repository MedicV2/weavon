//! The Pandoc Markdown reader.
//!
//! One parser reads `markdown`, `markdown_strict`, `markdown_phpextra`,
//! `markdown_mmd` and `markdown_github`. The formats differ only in their
//! default extensions, which the program puts in `ReaderOptions::extensions`.
//!
//! The reader works in two phases. The block phase splits the lines into
//! blocks and keeps the raw text of each inline run in a placeholder. It also
//! collects the link references and the note definitions. The inline phase
//! then parses each placeholder, so that a link can use a reference that the
//! document defines later.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

use weavon_core::shared::IntoText;
mod block;
#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod conformance_tests;
#[cfg(test)]
mod depth_tests;
mod inline;
mod native;
#[cfg(test)]
mod native_tests;
#[cfg(test)]
mod perf_tests;
mod raw_tex;
#[cfg(test)]
mod reader_regressions;
#[cfg(test)]
mod span_tests;
mod tables;
#[cfg(test)]
mod wave9_tests;
mod yaml;

pub(crate) use weavon_markdown_core::step;
pub(crate) use weavon_markdown_core::tokens;
#[cfg(test)]
pub(crate) use weavon_markdown_core::{CACHE_MISMATCHES, STEPS, check_cache};

use std::sync::Arc;

pub use native::{BLOCK_REF_CLASS, EMBED_CLASS, TAG_CLASS, obsidian_extensions, read_obsidian};

use weavon_ast::Pandoc;
use weavon_core::{
    Context, Extension, FormatId, LogMessage, Reader, ReaderOptions, Result, Sources,
};

/// The format names that this crate reads.
pub const FORMATS: &[&str] = &[
    "markdown",
    "markdown_strict",
    "markdown_phpextra",
    "markdown_mmd",
    "markdown_github",
];

/// Returns the reader for a format name of this crate, for example `markdown`.
pub fn reader(format: &str) -> Option<Reader> {
    if !FORMATS.contains(&format) {
        return None;
    }
    let deprecated = format == FormatId::MarkdownGithub;
    Some(Reader::Text(Arc::new(
        move |sources: &Sources, options: &ReaderOptions, context: &mut Context| {
            if deprecated {
                context.report(LogMessage::Deprecated(
                    "markdown_github".into_text(),
                    "Use gfm instead.".into_text(),
                ));
            }
            read_sources(sources, options, context)
        },
    )))
}

/// Returns the writer for a format name of this crate. This crate has no writer yet.
pub fn writer(_format: &str) -> Option<weavon_core::Writer> {
    None
}

fn read_sources(
    sources: &Sources,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let name = sources
        .0
        .first()
        .map(|source| source.name.clone())
        .unwrap_or_default();
    let mut parser = block::new_parser(options, &name, context.limits.max_nesting_depth);
    if options
        .extensions
        .contains(weavon_core::Extension::RebaseRelativePaths)
    {
        parser.set_sources(sources);
    }
    parse(&sources.as_cow(), parser, context)
}

/// Reads Markdown text into a document.
///
/// `source_name` is the name for messages. An empty name means standard input.
pub fn read_markdown(
    text: &str,
    source_name: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let parser = block::new_parser(options, source_name, context.limits.max_nesting_depth);
    parse(text, parser, context)
}

fn parse(text: &str, mut parser: block::Parser, context: &mut Context) -> Result<Pandoc> {
    parser.expansion_left = context.limits.max_output_size.min(
        (text.len() as u64)
            .saturating_mul(32)
            .saturating_add(4 << 20),
    );
    parser.deadline = context.deadline();
    parser.cancel = context.cancel_token().cloned();
    parser.max_table_cells = context.limits.max_table_cells;
    parser.track_spans = context.track_source_spans();
    let result = parser.parse_document(text);
    let texts = std::mem::take(&mut block::Cold(&mut parser).cold_state_mut().graphicspath_texts);
    if !texts.is_empty() {
        let macros = parser.ext(Extension::LatexMacros);
        context
            .state
            .resource_path
            .extend(weavon_latex_reader::graphicspath_folders(
                texts.iter().map(|text| &**text),
                macros,
            ));
    }
    if let Ok(doc) = &result {
        context.store_spans(parser.take_span_recorder(), &doc.blocks);
    }
    for message in parser.take_log() {
        context.report(message);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_core::{Error, Extensions, default_extensions};

    #[test]
    fn repeated_footnotes_charge_the_read_budget() {
        let mut options = ReaderOptions::default();
        options.extensions = default_extensions("markdown");
        let mut context = Context::pure();
        context.limits.max_output_size = 20;
        let input = "One[^n] and two[^n].\n\n[^n]: A short note.";
        assert!(matches!(
            read_markdown(input, "", &options, &mut context),
            Err(Error::App(_))
        ));
        context.limits.max_output_size = 128;
        assert!(read_markdown(input, "", &options, &mut context).is_ok());
    }

    pub(crate) fn read_with(text: &str, format: &str) -> Pandoc {
        let mut options = ReaderOptions::default();
        options.extensions = default_extensions(format);
        let mut context = Context::pure();
        read_markdown(text, "", &options, &mut context).unwrap_or_default()
    }

    #[test]
    fn scripts_allow_spaces_in_span_attributes() {
        use weavon_ast::{Block, Inline};
        for markup in [
            r#"x^[z]{a=1 b=2}\ k^"#,
            r#"x^[z]{a="1 2"}^"#,
            r#"x^[z]{a="^ a"}^"#,
        ] {
            let doc = read_with(markup, "markdown");
            assert!(
                matches!(
                    doc.blocks.as_slice(),
                    [Block::Para(inlines)]
                        if matches!(inlines.as_slice(), [Inline::Str(_), Inline::Superscript(body)]
                            if matches!(body.first(), Some(Inline::Span(b))
                                if b.0.attributes.first().is_some_and(|(key, _)| key == "a")))
                ),
                "{markup}"
            );
        }
        for markup in [
            r#"x^[a b]{a=1 b=2}^"#,
            "x^\x60a b\x60^",
            r#"x^[z](u\ "a b")^"#,
        ] {
            let doc = read_with(markup, "markdown");
            assert!(
                matches!(
                    doc.blocks.as_slice(),
                    [Block::Para(inlines)]
                        if !inlines.iter().any(|inline| matches!(inline, Inline::Superscript(_)))
                ),
                "{markup}"
            );
        }
    }

    #[test]
    fn link_destinations_and_titles_use_decoded_text() {
        use weavon_ast::{Block, Inline, Target};
        for (source, url, title) in [
            ("[x](u  v)", "u%20v", ""),
            ("[x](u\n  v)", "u%20v", ""),
            ("[x](<u  v>)", "u%20%20v", ""),
            ("<a@t&eacute;st.io>", "mailto:a@tést.io", ""),
            ("[x]\n\n[x]: /&uuml; \"&ouml;\"", "/ü", "ö"),
        ] {
            let doc = read_with(source, "markdown");
            assert!(
                matches!(
                    doc.blocks.as_slice(),
                    [Block::Para(inlines)]
                        if matches!(inlines.as_slice(), [Inline::Link(b)]
                            if b.2 == Target::new(url, title))
                ),
                "{source}: {:?}",
                doc.blocks
            );
        }
    }

    #[test]
    fn forward_example_reference_reserves_a_citation_number() {
        use weavon_ast::{Block, Inline};
        for (source, expected) in [
            ("See (@k).\n\n(@k) item\n\n[@z]", 2),
            ("(@k) item\n\nSee (@k).\n\n[@z]", 1),
        ] {
            let doc = read_with(source, "markdown");
            assert!(
                matches!(doc.blocks.last(), Some(Block::Para(inlines))
                if matches!(inlines.as_slice(), [Inline::Cite(b)]
                    if b.0.first().is_some_and(|cite| cite.note_num == expected))),
                "{source}: {:?}",
                doc.blocks
            );
        }
    }

    #[test]
    fn table_geometry_uses_display_columns_and_physical_lines() {
        use weavon_ast::{Alignment, Block, ColWidth};
        let source = "+--+--+\n|a\u{200c}b|xy|\n+--+--+";
        let doc = read_with(source, "markdown");
        assert!(matches!(doc.blocks.as_slice(), [Block::Table(table)]
            if table.col_specs.len() == 2
                && table.col_specs.iter().all(|spec| spec.width == ColWidth::ColWidth(3.0 / ReaderOptions::default().columns as f64))
                && matches!(table.bodies.as_slice(), [body]
                    if matches!(body.body.as_slice(), [row]
                        if matches!(row.cells.as_slice(), [left, right]
                            if weavon_core::shared::stringify_blocks(&left.content) == "a\u{200c}b"
                                && weavon_core::shared::stringify_blocks(&right.content) == "xy")))));

        let source = "    A   B\n  ---   ---\n    a   b\n\n  : title";
        let doc = read_with(source, "markdown");
        assert!(matches!(doc.blocks.as_slice(), [Block::Table(table)]
            if table.head.rows.first().is_some_and(|row| row.cells.len() == 2)
                && weavon_core::shared::stringify_blocks(&table.caption.long) == "title"));

        let source = "------  ---\na       xyz\nb       x\n\nc       d\n------  ---";
        let doc = read_with(source, "markdown");
        assert!(matches!(doc.blocks.as_slice(), [Block::Table(table)]
            if table.col_specs.last().is_some_and(|spec| spec.align == Alignment::AlignDefault)));
    }

    #[test]
    fn a_url_citation_key_keeps_its_internal_slashes() {
        use weavon_ast::{Block, Inline};
        let doc = read_with(
            "[@url:http://example.org/article]. @url:https://example.org/path.",
            "markdown",
        );
        assert!(matches!(
            doc.blocks.as_slice(),
            [Block::Para(inlines)] if matches!(
                inlines.as_slice(),
                [Inline::Cite(first), Inline::Str(period), Inline::Space,
                 Inline::Cite(second), Inline::Str(last_period)]
                    if first.0[0].id == "url:http://example.org/article"
                        && second.0[0].id == "url:https://example.org/path"
                        && period == "." && last_period == "."
            )
        ));
    }

    #[test]
    fn emphasis_longer_than_64_bytes_does_not_close_early() {
        use weavon_ast::{Block, Inline};
        let input = "*Every river turns west near, warehouses carrying salt, and two harvests before midwinter so farmers can trade grain early.*";
        let doc = read_with(input, "markdown");
        assert!(matches!(
            doc.blocks.as_slice(),
            [Block::Para(inlines)] if matches!(inlines.as_slice(), [Inline::Emph(_)])
        ));
        assert_eq!(
            weavon_core::shared::stringify_blocks(&doc.blocks),
            &input[1..input.len() - 1]
        );
    }

    #[test]
    fn author_in_text_citations_share_a_note_number() {
        use weavon_ast::{Block, CitationMode, Inline};

        for (source, suffix, prefix) in [
            ("@a [p. 33; @b]", "p.\u{a0}33", vec![]),
            (
                "@a [p.12; see also @b]",
                "p.12",
                vec![
                    Inline::Str("see".into()),
                    Inline::Space,
                    Inline::Str("also".into()),
                ],
            ),
        ] {
            let doc = read_with(source, "markdown");
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                panic!("Expected one paragraph");
            };
            let [Inline::Cite(bx)] = inlines.as_slice() else {
                panic!("Expected one citation group");
            };
            let (citations, _) = &**bx;
            let [first, second] = citations.as_slice() else {
                panic!("Expected two citations");
            };
            assert_eq!(first.id, "a");
            assert_eq!(first.mode, CitationMode::AuthorInText);
            assert_eq!(first.suffix, [Inline::Str(suffix.into())]);
            assert_eq!(second.id, "b");
            assert_eq!(second.prefix, prefix);
            assert_eq!(second.mode, CitationMode::NormalCitation);
            assert_eq!((first.note_num, second.note_num), (1, 1));
        }
    }

    #[test]
    fn an_abbreviation_keeps_a_space_before_a_citation() {
        use weavon_ast::{Block, Inline};
        let doc = read_with("al. [@k] and al. example", "markdown");
        assert!(matches!(
            doc.blocks.as_slice(),
            [Block::Para(inlines)] if matches!(
                inlines.as_slice(),
                [Inline::Str(abbr), Inline::Space, Inline::Cite(..), Inline::Space,
                 Inline::Str(join), Inline::Space, Inline::Str(example)]
                    if abbr == "al." && join == "and" && example == "al.\u{a0}example"
            )
        ));
    }

    #[test]
    fn a_nested_list_can_end_a_tight_ordered_list_item() {
        use weavon_ast::Block;
        let doc = read_with("1. First\n    * Nested\n\n1. Second\n", "markdown");
        assert!(matches!(
            doc.blocks.as_slice(),
            [Block::OrderedList(b)]
                if matches!(b.1.as_slice(), [first, second]
                    if matches!(first.as_slice(), [Block::Plain(_), Block::BulletList(_)])
                        && matches!(second.as_slice(), [Block::Plain(_)]))
        ));
    }

    /// `pandoc -t native -s`: the key `*` of `nocite: '@*'` and of the
    /// body, in each citation form.
    #[test]
    fn a_star_is_a_citation_key() {
        use weavon_ast::{CitationMode, Inline, MetaValue};
        let doc = read_with(
            "---\nnocite: '@*'\n---\n\nA @* and [@*] and [-@*] and @*x and @**\n",
            "markdown",
        );
        let keys = |inlines: &[Inline]| -> Vec<(weavon_ast::Text, CitationMode)> {
            inlines
                .iter()
                .filter_map(|inline| match inline {
                    Inline::Cite(b) => {
                        let (citations, _) = &**b;
                        Some((citations[0].id.clone(), citations[0].mode))
                    }
                    _ => None,
                })
                .collect()
        };
        let Some(MetaValue::MetaInlines(nocite)) = doc.meta.get("nocite") else {
            panic!("no nocite inlines: {:?}", doc.meta);
        };
        assert_eq!(keys(nocite), [("*".into(), CitationMode::AuthorInText)]);
        let Some(weavon_ast::Block::Para(inlines)) = doc.blocks.first() else {
            panic!("no paragraph");
        };
        assert_eq!(
            keys(inlines),
            [
                ("*".into(), CitationMode::AuthorInText),
                ("*".into(), CitationMode::NormalCitation),
                ("*".into(), CitationMode::SuppressAuthor),
                ("*x".into(), CitationMode::AuthorInText),
                ("*".into(), CitationMode::AuthorInText),
            ]
        );
    }

    #[test]
    fn reader_knows_each_format() {
        for format in FORMATS {
            assert!(reader(format).is_some());
        }
        assert!(reader("commonmark").is_none());
        assert!(writer("markdown").is_none());
    }

    #[test]
    fn reads_through_the_reader_interface() {
        let Some(Reader::Text(reader)) = reader("markdown") else {
            return;
        };
        let mut options = ReaderOptions::default();
        options.extensions = Extensions::empty();
        let mut context = Context::pure();
        let doc = reader
            .read(&Sources::from_text("*a*"), &options, &mut context)
            .unwrap_or_default();
        assert_eq!(
            weavon_ast::json::to_json(&doc),
            r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Emph","c":[{"t":"Str","c":"a"}]}]}]}"#
        );
    }

    #[test]
    fn mmd_header_identifier_and_title_block_lowercase_greek_sigma_per_char() {
        let mut opts = ReaderOptions::default();
        opts.extensions = default_extensions("markdown");
        opts.extensions
            .enable(weavon_core::Extension::MmdHeaderIdentifiers);
        let doc_ext =
            read_markdown("# Heading [ΟΣ]\n", "", &opts, &mut Context::pure()).unwrap_or_default();
        assert!(
            matches!(
                doc_ext.blocks.as_slice(),
                [weavon_ast::Block::Header(b)] if b.1.id == "οσ"
            ),
            "unexpected blocks for markdown+mmd_header_identifiers: {:?}",
            doc_ext.blocks
        );

        for (input, expected_id) in [("# Heading [ΟΣ]\n", "οσ"), ("# Heading [AΣ]\n", "aσ")] {
            let doc = read_with(input, "markdown_mmd");
            assert!(
                matches!(
                    doc.blocks.as_slice(),
                    [weavon_ast::Block::Header(b)] if b.1.id == expected_id
                ),
                "unexpected blocks for {input:?} (markdown_mmd): {:?}",
                doc.blocks
            );
        }

        let title_doc = read_with("ΟΣ: hello\n\nBody\n", "markdown_mmd");
        assert!(
            title_doc.meta.get("οσ").is_some(),
            "expected per-char lowercased MMD title key 'οσ', got: {:?}",
            title_doc.meta
        );
    }

    #[test]
    fn yaml_metadata_strings_without_final_newline_match_pandoc() {
        use weavon_ast::{Block, Inline, MetaValue};
        let s = |t: &str| Inline::Str(t.into());

        // I-CLI-55: trailing backslash without final line break stays literal.
        for (yaml_line, expected) in [
            (r#"x: "a\\""#, vec![s("a\\")]),
            (r#"x: "a\\\\""#, vec![s("a\\")]),
            (r#"x: "a\\\\\\""#, vec![s("a\\\\")]),
            (
                r#"x: "a\\\nb\\""#,
                vec![s("a"), Inline::LineBreak, s("b\\")],
            ),
            (
                r#"x: "a\n\nb\\""#,
                vec![s("a"), Inline::LineBreak, s("b\\")],
            ),
            (r#"x: "\\""#, vec![s("\\")]),
            (r#"x: "> a\\""#, vec![s("a"), Inline::LineBreak]),
            // I-CLI-55: last line without final newline does not form a heading,
            // list item, horizontal rule, line block, or setext heading.
            (
                r#"x: "x\n\n# h""#,
                vec![s("x"), Inline::LineBreak, s("#"), Inline::Space, s("h")],
            ),
            (
                r#"x: "x\n# h""#,
                vec![s("x"), Inline::SoftBreak, s("#"), Inline::Space, s("h")],
            ),
            (
                r#"x: "x\n\n- a""#,
                vec![s("x"), Inline::LineBreak, s("-"), Inline::Space, s("a")],
            ),
            (
                r#"x: "- a\n- b""#,
                vec![s("a"), Inline::LineBreak, s("-"), Inline::Space, s("b")],
            ),
            (
                r#"x: "x\n\n---""#,
                vec![s("x"), Inline::LineBreak, s("\u{2014}")],
            ),
            (
                r#"x: "x\n\n| a""#,
                vec![s("x"), Inline::LineBreak, s("|"), Inline::Space, s("a")],
            ),
            (
                r#"x: "| a\n| b""#,
                vec![s("a"), Inline::LineBreak, s("|"), Inline::Space, s("b")],
            ),
            (r#"x: "h\n===""#, vec![s("h"), Inline::SoftBreak, s("===")]),
            (
                r#"x: "x\n\n> # h""#,
                vec![s("x"), Inline::LineBreak, s("h")],
            ),
        ] {
            let input = format!("---\n{yaml_line}\n---\n");
            let doc = read_with(&input, "markdown");
            assert_eq!(
                doc.meta.get("x"),
                Some(&MetaValue::MetaInlines(expected)),
                "input: {yaml_line}"
            );
        }

        // With a final newline, MetaBlocks keeps escaped line breaks and headings.
        let doc_nl = read_with("---\nx: \"a\\\\\\n\"\n---\n", "markdown");
        assert_eq!(
            doc_nl.meta.get("x"),
            Some(&MetaValue::MetaBlocks(vec![Block::Para(vec![
                s("a"),
                Inline::LineBreak
            ])]))
        );
        let doc_h_nl = read_with("---\nx: \"x\\n\\n# h\\n\"\n---\n", "markdown");
        assert!(matches!(
            doc_h_nl.meta.get("x"),
            Some(MetaValue::MetaBlocks(blocks))
                if matches!(blocks.as_slice(), [Block::Para(_), Block::Header(_)])
        ));

        // --strip-comments strips HTML comments in YAML metadata strings too.
        let mut options = ReaderOptions::default();
        options.extensions = default_extensions("markdown");
        options.strip_comments = true;
        let doc_strip = read_markdown(
            "---\nx: \"a<!--b-->c\"\n---\n",
            "",
            &options,
            &mut Context::pure(),
        )
        .unwrap_or_default();
        assert_eq!(
            doc_strip.meta.get("x"),
            Some(&MetaValue::MetaInlines(vec![s("ac")]))
        );
    }

    #[test]
    fn same_line_token_check_preserves_multiline_code_span_with_unbalanced_paren() {
        use weavon_ast::{Block, Inline};
        use weavon_core::FormatSpec;

        let mut options = ReaderOptions::default();
        options.extensions = FormatSpec::parse("markdown-blank_before_header")
            .extensions()
            .expect("format");
        for input in [
            "x ](url \"(`\")\n# Heading\nend`\n",
            "x ](url( \"`\")\n# Heading\nend`\n",
        ] {
            let doc = read_markdown(input, "", &options, &mut Context::pure()).expect("parse");
            assert_eq!(
                doc.blocks.len(),
                1,
                "expected single paragraph for {input:?}, got {:?}",
                doc.blocks
            );
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                panic!("expected single Para for {input:?}, got {:?}", doc.blocks);
            };
            assert!(
                inlines
                    .iter()
                    .any(|inl| matches!(inl, Inline::Code(b) if b.1.contains("# Heading"))),
                "expected code span containing `# Heading` for {input:?}, got {inlines:?}"
            );
        }
    }

    #[test]
    fn rejected_multiblock_footnote_expansion_respects_budget_without_repeated_clones() {
        let mut options = ReaderOptions::default();
        options.extensions = default_extensions("markdown");
        let mut context = Context::pure();
        context.limits.max_output_size = 1_024;
        // Multi-block footnote body stored as NoteBody::Blocks, referenced many times.
        let mut input = "[^big]".repeat(2_000);
        input.push_str("\n\n[^big]: first paragraph\n\n");
        for i in 0..200 {
            input.push_str(&format!("    paragraph {i} with padding text\n\n"));
        }
        assert!(matches!(
            read_markdown(&input, "", &options, &mut context),
            Err(Error::App(_))
        ));
    }

    #[test]
    fn list_inside_blockquote_inside_list_item_matches_pandoc() {
        use weavon_ast::{Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle};
        use weavon_core::CompatMode;

        let mut options = ReaderOptions::default();
        options.extensions = default_extensions("markdown");
        let input = "- a\n\n  > q\n  > - l\n";
        let expected = vec![Block::BulletList(vec![vec![
            Block::Para(vec![Inline::Str("a".into())]),
            Block::BlockQuote(vec![
                Block::Plain(vec![Inline::Str("q".into())]),
                Block::BulletList(vec![vec![Block::Plain(vec![Inline::Str("l".into())])]]),
            ]),
        ]])];
        for mode in [CompatMode::Native, CompatMode::Pandoc3_14] {
            let mut context = Context::pure().with_compat(mode);
            let doc = read_markdown(input, "", &options, &mut context).expect("read");
            assert_eq!(doc.blocks, expected, "mode={mode:?}");
        }

        let mut context = Context::pure();
        let top = read_markdown("> q\n> - l\n", "", &options, &mut context).expect("read");
        assert_eq!(
            top.blocks,
            vec![Block::BlockQuote(vec![Block::Para(vec![
                Inline::Str("q".into()),
                Inline::SoftBreak,
                Inline::Str("-".into()),
                Inline::Space,
                Inline::Str("l".into()),
            ])])]
        );

        let ord1 =
            read_markdown("- a\n\n  > q\n  > 1. l\n", "", &options, &mut context).expect("read");
        assert_eq!(
            ord1.blocks,
            vec![Block::BulletList(vec![vec![
                Block::Para(vec![Inline::Str("a".into())]),
                Block::BlockQuote(vec![
                    Block::Plain(vec![Inline::Str("q".into())]),
                    Block::ordered_list(
                        ListAttributes {
                            start: 1,
                            style: ListNumberStyle::Decimal,
                            delim: ListNumberDelim::Period,
                        },
                        vec![vec![Block::Plain(vec![Inline::Str("l".into())])]],
                    ),
                ]),
            ]])]
        );

        let ord2 =
            read_markdown("- a\n\n  > q\n  > 2. l\n", "", &options, &mut context).expect("read");
        assert_eq!(
            ord2.blocks,
            vec![Block::BulletList(vec![vec![
                Block::Para(vec![Inline::Str("a".into())]),
                Block::BlockQuote(vec![
                    Block::Plain(vec![Inline::Str("q".into())]),
                    Block::Para(vec![
                        Inline::Str("2.".into()),
                        Inline::Space,
                        Inline::Str("l".into()),
                    ]),
                ]),
            ]])]
        );
    }

    #[test]
    fn pipe_table_preserves_pipes_in_tex_math_and_html_tags() {
        use weavon_ast::{Block, Format, Inline, MathType};
        use weavon_core::FormatSpec;

        let read_fmt = |input: &str, fmt: &str| {
            let mut options = ReaderOptions::default();
            options.extensions = FormatSpec::parse(fmt).extensions().expect("format");
            read_markdown(input, "", &options, &mut Context::pure()).expect("read")
        };
        let body_rows = |doc: weavon_ast::Pandoc| -> Vec<Vec<Vec<Inline>>> {
            let [Block::Table(table)] = doc.blocks.as_slice() else {
                panic!("expected single Table, got {:?}", doc.blocks);
            };
            table.bodies[0]
                .body
                .iter()
                .map(|row| {
                    row.cells
                        .iter()
                        .map(|cell| match cell.content.as_slice() {
                            [] => Vec::new(),
                            [Block::Plain(inlines)] => inlines.clone(),
                            other => panic!("unexpected cell content: {other:?}"),
                        })
                        .collect()
                })
                .collect()
        };

        // Repro 1: inline math containing `|`.
        let math_doc = read_fmt(
            "| Expr | Meaning |\n|---|---|\n| $P(A | B)$ | Cond prob |\n| $|x|$ | Abs val |\n",
            "markdown",
        );
        assert_eq!(
            body_rows(math_doc),
            vec![
                vec![
                    vec![Inline::Math(MathType::InlineMath, "P(A | B)".into())],
                    vec![
                        Inline::Str("Cond".into()),
                        Inline::Space,
                        Inline::Str("prob".into())
                    ],
                ],
                vec![
                    vec![Inline::Math(MathType::InlineMath, "|x|".into())],
                    vec![
                        Inline::Str("Abs".into()),
                        Inline::Space,
                        Inline::Str("val".into())
                    ],
                ],
            ]
        );

        // Repro 2: quoted HTML attribute containing `|`.
        let html_doc = read_fmt(
            "| Link | Col2 |\n|---|---|\n| <a href=\"x\" title=\"a|b\">click</a> | ok |\n",
            "markdown",
        );
        assert_eq!(
            body_rows(html_doc),
            vec![vec![
                vec![
                    Inline::raw_inline(Format::new("html"), "<a href=\"x\" title=\"a|b\">".into()),
                    Inline::Str("click".into()),
                    Inline::raw_inline(Format::new("html"), "</a>".into()),
                ],
                vec![Inline::Str("ok".into())],
            ]]
        );

        // Unmatched `{` in an earlier cell must not suppress valid braced math later on the row.
        let unclosed_brace_doc = read_fmt(
            "| A | B | C |\n|---|---|---|\n| ${oops | $x{a|b}$ | good |\n",
            "markdown",
        );
        assert_eq!(
            body_rows(unclosed_brace_doc),
            vec![vec![
                vec![Inline::Str("${oops".into())],
                vec![Inline::Math(MathType::InlineMath, "x{a|b}".into())],
                vec![Inline::Str("good".into())],
            ]]
        );

        // TeX `%` comments out the rest of a single-line braced group, while `%` in an
        // earlier plain cell does not affect valid braced math in a later cell.
        let comment_in_brace = read_fmt(
            "| A | B | C |\n|---|---|---|\n| ${oops | $x{a%|b}$ | good |\n| 50% | $x{a|b}$ | good |\n",
            "markdown",
        );
        assert_eq!(
            body_rows(comment_in_brace),
            vec![
                vec![
                    vec![Inline::Str("${oops".into())],
                    vec![Inline::Str("$x{a%".into())],
                    vec![Inline::Str("b}$".into())],
                ],
                vec![
                    vec![Inline::Str("50%".into())],
                    vec![Inline::Math(MathType::InlineMath, "x{a|b}".into())],
                    vec![Inline::Str("good".into())],
                ],
            ]
        );

        // Currency / unclosed `$` must still split at `|`, while closed spans stay intact.
        let edge_doc = read_fmt(
            concat!(
                "| A | B |\n",
                "|---|---|\n",
                "| $5 | $10 |\n",
                "| $a$ | $b$ |\n",
                "| $a | $b$ |\n",
                "| $$a | b$$ | ok |\n",
                "| $$a | b$ | ok |\n",
                "| $a \\$ | b$ | ok |\n",
                "| $a \\text{$} | b$ | ok |\n",
                "| <!-- a | b --> | ok |\n",
                "| <a title='a|b'>hi</a> | ok |\n",
                "| <a title=\"unclosed| ok |\n",
            ),
            "markdown",
        );
        assert_eq!(
            body_rows(edge_doc),
            vec![
                vec![
                    vec![Inline::Str("$5".into())],
                    vec![Inline::Str("$10".into())]
                ],
                vec![
                    vec![Inline::Math(MathType::InlineMath, "a".into())],
                    vec![Inline::Math(MathType::InlineMath, "b".into())],
                ],
                vec![
                    vec![Inline::Str("$a".into())],
                    vec![Inline::Math(MathType::InlineMath, "b".into())],
                ],
                vec![
                    vec![Inline::Math(MathType::DisplayMath, "a | b".into())],
                    vec![Inline::Str("ok".into())],
                ],
                vec![
                    vec![
                        Inline::Str("$".into()),
                        Inline::Math(MathType::InlineMath, "a | b".into()),
                    ],
                    vec![Inline::Str("ok".into())],
                ],
                vec![
                    vec![Inline::Math(MathType::InlineMath, "a \\$ | b".into())],
                    vec![Inline::Str("ok".into())],
                ],
                vec![
                    vec![Inline::Math(MathType::InlineMath, "a \\text{$} | b".into())],
                    vec![Inline::Str("ok".into())],
                ],
                vec![
                    vec![Inline::raw_inline(
                        Format::new("html"),
                        "<!-- a | b -->".into(),
                    )],
                    vec![Inline::Str("ok".into())],
                ],
                vec![
                    vec![
                        Inline::raw_inline(Format::new("html"), "<a title='a|b'>".into()),
                        Inline::Str("hi".into()),
                        Inline::raw_inline(Format::new("html"), "</a>".into()),
                    ],
                    vec![Inline::Str("ok".into())],
                ],
                vec![
                    vec![
                        Inline::Str("<a".into()),
                        Inline::Space,
                        Inline::Str("title=\u{201c}unclosed".into()),
                    ],
                    vec![Inline::Str("ok".into())],
                ],
            ]
        );

        // Extension gates: disabling tex_math_dollars or raw_html restores pipe splitting.
        let no_math = read_fmt(
            "| A | B |\n|---|---|\n| $a | b$ | ok |\n",
            "markdown-tex_math_dollars",
        );
        assert_eq!(
            body_rows(no_math),
            vec![vec![
                vec![Inline::Str("$a".into())],
                vec![Inline::Str("b$".into())],
            ]]
        );
        let no_html = read_fmt(
            "| A | B |\n|---|---|\n| <a title=\"a|b\">x</a> | ok |\n",
            "markdown-raw_html",
        );
        assert_eq!(
            body_rows(no_html),
            vec![vec![
                vec![
                    Inline::Str("<a".into()),
                    Inline::Space,
                    Inline::Str("title=\u{201c}a".into()),
                ],
                vec![Inline::Str("b\u{201d}>x</a>".into())],
            ]]
        );

        // Backslash TeX math delimiters when enabled.
        let bs_single = read_fmt(
            "| A | B |\n|---|---|\n| \\(a | b\\) | ok |\n",
            "markdown+tex_math_single_backslash",
        );
        assert_eq!(
            body_rows(bs_single),
            vec![vec![
                vec![Inline::Math(MathType::InlineMath, "a | b".into())],
                vec![Inline::Str("ok".into())],
            ]]
        );
        let bs_double = read_fmt(
            "| A | B |\n|---|---|\n| \\\\(a | b\\\\) | ok |\n",
            "markdown+tex_math_double_backslash",
        );
        assert_eq!(
            body_rows(bs_double),
            vec![vec![
                vec![Inline::Math(MathType::InlineMath, "a | b".into())],
                vec![Inline::Str("ok".into())],
            ]]
        );
    }

    #[test]
    fn smart_single_quotes_inside_emphasis_and_strong() {
        use weavon_ast::{Block, Inline, QuoteType};

        let parse_inlines = |input: &str| -> Vec<Inline> {
            let mut options = ReaderOptions::default();
            options.extensions = default_extensions("markdown");
            let doc = read_markdown(input, "", &options, &mut Context::pure()).expect("read");
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                panic!("expected single Para for {input:?}, got {:?}", doc.blocks);
            };
            inlines.clone()
        };
        let s = |t: &str| Inline::Str(t.into());
        let sq = |t: &str| Inline::Quoted(QuoteType::SingleQuote, vec![s(t)]);

        assert_eq!(
            parse_inlines("*'hello'* and **'world'** and *word*'s\n"),
            vec![
                Inline::Emph(vec![sq("hello")]),
                Inline::Space,
                s("and"),
                Inline::Space,
                Inline::Strong(vec![sq("world")]),
                Inline::Space,
                s("and"),
                Inline::Space,
                Inline::Emph(vec![s("word")]),
                s("\u{2019}s"),
            ]
        );
        assert_eq!(
            parse_inlines("_'hello'_ and __'world'__\n"),
            vec![
                Inline::Emph(vec![sq("hello")]),
                Inline::Space,
                s("and"),
                Inline::Space,
                Inline::Strong(vec![sq("world")]),
            ]
        );
        assert_eq!(
            parse_inlines("***'hello'***\n"),
            vec![Inline::Strong(vec![Inline::Emph(vec![sq("hello")])])]
        );
        // Possessive / apostrophe right after a closed emphasis delimiter stays U+2019
        // even when a later single quote exists on the same line.
        for (input, expected) in [
            (
                "*word*'s 'other'\n",
                vec![
                    Inline::Emph(vec![s("word")]),
                    s("\u{2019}s"),
                    Inline::Space,
                    sq("other"),
                ],
            ),
            (
                "**word**'s 'other'\n",
                vec![
                    Inline::Strong(vec![s("word")]),
                    s("\u{2019}s"),
                    Inline::Space,
                    sq("other"),
                ],
            ),
            (
                "_word_'s 'other'\n",
                vec![
                    Inline::Emph(vec![s("word")]),
                    s("\u{2019}s"),
                    Inline::Space,
                    sq("other"),
                ],
            ),
            (
                "__word__'s 'other'\n",
                vec![
                    Inline::Strong(vec![s("word")]),
                    s("\u{2019}s"),
                    Inline::Space,
                    sq("other"),
                ],
            ),
            (
                "*'hello'*'s\n",
                vec![Inline::Emph(vec![sq("hello")]), s("\u{2019}s")],
            ),
            (
                "a*'hello'*\n",
                vec![s("a"), Inline::Emph(vec![sq("hello")])],
            ),
        ] {
            assert_eq!(parse_inlines(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn adjacent_formatting_inlines_merge_like_pandoc() {
        use weavon_ast::{Block, Inline};

        let parse_inlines = |input: &str, strip_comments: bool| -> Vec<Inline> {
            let mut options = ReaderOptions::default();
            options.extensions = default_extensions("markdown");
            options.strip_comments = strip_comments;
            let doc = read_markdown(input, "", &options, &mut Context::pure()).expect("read");
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                panic!("expected single Para for {input:?}, got {:?}", doc.blocks);
            };
            inlines.clone()
        };
        let s = |t: &str| Inline::Str(t.into());

        for (input, expected) in [
            ("**a****b**\n", vec![Inline::Strong(vec![s("a"), s("b")])]),
            (
                "**a****b****c**\n",
                vec![Inline::Strong(vec![s("a"), s("b"), s("c")])],
            ),
            ("__a__**b**\n", vec![Inline::Strong(vec![s("a"), s("b")])]),
            ("_a_*b*\n", vec![Inline::Emph(vec![s("a"), s("b")])]),
            ("*a**b*\n", vec![s("*a**b*")]),
            (
                "~~a~~~~b~~\n",
                vec![Inline::Strikeout(vec![s("a"), s("b")])],
            ),
            ("^a^^b^\n", vec![Inline::Superscript(vec![s("a"), s("b")])]),
            ("~a~~b~\n", vec![Inline::Subscript(vec![s("a"), s("b")])]),
            (
                "[a]{.underline}[b]{.underline}\n",
                vec![Inline::Underline(vec![s("a"), s("b")])],
            ),
            (
                "***a******b***\n",
                vec![Inline::Strong(vec![
                    Inline::Emph(vec![s("a")]),
                    Inline::Emph(vec![s("b")]),
                ])],
            ),
            (
                "~~**a****b**~~\n",
                vec![Inline::Strikeout(vec![Inline::Strong(vec![
                    s("a"),
                    s("b"),
                ])])],
            ),
        ] {
            assert_eq!(parse_inlines(input, false), expected, "input: {input:?}");
        }

        assert_eq!(
            parse_inlines("*a*<!-- c -->*b*\n", true),
            vec![Inline::Emph(vec![s("a"), s("b")])]
        );
        assert_eq!(
            parse_inlines("**a**<!-- c -->**b**\n", true),
            vec![Inline::Strong(vec![s("a"), s("b")])]
        );
    }

    #[test]
    fn strikeout_and_subscript_nesting_matches_pandoc() {
        use weavon_ast::{Block, Inline};

        let parse_inlines = |input: &str| -> Vec<Inline> {
            let mut options = ReaderOptions::default();
            options.extensions = default_extensions("markdown");
            let doc = read_markdown(input, "", &options, &mut Context::pure()).expect("read");
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                panic!("expected single Para for {input:?}, got {:?}", doc.blocks);
            };
            inlines.clone()
        };
        let s = |t: &str| Inline::Str(t.into());

        for (input, expected) in [
            (
                "~~a ~~b~~ c~~\n",
                vec![
                    Inline::Subscript(vec![]),
                    s("a"),
                    Inline::Space,
                    Inline::Strikeout(vec![s("b")]),
                    Inline::Space,
                    s("c"),
                    Inline::Subscript(vec![]),
                ],
            ),
            (
                "~~a ~b~ c~~\n",
                vec![Inline::Strikeout(vec![
                    s("a"),
                    Inline::Space,
                    Inline::Subscript(vec![s("b")]),
                    Inline::Space,
                    s("c"),
                ])],
            ),
            (
                "~~a~b~c~~\n",
                vec![Inline::Strikeout(vec![
                    s("a"),
                    Inline::Subscript(vec![s("b")]),
                    s("c"),
                ])],
            ),
            (
                "~~a ~~\n",
                vec![
                    Inline::Subscript(vec![]),
                    s("a"),
                    Inline::Space,
                    Inline::Subscript(vec![]),
                ],
            ),
            ("~~a\n~~\n", vec![Inline::Strikeout(vec![s("a")])]),
            (
                "~~a *~~b~~* c~~\n",
                vec![Inline::Strikeout(vec![
                    s("a"),
                    Inline::Space,
                    Inline::Emph(vec![Inline::Strikeout(vec![s("b")])]),
                    Inline::Space,
                    s("c"),
                ])],
            ),
            ("~~~~\n", vec![Inline::Subscript(vec![])]),
            (
                "~~x~y~~~\n",
                vec![Inline::Strikeout(vec![
                    s("x"),
                    Inline::Subscript(vec![s("y")]),
                ])],
            ),
            (
                "~~x~y~~~~\n",
                vec![
                    Inline::Strikeout(vec![s("x"), Inline::Subscript(vec![s("y")])]),
                    s("~"),
                ],
            ),
            (
                "~~x~~~a~~~y~~\n",
                vec![
                    Inline::Strikeout(vec![s("x")]),
                    Inline::Subscript(vec![s("a")]),
                    Inline::Strikeout(vec![s("y")]),
                ],
            ),
            (
                "~a~~~y~~\n",
                vec![
                    Inline::Subscript(vec![s("a")]),
                    Inline::Strikeout(vec![s("y")]),
                ],
            ),
            ("~y~~~\n", vec![Inline::Subscript(vec![s("y")])]),
            ("~~~a~~~\n", vec![Inline::Subscript(vec![s("a")])]),
            (
                "~~~~a~~~~\n",
                vec![
                    Inline::Subscript(vec![]),
                    Inline::Strikeout(vec![s("a")]),
                    Inline::Subscript(vec![]),
                ],
            ),
            (
                "~~x~y~~~~z~~\n",
                vec![
                    Inline::Strikeout(vec![s("x"), Inline::Subscript(vec![s("y")])]),
                    Inline::Subscript(vec![s("z")]),
                    s("~"),
                ],
            ),
        ] {
            assert_eq!(parse_inlines(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn consecutive_abbreviations_join_entire_chain() {
        use weavon_ast::{Block, Inline};

        let parse_inlines = |input: &str| -> Vec<Inline> {
            let doc = read_with(input, "markdown");
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                panic!("expected single Para for {input:?}, got {:?}", doc.blocks);
            };
            inlines.clone()
        };
        let s = |t: &str| Inline::Str(t.into());

        assert_eq!(
            parse_inlines("Smith vs. Mr. Jones, e.g. this."),
            vec![
                s("Smith"),
                Inline::Space,
                s("vs.\u{a0}Mr.\u{a0}Jones,"),
                Inline::Space,
                s("e.g.\u{a0}this."),
            ]
        );
        assert_eq!(
            parse_inlines("vs. Mr. Dr. Jones"),
            vec![s("vs.\u{a0}Mr.\u{a0}Dr.\u{a0}Jones")]
        );
        assert_eq!(
            parse_inlines("e.g. i.e. Mr. Mrs. Smith"),
            vec![s("e.g.\u{a0}i.e.\u{a0}Mr.\u{a0}Mrs.\u{a0}Smith")]
        );
        assert_eq!(
            parse_inlines("vs. Mr. Dr. Mrs. Ms. Prof. Smith"),
            vec![s(
                "vs.\u{a0}Mr.\u{a0}Dr.\u{a0}Mrs.\u{a0}Ms.\u{a0}Prof.\u{a0}Smith"
            )]
        );
        assert_eq!(
            parse_inlines("Hello Mr. Dr."),
            vec![s("Hello"), Inline::Space, s("Mr.\u{a0}Dr.")]
        );
        assert_eq!(
            parse_inlines("vs. Mr. *Jones*"),
            vec![s("vs.\u{a0}Mr.\u{a0}"), Inline::Emph(vec![s("Jones")])]
        );
        assert_eq!(
            parse_inlines("*vs. Mr. Jones*"),
            vec![Inline::Emph(vec![s("vs.\u{a0}Mr.\u{a0}Jones")])]
        );
        assert_eq!(
            parse_inlines("vs. Mr.\nDr. Jones"),
            vec![s("vs.\u{a0}Mr."), Inline::SoftBreak, s("Dr.\u{a0}Jones")]
        );
        assert_eq!(
            parse_inlines("vs\\. Mr. Jones"),
            vec![s("vs."), Inline::Space, s("Mr.\u{a0}Jones")]
        );
        assert_eq!(
            parse_inlines("vs. Mr\\. Jones"),
            vec![s("vs.\u{a0}Mr."), Inline::Space, s("Jones")]
        );
        assert!(matches!(
            parse_inlines("vs. Mr. [@k]").as_slice(),
            [Inline::Str(a), Inline::Space, Inline::Cite(..)] if a == "vs.\u{a0}Mr."
        ));
        assert!(matches!(
            parse_inlines("vs. Mr. [^1]\n\n[^1]: note").as_slice(),
            [Inline::Str(a), Inline::Space, Inline::Note(_)] if a == "vs.\u{a0}Mr."
        ));
    }

    #[test]
    fn smart_quotes_after_period_and_abbreviations() {
        use weavon_ast::{Block, Inline, QuoteType};

        let parse_inlines = |input: &str| -> Vec<Inline> {
            let doc = read_with(input, "markdown");
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                panic!("expected single Para for {input:?}, got {:?}", doc.blocks);
            };
            inlines.clone()
        };
        let s = |t: &str| Inline::Str(t.into());
        let sq = |t: &str| Inline::Quoted(QuoteType::SingleQuote, vec![s(t)]);
        let dq = |t: &str| Inline::Quoted(QuoteType::DoubleQuote, vec![s(t)]);

        for (input, expected) in [
            ("C.E.O.'s", vec![s("C.E.O.\u{2019}s")]),
            ("Ph.D.'s", vec![s("Ph.D.\u{2019}s")]),
            ("U.S.'s", vec![s("U.S.\u{2019}s")]),
            ("'a'", vec![sq("a")]),
            (".'a'", vec![s(".\u{2019}a\u{2019}")]),
            ("foo.'s", vec![s("foo.\u{2019}s")]),
            ("bar.'", vec![s("bar.\u{2019}")]),
            (
                "C.E.O.'s 'quoted'",
                vec![s("C.E.O.\u{2019}s"), Inline::Space, sq("quoted")],
            ),
            (
                "C.E.O.'s 'quoted' and Ph.D.'s 'paper'",
                vec![
                    s("C.E.O.\u{2019}s"),
                    Inline::Space,
                    sq("quoted"),
                    Inline::Space,
                    s("and"),
                    Inline::Space,
                    s("Ph.D.\u{2019}s"),
                    Inline::Space,
                    sq("paper"),
                ],
            ),
            (
                "foo.'s 'bar'",
                vec![s("foo.\u{2019}s"), Inline::Space, sq("bar")],
            ),
            ("a..'b'", vec![s("a..\u{2019}b\u{2019}")]),
            ("a...'b'", vec![s("a\u{2026}"), sq("b")]),
            ("a....'b'", vec![s("a\u{2026}.\u{2019}b\u{2019}")]),
            ("a\\.'b'", vec![s("a."), sq("b")]),
            ("a\\\\.'b'", vec![s("a\\.\u{2019}b\u{2019}")]),
            ("a\\...'b'", vec![s("a...\u{2019}b\u{2019}")]),
            ("a,'b'", vec![s("a,"), sq("b")]),
            (
                "C.E.O.\"hello\" \"world\"",
                vec![s("C.E.O.\u{201d}hello\u{201d}"), Inline::Space, dq("world")],
            ),
            ("a...\"b\"", vec![s("a\u{2026}"), dq("b")]),
            ("a\\.\"b\"", vec![s("a."), dq("b")]),
            (
                "*a*\"b\"",
                vec![Inline::Emph(vec![s("a")]), s("\u{201d}b\u{201d}")],
            ),
        ] {
            assert_eq!(parse_inlines(input), expected, "input: {input:?}");
        }
    }

    #[test]
    fn trailing_hard_line_break_in_list_items_and_blocks() {
        use weavon_ast::{Attr, Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle};

        let s = |t: &str| Inline::Str(t.into());
        let plain = |xs: Vec<Inline>| Block::Plain(xs);
        let para = |xs: Vec<Inline>| Block::Para(xs);
        let ul = |items: Vec<Vec<Block>>| Block::BulletList(items);
        let ol = |items: Vec<Vec<Block>>| {
            Block::ordered_list(
                ListAttributes {
                    start: 1,
                    style: ListNumberStyle::Decimal,
                    delim: ListNumberDelim::Period,
                },
                items,
            )
        };

        for (input, expected) in [
            (
                "- foo\\",
                vec![ul(vec![vec![plain(vec![s("foo"), Inline::LineBreak])]])],
            ),
            (
                "- foo\\\n",
                vec![ul(vec![vec![plain(vec![s("foo"), Inline::LineBreak])]])],
            ),
            (
                "- foo\\\n- bar",
                vec![ul(vec![
                    vec![plain(vec![s("foo"), Inline::LineBreak])],
                    vec![plain(vec![s("bar")])],
                ])],
            ),
            (
                "- foo\\\n  bar",
                vec![ul(vec![vec![plain(vec![
                    s("foo"),
                    Inline::LineBreak,
                    s("bar"),
                ])]])],
            ),
            (
                "- foo\\\n  - bar",
                vec![ul(vec![vec![
                    plain(vec![s("foo"), Inline::LineBreak]),
                    ul(vec![vec![plain(vec![s("bar")])]]),
                ]])],
            ),
            (
                "1. a\\\n2. b",
                vec![ol(vec![
                    vec![plain(vec![s("a"), Inline::LineBreak])],
                    vec![plain(vec![s("b")])],
                ])],
            ),
            ("- foo  ", vec![ul(vec![vec![plain(vec![s("foo")])]])]),
            ("- foo  \n", vec![ul(vec![vec![plain(vec![s("foo")])]])]),
            (
                "- foo  \n- bar",
                vec![ul(vec![
                    vec![plain(vec![s("foo"), Inline::LineBreak])],
                    vec![plain(vec![s("bar")])],
                ])],
            ),
            (
                "- foo  \n- bar  \n- baz",
                vec![ul(vec![
                    vec![plain(vec![s("foo"), Inline::LineBreak])],
                    vec![plain(vec![s("bar"), Inline::LineBreak])],
                    vec![plain(vec![s("baz")])],
                ])],
            ),
            (
                "- foo  \n  bar",
                vec![ul(vec![vec![plain(vec![
                    s("foo"),
                    Inline::LineBreak,
                    s("bar"),
                ])]])],
            ),
            (
                "- foo  \n  - bar",
                vec![ul(vec![vec![
                    plain(vec![s("foo")]),
                    ul(vec![vec![plain(vec![s("bar")])]]),
                ]])],
            ),
            (
                "- foo  \n\n- bar",
                vec![ul(vec![
                    vec![para(vec![s("foo")])],
                    vec![para(vec![s("bar")])],
                ])],
            ),
            (
                "1. a  \n2. b",
                vec![ol(vec![
                    vec![plain(vec![s("a"), Inline::LineBreak])],
                    vec![plain(vec![s("b")])],
                ])],
            ),
            (
                "- a\n  b  \n- c",
                vec![ul(vec![
                    vec![plain(vec![
                        s("a"),
                        Inline::SoftBreak,
                        s("b"),
                        Inline::LineBreak,
                    ])],
                    vec![plain(vec![s("c")])],
                ])],
            ),
            (
                "- a\n  - b  \n- c",
                vec![ul(vec![
                    vec![
                        plain(vec![s("a")]),
                        ul(vec![vec![plain(vec![s("b"), Inline::LineBreak])]]),
                    ],
                    vec![plain(vec![s("c")])],
                ])],
            ),
            (
                "- foo\\  \n- bar",
                vec![ul(vec![
                    vec![plain(vec![s("foo\u{a0}")])],
                    vec![plain(vec![s("bar")])],
                ])],
            ),
            (
                "- foo\\   \n- bar",
                vec![ul(vec![
                    vec![plain(vec![s("foo\u{a0}"), Inline::LineBreak])],
                    vec![plain(vec![s("bar")])],
                ])],
            ),
            (
                "- [ ] foo  \n- [x] bar",
                vec![ul(vec![
                    vec![plain(vec![
                        s("\u{2610}"),
                        Inline::Space,
                        s("foo"),
                        Inline::LineBreak,
                    ])],
                    vec![plain(vec![s("\u{2612}"), Inline::Space, s("bar")])],
                ])],
            ),
            (
                "<div>\n- foo  \n</div>",
                vec![Block::div(
                    Attr::default(),
                    vec![ul(vec![vec![plain(vec![s("foo"), Inline::LineBreak])]])],
                )],
            ),
            (
                "::: d\n- foo  \n:::",
                vec![Block::div(
                    Attr::new("", vec!["d".into()], vec![]),
                    vec![ul(vec![vec![plain(vec![s("foo"), Inline::LineBreak])]])],
                )],
            ),
            (
                "::: d\n- foo  \n\n:::",
                vec![Block::div(
                    Attr::new("", vec!["d".into()], vec![]),
                    vec![ul(vec![vec![plain(vec![s("foo")])]])],
                )],
            ),
            (
                "Term\n: foo  \n: bar",
                vec![Block::DefinitionList(vec![(
                    vec![s("Term")],
                    vec![
                        vec![plain(vec![s("foo"), Inline::LineBreak])],
                        vec![plain(vec![s("bar")])],
                    ],
                )])],
            ),
            (
                "Term\n: foo  ",
                vec![Block::DefinitionList(vec![(
                    vec![s("Term")],
                    vec![vec![plain(vec![s("foo")])]],
                )])],
            ),
            (
                "foo  \n<div>bar</div>",
                vec![
                    plain(vec![s("foo"), Inline::LineBreak]),
                    Block::div(Attr::default(), vec![plain(vec![s("bar")])]),
                ],
            ),
            (
                "- - foo  ",
                vec![ul(vec![vec![ul(vec![vec![plain(vec![s("foo")])]])]])],
            ),
            (
                "<div>\n- - foo  \n</div>",
                vec![Block::div(
                    Attr::default(),
                    vec![ul(vec![vec![ul(vec![vec![plain(vec![
                        s("foo"),
                        Inline::LineBreak,
                    ])]])]])],
                )],
            ),
        ] {
            let doc = read_with(input, "markdown");
            assert_eq!(doc.blocks, expected, "input: {input:?}");
        }
    }

    #[test]
    fn custom_html_tags_and_docbook_block_tags_match_pandoc() {
        use weavon_ast::{Block, Format, Inline};

        let s = |t: &str| Inline::Str(t.into());
        let raw_i = |t: &str| Inline::raw_inline(Format::new("html"), t.into());
        let raw_b = |t: &str| Block::raw_block(Format::new("html"), t.into());

        for (format, input, expected) in [
            (
                "markdown",
                "<examples>\nfoo\n</examples>",
                vec![Block::Para(vec![
                    raw_i("<examples>"),
                    Inline::SoftBreak,
                    s("foo"),
                    Inline::SoftBreak,
                    raw_i("</examples>"),
                ])],
            ),
            (
                "markdown",
                "<examples>foo</examples>",
                vec![Block::Para(vec![
                    raw_i("<examples>"),
                    s("foo"),
                    raw_i("</examples>"),
                ])],
            ),
            (
                "markdown",
                "<custom-tag>\nbar\n</custom-tag>",
                vec![Block::Para(vec![
                    raw_i("<custom-tag>"),
                    Inline::SoftBreak,
                    s("bar"),
                    Inline::SoftBreak,
                    raw_i("</custom-tag>"),
                ])],
            ),
            (
                "markdown",
                "<note>\nhello\n</note>",
                vec![
                    raw_b("<note>"),
                    Block::Plain(vec![s("hello")]),
                    raw_b("</note>"),
                ],
            ),
            (
                "markdown",
                "<example>\n*foo*\n</example>",
                vec![
                    raw_b("<example>"),
                    Block::Plain(vec![Inline::Emph(vec![s("foo")])]),
                    raw_b("</example>"),
                ],
            ),
            (
                "markdown",
                "<warning>\nwatch out\n</warning>",
                vec![
                    raw_b("<warning>"),
                    Block::Plain(vec![s("watch"), Inline::Space, s("out")]),
                    raw_b("</warning>"),
                ],
            ),
            (
                "markdown",
                "<examples>\n<example>\nfoo\n</example>\n</examples>",
                vec![
                    Block::Plain(vec![raw_i("<examples>")]),
                    raw_b("<example>"),
                    Block::Plain(vec![s("foo")]),
                    raw_b("</example>"),
                    Block::Para(vec![raw_i("</examples>")]),
                ],
            ),
            (
                "markdown",
                "<informalequation>\nx\n</informalequation>",
                vec![
                    raw_b("<informalequation>"),
                    Block::Plain(vec![s("x")]),
                    raw_b("</informalequation>"),
                ],
            ),
            (
                "markdown_strict",
                "<note>\nhello\n</note>",
                vec![raw_b("<note>\nhello\n</note>")],
            ),
        ] {
            let doc = read_with(input, format);
            assert_eq!(doc.blocks, expected, "format={format} input={input:?}");
        }
    }
}
