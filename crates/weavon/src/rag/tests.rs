use weavon_ast::{Format, MetaValue, Row};
use weavon_core::{CompatMode, ReaderOptions, default_extensions};

use super::*;

fn read(text: &str) -> Pandoc {
    let mut context = Context::pure();
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    weavon_markdown::read_markdown(text, "", &options, &mut context).unwrap()
}

fn native() -> Context {
    Context::pure().with_compat(CompatMode::Native)
}

fn words(count: usize, word: &str) -> String {
    vec![word; count].join(" ")
}

#[test]
fn urls_resolve_against_a_base() {
    let base = "https://example.com/docs/guide/page.html?x=1#top";
    let cases = [
        ("img/a.png", "https://example.com/docs/guide/img/a.png"),
        ("/abs/path", "https://example.com/abs/path"),
        ("../up.html#part", "https://example.com/docs/up.html#part"),
        ("./sub/", "https://example.com/docs/guide/sub/"),
        (".", "https://example.com/docs/guide/"),
        ("..", "https://example.com/docs/"),
        ("a//b", "https://example.com/docs/guide/a//b"),
        ("?q=2", "https://example.com/docs/guide/page.html?q=2"),
        ("//cdn.example.org/x.js", "https://cdn.example.org/x.js"),
        ("#fragment", "#fragment"),
        ("mailto:a@example.com", "mailto:a@example.com"),
        ("https://other.org/", "https://other.org/"),
        ("data:image/png;base64,AA", "data:image/png;base64,AA"),
        ("", ""),
    ];
    for (reference, expected) in cases {
        assert_eq!(resolve_url(base, reference), expected, "{reference}");
    }
    assert_eq!(
        resolve_url("https://example.com", "a.png"),
        "https://example.com/a.png"
    );
    assert_eq!(resolve_url("site/docs/", "a.png"), "site/docs/a.png");
    assert_eq!(
        resolve_url("https://example.com/docs/?old", "?new"),
        "https://example.com/docs/?new"
    );
}

#[test]
fn drive_letter_references_resolve_against_the_base_directory() {
    let base = "https://example.com/docs/page.html";
    for reference in ["C:/x", r"d:\x", "C:x"] {
        assert_eq!(
            resolve_url(base, reference),
            format!("https://example.com/docs/{reference}")
        );
    }
}

#[test]
fn the_cleaner_removes_noise_and_keeps_meaning() {
    let mut doc = read(
        "# Title {#top .big}\n\n\
::: wrapper\n\
Text with [a [span]{.x} link](rel/page.html){.btn} and `code`{.rust}.\n\n\
<!-- tracking pixel -->\n\n\
[![Logo](img/logo.png)](img/logo.png)\n\
:::\n\n\
``` {.python .numberLines startFrom=\"3\"}\nprint(1)\n```\n\n\
::: {.callout kind=\"tip\" title=\"Hint\"}\nKeep me.\n:::\n",
    );
    doc.blocks
        .push(Block::raw_block(Format::new("html"), "<script/>".into()));
    clean_ast_for_llm(&mut doc, Some("https://example.com/docs/"));
    assert_eq!(
        doc.blocks[0],
        Block::header(1, Attr::default(), vec![Inline::Str("Title".into())])
    );
    let Block::Para(inlines) = &doc.blocks[1] else {
        panic!("{:?}", doc.blocks[1]);
    };
    assert!(inlines.iter().any(|inline| matches!(
        inline,
        Inline::Link(b)
            if b.0.is_empty()
                && stringify(&b.1) == "a span link"
                && b.2.url == "https://example.com/docs/rel/page.html"
    )));
    assert!(inlines.contains(&Inline::code(Attr::default(), "code".into())));
    assert!(
        !inlines
            .iter()
            .any(|inline| matches!(inline, Inline::Span(..)))
    );
    let Block::Para(image) = &doc.blocks[2] else {
        panic!("{:?}", doc.blocks[2]);
    };
    assert!(matches!(
        image.as_slice(),
        [Inline::Image(b)] if b.2.url == "https://example.com/docs/img/logo.png"
    ));
    assert_eq!(
        doc.blocks[3],
        Block::code_block(
            Attr::new("", vec!["python".into()], vec![]),
            "print(1)".into()
        )
    );
    let callout = Callout::from_block(&doc.blocks[4]).unwrap();
    assert_eq!(callout.title.as_deref(), Some("Hint"));
    assert_eq!(doc.blocks.len(), 5);
}

#[test]
fn the_cleaner_keeps_tracked_changes_and_drops_raw_inlines() {
    let mut doc = Pandoc {
        meta: Meta::default(),
        blocks: vec![Block::Para(vec![
            Inline::span(
                Attr::new(
                    "",
                    vec!["insertion".into()],
                    vec![("author".into(), "A".into())],
                ),
                vec![Inline::Str("new".into())],
            ),
            Inline::raw_inline(Format::new("html"), "<br>".into()),
            Inline::span(Attr::default(), vec![]),
        ])],
    };
    clean_ast_for_llm(&mut doc, None);
    let Block::Para(inlines) = &doc.blocks[0] else {
        panic!();
    };
    assert_eq!(inlines.len(), 1);
    assert!(matches!(&inlines[0], Inline::Span(b) if b.0.has_class("insertion")));
}

#[test]
fn token_estimates_are_deterministic() {
    assert_eq!(estimate_tokens(""), 0);
    assert_eq!(estimate_tokens("a"), 2);
    let text = "The quick brown fox jumps over the lazy dog.";
    assert_eq!(estimate_tokens(text), estimate_tokens(text));
    assert!((9..=14).contains(&estimate_tokens(text)));
    assert!(estimate_tokens(&words(300, "word")) > estimate_tokens(&words(100, "word")));
}

#[test]
fn chunks_follow_headings_and_keep_tables_and_code_whole() {
    let mut text = String::from("---\ntitle: Guide\nauthor: [Ann, Bob]\n---\n\n# Intro\n\n");
    for _ in 0..6 {
        text.push_str(&format!("{}.\n\n", words(40, "alpha")));
    }
    text.push_str("## Data\n\n| key | value |\n|-----|-------|\n");
    for n in 0..12 {
        text.push_str(&format!("| k{n} | v{n} |\n"));
    }
    text.push_str("\n```rust\n");
    for n in 0..20 {
        text.push_str(&format!("let x{n} = {n};\n"));
    }
    text.push_str("```\n");
    let doc = read(&text);
    let options = ChunkOptions {
        max_tokens: 160,
        overlap_tokens: 0,
        ..ChunkOptions::default()
    };
    let chunks = chunk_document(&doc, &options, &mut native()).unwrap();
    assert!(chunks.len() >= 4, "{chunks:#?}");
    for (index, chunk) in chunks.iter().enumerate() {
        assert_eq!(chunk.index, index);
        assert_eq!(
            chunk.metadata.get("title").map(String::as_str),
            Some("Guide")
        );
        assert_eq!(
            chunk.metadata.get("author").map(String::as_str),
            Some("Ann; Bob")
        );
        assert_eq!(chunk.token_estimate, estimate_tokens(&chunk.markdown));
        assert_eq!(chunk.char_count, chunk.markdown.chars().count());
        assert!(chunk.block_start < chunk.block_end);
    }
    assert_eq!(chunks[0].heading_path, ["Intro"]);
    assert!(chunks[0].markdown.starts_with("# Intro"));
    let table: Vec<&DocChunk> = chunks
        .iter()
        .filter(|c| c.markdown.contains("| k0"))
        .collect();
    assert_eq!(table.len(), 1);
    assert!(table[0].markdown.contains("| k11"));
    assert_eq!(table[0].heading_path, ["Intro", "Data"]);
    let code: Vec<&DocChunk> = chunks
        .iter()
        .filter(|c| c.markdown.contains("```"))
        .collect();
    assert_eq!(code.len(), 1);
    assert!(code[0].markdown.contains("let x0") && code[0].markdown.contains("let x19"));
}

#[test]
fn a_block_larger_than_the_limit_splits() {
    let mut text = String::from("```\n");
    for n in 0..80 {
        text.push_str(&format!("line number {n} of the code\n"));
    }
    text.push_str("```\n\n");
    text.push_str(&words(300, "beta"));
    text.push('\n');
    let doc = read(&text);
    let options = ChunkOptions {
        max_tokens: 100,
        overlap_tokens: 0,
        ..ChunkOptions::default()
    };
    let chunks = chunk_document(&doc, &options, &mut native()).unwrap();
    assert!(chunks.len() > 4);
    for chunk in &chunks {
        assert!(chunk.token_estimate <= 110, "{}", chunk.token_estimate);
        if chunk.markdown.contains("line number") {
            assert!(chunk.markdown.starts_with("```") && chunk.markdown.ends_with("```"));
        }
    }
}

#[test]
fn a_large_table_splits_between_rows_with_its_header() {
    let mut table = Table::default();
    let cell = |text: &str| weavon_ast::Cell {
        content: vec![Block::Plain(vec![Inline::Str(text.into())])],
        ..weavon_ast::Cell::default()
    };
    table.col_specs = vec![weavon_ast::ColSpec::default(); 2];
    table.head.rows = vec![Row {
        attr: Attr::default(),
        cells: vec![cell("name"), cell("value")],
    }];
    let rows = (0..60)
        .map(|n| Row {
            attr: Attr::default(),
            cells: vec![cell(&format!("item{n}")), cell(&words(3, "data"))],
        })
        .collect();
    table.bodies = vec![weavon_ast::TableBody {
        body: rows,
        ..weavon_ast::TableBody::default()
    }];
    let doc = Pandoc {
        meta: Meta::default(),
        blocks: vec![Block::Table(Box::new(table))],
    };
    let options = ChunkOptions {
        max_tokens: 120,
        overlap_tokens: 0,
        ..ChunkOptions::default()
    };
    let chunks = chunk_document(&doc, &options, &mut native()).unwrap();
    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert!(chunk.markdown.contains("| name"), "{}", chunk.markdown);
    }
    let all: String = chunks.iter().map(|c| c.markdown.as_str()).collect();
    assert!(all.contains("item0") && all.contains("item59"));
}

#[test]
fn overlap_repeats_the_end_of_the_previous_chunk_in_a_section() {
    let mut text = String::from("# One\n\n");
    for n in 0..8 {
        text.push_str(&format!("Paragraph {n} {}.\n\n", words(30, "gamma")));
    }
    text.push_str("# Two\n\nShort.\n");
    let doc = read(&text);
    let options = ChunkOptions {
        max_tokens: 120,
        overlap_tokens: 50,
        ..ChunkOptions::default()
    };
    let chunks = chunk_document(&doc, &options, &mut native()).unwrap();
    let section_one: Vec<&DocChunk> = chunks
        .iter()
        .filter(|c| c.heading_path == ["One"])
        .collect();
    assert!(section_one.len() >= 2);
    for pair in section_one.windows(2) {
        let tail: Vec<&str> = pair[0].markdown.split_whitespace().rev().take(3).collect();
        for word in tail {
            assert!(pair[1].markdown.contains(word), "{word}");
        }
    }
    let two = chunks.last().unwrap();
    assert_eq!(two.heading_path, ["Two"]);
    assert!(!two.markdown.contains("gamma"));
}

#[test]
fn jsonl_is_valid_json_per_line() {
    let chunk = DocChunk {
        index: 0,
        heading_path: vec!["A \"quoted\" heading".into()],
        markdown: "line\n\tTab \\ back \u{1} ctl é".into(),
        token_estimate: 5,
        char_count: 20,
        block_start: 0,
        block_end: 2,
        metadata: BTreeMap::from([("title".to_owned(), "T".to_owned())]),
    };
    let jsonl = chunks_to_jsonl(&[chunk.clone(), DocChunk { index: 1, ..chunk }]);
    let lines: Vec<&str> = jsonl.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0],
        "{\"index\":0,\"heading_path\":[\"A \\\"quoted\\\" heading\"],\"markdown\":\"line\\n\\tTab \\\\ back \\u0001 ctl é\",\"token_estimate\":5,\"char_count\":20,\"block_start\":0,\"block_end\":2,\"metadata\":{\"title\":\"T\"}}"
    );
    for line in lines {
        let value = weavon_ast::json::parse_value(line, 16);
        assert!(value.is_ok(), "{line}");
    }
}

#[test]
fn llms_txt_lists_pages_and_the_full_text_holds_them() {
    let entries = [
        LlmsEntry {
            title: "Getting started".into(),
            url: "https://example.com/start.md".into(),
            description: Some("Install and run".into()),
            markdown: "# Start\n\nRun it.\n".into(),
        },
        LlmsEntry {
            title: "API".into(),
            url: "https://example.com/api.md".into(),
            description: None,
            markdown: "Calls.".into(),
        },
    ];
    let (index, full) = render_llms_txt("Example", Some("A test site"), &entries);
    assert_eq!(
        index,
        "# Example\n\n> A test site\n\n## Pages\n\n\
- [Getting started](https://example.com/start.md): Install and run\n\
- [API](https://example.com/api.md)\n"
    );
    assert!(full.starts_with("# Example\n\n> A test site\n"));
    assert!(full.contains(
        "## Getting started\n\nSource: https://example.com/start.md\n\n# Start\n\nRun it.\n"
    ));
    assert!(full.contains("## API\n\nSource: https://example.com/api.md\n\nCalls.\n"));
}

#[test]
fn metadata_maps_are_left_out() {
    let mut meta = Meta::default();
    meta.insert("title", MetaValue::MetaString("T".into()));
    meta.insert("nested", MetaValue::MetaMap(BTreeMap::new()));
    let doc = Pandoc {
        meta,
        blocks: vec![Block::Para(vec![Inline::Str("x".into())])],
    };
    let chunks = chunk_document(&doc, &ChunkOptions::default(), &mut native()).unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].metadata.len(), 1);
    assert_eq!(chunks[0].heading_path, Vec::<String>::new());
}

#[test]
fn chunking_stops_at_the_output_limit_with_large_metadata() {
    // Each chunk holds a copy of the 200 KB title. With no limit, 5,000
    // chunks need 1 GB.
    let mut meta = Meta::default();
    meta.0.insert(
        "title".into(),
        MetaValue::MetaString("t".repeat(200_000).into()),
    );
    let blocks: Vec<Block> = (0..5_000)
        .map(|index| Block::Para(vec![Inline::Str(format!("w{index}").into())]))
        .collect();
    let options = ChunkOptions {
        max_tokens: 1,
        overlap_tokens: 0,
        ..ChunkOptions::default()
    };
    let mut context = native();
    context.limits.max_output_size = 4 << 20;
    let few = Pandoc {
        meta: meta.clone(),
        blocks: blocks[..5].to_vec(),
    };
    assert_eq!(
        chunk_document(&few, &options, &mut context).unwrap().len(),
        5
    );
    let many = Pandoc { meta, blocks };
    let error = chunk_document(&many, &options, &mut context).unwrap_err();
    assert_eq!(
        error,
        Error::App(format!("The chunks exceed the output limit of {} bytes.", 4 << 20).into())
    );
}
