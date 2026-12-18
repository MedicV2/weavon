use super::*;

fn render(blocks: Vec<Block>, options: &WriterOptions) -> Result<Text> {
    let doc = Pandoc {
        meta: Default::default(),
        blocks,
    };
    write(&doc, options, &mut Context::pure(), Version::Html5)
}

#[test]
fn cancellation_interrupts_an_active_html_writer() {
    let mut context = Context::pure();
    let token = weavon_core::CancelToken::new();
    context.set_cancel_token(Some(token.clone()));
    let options = WriterOptions::default();
    let mut writer = Html::new(&options, Version::Html5, &context, 1);
    writer.inlines(&[Inline::Str("first".into())], 0).unwrap();
    token.cancel();
    let inlines = vec![Inline::Space; 4096];
    assert!(matches!(writer.inlines(&inlines, 0), Err(Error::Cancelled)));
}

#[test]
fn text_presentation_arrows_match_pandoc() {
    let input = "↔ ↕ ↖ ↩ ↪ ™ ℹ © ® ‼ ⁉ ⌚ ▶ ◀ ☀ ☎ ✔ ✳ ❤ ⤴ ⬆ 〰 〽";
    let expected = "↔\u{fe0e} ↕ ↖ ↩\u{fe0e} ↪ ™ ℹ © ® ‼ ⁉ ⌚ ▶ ◀ ☀ ☎ ✔ ✳ ❤ ⤴ ⬆ 〰 〽";
    let blocks = vec![
        Block::Para(vec![Inline::Str("Page ↔ Instagram".into())]),
        Block::Para(vec![Inline::Str(input.into())]),
        Block::Para(vec![Inline::Emph(vec![Inline::Str("↔\u{fe0e}".into())])]),
        Block::Para(vec![Inline::code(Attr::default(), "↔\u{fe0f}".into())]),
    ];
    assert_eq!(
        render(blocks, &WriterOptions::default()).unwrap(),
        format!(
            "<p>Page ↔\u{fe0e} Instagram</p>\n<p>{expected}</p>\n<p><em>↔\u{fe0e}</em></p>\n<p><code>↔\u{fe0e}\u{fe0f}</code></p>"
        )
    );
}

#[test]
fn literate_haskell_blocks_keep_bird_tracks_with_or_without_highlighting() {
    let code = |classes: [&str; 2], text: &str| {
        Block::code_block(
            Attr::new("", classes.map(Text::from).to_vec(), Vec::new()),
            text.into(),
        )
    };
    let source = || vec![code(["haskell", "literate"], "a\n\nb")];
    let tracks = || vec![code(["literatehaskell", "literate"], "> a\n> \n> b\n")];
    let mut options = WriterOptions::default();
    options.extensions.enable(Extension::LiterateHaskell);
    let highlighted = render(source(), &options).unwrap();
    assert_eq!(highlighted, render(tracks(), &options).unwrap());
    assert!(highlighted.contains("sourceCode literatehaskell"));
    options.highlight_style = None;
    assert_eq!(
        render(source(), &options).unwrap(),
        "<pre class=\"haskell literate\"><code>&gt; a\n&gt; \n&gt; b\n</code></pre>"
    );
}

#[test]
fn title_slides_keep_the_final_break() {
    let mut options = WriterOptions::default();
    options.slide_level = Some(2);
    for (level, expected) in [
        (
            1,
            "<section class=\"title-slide slide level1\">\n<h1>A</h1>\n<p>B</p>\n</section>\n",
        ),
        (
            2,
            "<section class=\"slide level2\">\n<h2>A</h2>\n<p>B</p>\n</section>",
        ),
    ] {
        let doc = Pandoc {
            blocks: vec![
                Block::header(level, Attr::default(), vec![Inline::Str("A".into())]),
                Block::Para(vec![Inline::Str("B".into())]),
            ],
            ..Pandoc::default()
        };
        let output = write_with_slides(
            &doc,
            &options,
            &mut Context::pure(),
            Version::Html5,
            Some(SlideFormat::RevealJs),
        )
        .unwrap();
        assert_eq!(output, expected);
    }
}

#[test]
fn dropped_raw_nodes_are_reported_in_order() {
    let raw = |text: &str| Inline::raw_inline(Format::new("tex"), text.into());
    let doc = Pandoc {
        blocks: vec![
            Block::raw_block(Format::new("latex"), "ä\n".into()),
            Block::Plain(vec![raw("x")]),
            Block::BlockQuote(vec![
                Block::Para(vec![raw("y")]),
                Block::Para(vec![Inline::Str("Z".into()), raw("z")]),
            ]),
        ],
        ..Pandoc::default()
    };
    let mut context = Context::pure();
    let output = write(
        &doc,
        &WriterOptions::default(),
        &mut context,
        Version::Html5,
    )
    .unwrap();
    assert_eq!(output, "<blockquote>\n<p>Z</p>\n</blockquote>");
    assert_eq!(
        context.log(),
        [
            LogMessage::BlockNotRendered(r#"RawBlock (Format "latex") "\228\n""#.into()),
            LogMessage::InlineNotRendered(r#"RawInline (Format "tex") "x""#.into()),
            LogMessage::InlineNotRendered(r#"RawInline (Format "tex") "y""#.into()),
            LogMessage::InlineNotRendered(r#"RawInline (Format "tex") "z""#.into()),
        ]
    );
}

#[test]
fn abbreviation_preserves_attributes_and_nests_special_classes() {
    let mut options = WriterOptions::default();
    options.wrap_text = WrapOption::WrapNone;
    let attr = Attr::new(
        "name",
        ["drop", "abbr", "first", "kbd", "last"]
            .map(Text::from)
            .to_vec(),
        vec![("title".into(), "Doctor".into())],
    );
    let span = Inline::span(attr, vec![Inline::Str("Dr.".into())]);
    assert_eq!(
        render(vec![Block::Para(vec![span])], &options).unwrap(),
        r#"<p><abbr id="name" class="last first" title="Doctor"><kbd>Dr.</kbd></abbr></p>"#,
    );
}

#[test]
fn media_links_use_plain_labels_and_keep_size_attributes() {
    let mut options = WriterOptions::default();
    options.wrap_text = WrapOption::WrapNone;
    let video = Inline::image(
        Attr::new("clip", vec![], vec![("width".into(), "24px".into())]),
        vec![Inline::Emph(vec![Inline::Str("Show clip".into())])],
        Target::new("a.MP4?x=1&y=2#t=1", "Clip"),
    );
    let audio = Inline::image(Attr::default(), vec![], Target::new("b.oga", ""));
    assert_eq!(
        render(
            vec![Block::Para(vec![video]), Block::Para(vec![audio])],
            &options
        )
        .unwrap(),
        concat!(
            r#"<p><video src="a.MP4?x=1&amp;y=2#t=1" title="Clip" id="clip" width="24" controls=""><a href="a.MP4?x=1&amp;y=2#t=1">Show clip</a></video></p>"#,
            "\n",
            r#"<p><audio src="b.oga" controls=""><a href="b.oga">Audio</a></audio></p>"#,
        ),
    );
}

/// Replays the oracle matrices of `tools/sections.py`, `tools/classes.py`,
/// `tools/notes.py` and `tools/joint.py`: each case with the oracle
/// output of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
/// The data files are not part of the package (`exclude` in `Cargo.toml`),
/// so the test reads them at run time.
#[test]
fn the_oracle_matrices_replay_with_no_difference() {
    // The batch oracle gives no warnings. The section matrix has no
    // malformed attributes, so a warning there is a difference.
    for (file, at_least, quiet) in [
        ("sections.jsonl", 14_000, true),
        ("classes.jsonl", 4_900, false),
        ("notes.jsonl", 1_000, true),
        ("joint.jsonl", 26_000, false),
        ("math.jsonl", 2_800, false),
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(file);
        let data = std::fs::read_to_string(&path).unwrap();
        let failures = replay(&data, quiet);
        let cases = data.lines().count();
        assert!(cases >= at_least, "{file}: only {cases} cases");
        assert!(
            failures.is_empty(),
            "{file}: {} differences: {failures:#?}",
            failures.len()
        );
    }
}

/// Sets the options of `tools/differential.py` that the first matrices do not use.
fn set_other_options(options: &mut WriterOptions, opts: &serde_json::Value) {
    let flag = |key: &str| opts[key].as_bool().unwrap_or(false);
    options.incremental = flag("incremental");
    options.html_q_tags = flag("q_tags");
    options.prefer_ascii = flag("ascii");
    if let Some(offsets) = opts["number_offset"].as_array() {
        options.number_offset = offsets.iter().filter_map(|v| v.as_i64()).collect();
        options.number_sections = true;
    }
    if let Some(prefix) = opts["id_prefix"].as_str() {
        options.identifier_prefix = weavon_ast::Text::new(prefix);
    }
    if let Some(columns) = opts["columns"].as_i64() {
        options.columns = columns;
    }
    options.wrap_text = match opts["wrap"].as_str() {
        Some("none") => WrapOption::WrapNone,
        Some("preserve") => WrapOption::WrapPreserve,
        _ => WrapOption::WrapAuto,
    };
    options.html_math_method = match opts["math"].as_str() {
        Some("mathjax") => HtmlMathMethod::MathJax(weavon_ast::Text::default()),
        Some("katex") => HtmlMathMethod::KaTex(weavon_ast::Text::default()),
        Some("gladtex") => HtmlMathMethod::GladTex,
        Some("plain") => HtmlMathMethod::PlainMath,
        Some("webtex") => HtmlMathMethod::WebTex("https://latex.codecogs.com/png.latex?".into()),
        _ => HtmlMathMethod::MathMl,
    };
    if opts["email"].as_str() == Some("references") {
        options.email_obfuscation = ObfuscationMethod::ReferenceObfuscation;
    }
}

/// Returns the name of each case of a data file whose output differs.
fn replay(data: &str, quiet: bool) -> Vec<String> {
    let mut failures = Vec::new();
    for line in data.lines() {
        let case: serde_json::Value = serde_json::from_str(line).unwrap();
        let [name, format, opts, blocks, expected] = case.as_array().unwrap().as_slice() else {
            panic!("a case has five parts: {line}");
        };
        let tree = serde_json::json!({
            "pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": blocks
        });
        let doc = weavon_ast::json::from_json(&tree.to_string()).unwrap();
        let mut options = WriterOptions::default();
        options.extensions = weavon_core::FormatSpec::parse(format.as_str().unwrap())
            .extensions()
            .unwrap();
        options.section_divs = opts["section_divs"].as_bool().unwrap_or(false);
        options.number_sections = opts["number_sections"].as_bool().unwrap_or(false);
        options.reference_location = match opts["refloc"].as_str() {
            Some("block") => ReferenceLocation::EndOfBlock,
            Some("section") => ReferenceLocation::EndOfSection,
            _ => ReferenceLocation::EndOfDocument,
        };
        set_other_options(&mut options, opts);
        let version = if format == "html4" {
            Version::Html4
        } else {
            Version::Html5
        };
        let mut context = Context::pure();
        let output = write(&doc, &options, &mut context, version).unwrap();
        let expected = expected.as_str().unwrap();
        if output != expected.strip_suffix('\n').unwrap_or(expected)
            || (quiet
                && context
                    .log()
                    .iter()
                    .any(|message| message.level() <= context.state.verbosity))
        {
            failures.push(format!("{name} {format} {opts}"));
        }
    }
    failures
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> joins the blocks of a caption with no separator before it
/// compares them with the image description.
#[test]
fn a_caption_of_two_blocks_repeats_the_joined_alt_text() {
    let caption =
        r#"[{"t":"Plain","c":[{"t":"Str","c":"a"}]},{"t":"Plain","c":[{"t":"Str","c":"b"}]}]"#;
    let tree = |alt: &str| {
        format!(
            r#"{{"pandoc-api-version":[1,23,1,2],"meta":{{}},"blocks":[{{"t":"Figure","c":[["",[],[]],[null,{caption}],[{{"t":"Plain","c":[{{"t":"Image","c":[["",[],[]],[{{"t":"Str","c":"{alt}"}}],["i.png",""]]}}]}}]]}}]}}"#
        )
    };
    let html = |alt: &str| {
        let doc = weavon_ast::json::from_json(&tree(alt)).unwrap();
        write(
            &doc,
            &WriterOptions::default(),
            &mut Context::pure(),
            Version::Html5,
        )
        .unwrap()
    };
    assert_eq!(
        html("ab"),
        "<figure>\n<img src=\"i.png\" alt=\"ab\" />\n<figcaption aria-hidden=\"true\">a\nb</figcaption>\n</figure>"
    );
    assert_eq!(
        html("a"),
        "<figure>\n<img src=\"i.png\" alt=\"a\" />\n<figcaption>a\nb</figcaption>\n</figure>"
    );
}

// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> with `--citeproc -M link-citations=true`: `-t html` gives
// `<a href="#ref-z" role="doc-biblioref">`, `-t html4` gives no role,
// and a link to another target in a citation gets no role.
#[test]
fn citation_links_to_entries_get_a_role_in_html5() {
    let link = |url: &str| {
        Inline::link(
            Attr::default(),
            vec![Inline::Str("x".into())],
            weavon_ast::Target::new(url, ""),
        )
    };
    let cite = Block::Para(vec![Inline::cite(
        Vec::new(),
        vec![link("#ref-z"), link("http://a")],
    )]);
    let doc = Pandoc {
        meta: Default::default(),
        blocks: vec![cite],
    };
    let options = WriterOptions::default();
    let html5 = write(&doc, &options, &mut Context::pure(), Version::Html5).unwrap();
    let html5 = html5.replace('\n', " ");
    assert!(
        html5.contains(r##"<a href="#ref-z" role="doc-biblioref">x</a>"##),
        "{html5}"
    );
    assert!(html5.contains(r#"<a href="http://a">x</a>"#), "{html5}");
    let html4 = write(&doc, &options, &mut Context::pure(), Version::Html4).unwrap();
    assert!(!html4.contains("role"), "{html4}");
}

#[test]
fn an_empty_document_gives_empty_text() {
    assert_eq!(render(Vec::new(), &WriterOptions::default()).unwrap(), "");
}

#[test]
fn a_document_deeper_than_the_limit_is_an_error() {
    let mut block = Block::Para(vec![Inline::Str("x".into())]);
    for _ in 0..200 {
        block = Block::BlockQuote(vec![block]);
    }
    let error = render(vec![block.clone()], &WriterOptions::default()).unwrap_err();
    assert!(error.to_string().contains("nested too deeply"));
    let mut shallow = Block::Para(vec![Inline::Str("x".into())]);
    for _ in 0..20 {
        shallow = Block::BlockQuote(vec![shallow]);
    }
    assert!(render(vec![shallow], &WriterOptions::default()).is_ok());
}

#[test]
fn a_huge_heading_level_is_an_output_limit_error() {
    let heading = |level| Block::header(level, Attr::default(), vec![Inline::Str("h".into())]);
    let mut options = WriterOptions::default();
    options.number_sections = true;
    let doc = Pandoc {
        meta: Default::default(),
        blocks: vec![heading(1), heading(i64::MAX)],
    };
    let error = write(&doc, &options, &mut Context::pure(), Version::Html5).unwrap_err();
    assert!(error.to_string().contains("output limit"), "{error}");
}

#[test]
fn a_row_of_100000_cells_is_written() {
    let count = 100_000;
    let table = weavon_ast::Table {
        col_specs: vec![weavon_ast::ColSpec::default(); count],
        bodies: vec![weavon_ast::TableBody {
            body: vec![weavon_ast::Row {
                cells: vec![weavon_ast::Cell::default(); count],
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    // The step bound is in `table::tests::normalization_takes_linear_steps`.
    let output = render(
        vec![Block::Table(Box::new(table))],
        &WriterOptions::default(),
    )
    .unwrap();
    assert_eq!(output.matches("<td></td>").count(), count);
}

#[test]
fn one_depth_level_for_each_tree_level() {
    let nest = |levels: usize| {
        let mut block = Block::Para(vec![Inline::Str("x".into())]);
        for _ in 0..levels {
            block = Block::BlockQuote(vec![block]);
        }
        block
    };
    // The default limit is 128: 100 block quotes and their paragraph fit.
    assert!(render(vec![nest(100)], &WriterOptions::default()).is_ok());
    assert!(render(vec![nest(125)], &WriterOptions::default()).is_ok());
    assert!(render(vec![nest(130)], &WriterOptions::default()).is_err());
}

/// The container kinds of the depth tests.
const KINDS: &[&str] = &[
    "blockquote",
    "div",
    "div-in-quote",
    "section-div",
    "bullet",
    "ordered",
    "deflist",
    "figure",
    "table",
    "note",
    "emph",
    "strong",
    "span",
    "special-span",
    "link",
    "quoted",
    "cite",
    "superscript",
    "image",
    "headings",
];

/// Builds a document with `levels` levels of one container kind, without recursion.
fn nested(kind: &str, levels: usize) -> Vec<Block> {
    let text = || vec![Inline::Str("x".into())];
    let para = |inlines| Block::Para(inlines);
    if kind == "headings" {
        return (1..=levels)
            .map(|level| Block::header(level as i64, Attr::default(), text()))
            .collect();
    }
    let block_kinds = [
        "blockquote",
        "div-in-quote",
        "div",
        "section-div",
        "bullet",
        "ordered",
        "deflist",
        "figure",
        "table",
        "note",
    ];
    let block_kind = |inner: Block| -> Block {
        match kind {
            "blockquote" | "div-in-quote" => Block::BlockQuote(vec![inner]),
            "div" => Block::div(Attr::default(), vec![inner]),
            "section-div" => Block::div(
                Attr::new("", vec!["c".into()], vec![]),
                vec![Block::header(1, Attr::default(), text()), inner],
            ),
            "bullet" => Block::BulletList(vec![vec![inner]]),
            "ordered" => Block::ordered_list(ListAttributes::default(), vec![vec![inner]]),
            "deflist" => Block::DefinitionList(vec![(text(), vec![vec![inner]])]),
            "figure" => Block::figure(Attr::default(), Caption::default(), vec![inner]),
            "table" => Block::Table(Box::new(weavon_ast::Table {
                col_specs: vec![weavon_ast::ColSpec::default()],
                bodies: vec![weavon_ast::TableBody {
                    body: vec![weavon_ast::Row {
                        cells: vec![weavon_ast::Cell {
                            content: vec![inner],
                            ..Default::default()
                        }],
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            })),
            _ => para(vec![Inline::Note(vec![inner])]),
        }
    };
    let inline_kind = |inner: Inline| -> Inline {
        match kind {
            "emph" => Inline::Emph(vec![inner]),
            "strong" => Inline::Strong(vec![inner]),
            "span" => Inline::span(Attr::default(), vec![inner]),
            "special-span" => Inline::span(Attr::new("", vec!["mark".into()], vec![]), vec![inner]),
            "link" => Inline::link(Attr::default(), vec![inner], Target::default()),
            "quoted" => Inline::Quoted(QuoteType::DoubleQuote, vec![inner]),
            "cite" => Inline::cite(vec![], vec![inner]),
            "superscript" => Inline::Superscript(vec![inner]),
            _ => Inline::image(Attr::default(), vec![inner], Target::default()),
        }
    };
    if block_kinds.contains(&kind) {
        let mut block = para(text());
        for _ in 0..levels {
            block = block_kind(block);
        }
        if kind == "div-in-quote" {
            return vec![Block::BlockQuote(vec![Block::div(
                Attr::default(),
                vec![block],
            )])];
        }
        return vec![block];
    }
    let mut inline = Inline::Str("x".into());
    for _ in 0..levels {
        inline = inline_kind(inline);
    }
    vec![para(vec![inline])]
}

/// Renders on a thread with a small stack and the default limits. The tree
/// is not dropped, so that its recursive drop does not count.
fn render_on_small_stack(blocks: Vec<Block>) -> Result<Text> {
    std::thread::Builder::new()
        .stack_size(crate::SMALL_STACK)
        .spawn(move || render_owned(blocks))
        .unwrap()
        .join()
        .unwrap()
}

/// Renders and then forgets the tree: its drop is recursive.
fn render_owned(blocks: Vec<Block>) -> Result<Text> {
    let doc = Pandoc {
        meta: Default::default(),
        blocks,
    };
    let result = write(
        &doc,
        &WriterOptions::default(),
        &mut Context::pure(),
        Version::Html5,
    );
    std::mem::forget(doc);
    result
}

#[test]
fn deep_containers_stop_at_the_limit_on_a_small_stack() {
    for kind in KINDS {
        for levels in [10_000, 100_000] {
            let blocks = nested(kind, levels);
            let result = render_on_small_stack(blocks);
            // An image description is plain text with its own limit, as
            // in Pandoc: it has no deep recursion. A note in a note
            // renders its content, so deep notes stop at the limit.
            if *kind == "image" {
                assert!(result.is_ok(), "{kind} {levels}");
            } else {
                let error = result.unwrap_err();
                assert!(
                    error.to_string().contains("nested too deeply"),
                    "{kind} {levels}"
                );
            }
        }
    }
}

#[test]
fn the_default_limit_is_safe_on_a_small_stack() {
    // Each kind at each depth up to the default limit of 128 levels and
    // past it: the writer gives output or the depth error, never a stack overflow.
    for kind in KINDS {
        let deepest_ok = std::thread::Builder::new()
            .stack_size(crate::SMALL_STACK)
            .spawn(move || {
                let mut deepest = 0;
                for levels in 1..=130 {
                    if render_owned(nested(kind, levels)).is_ok() {
                        deepest = levels;
                    }
                }
                deepest
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(deepest_ok >= 40, "{kind}: {deepest_ok}");
    }
}

#[test]
fn many_classes_and_keys_take_one_set_operation_each() {
    let options = WriterOptions::default();
    let html = Html::new(&options, Version::Html5, &Context::pure(), 1);
    let count = 40_000;
    let classes = (0..count)
        .map(|i| format!("c{}", i % 30_000).into())
        .collect();
    let pairs = (0..count)
        .map(|i| (format!("k{}", i % 30_000).into(), "v".into()))
        .collect();
    crate::table::steps::take();
    let attrs = html.attrs(&Attr::new("", classes, pairs));
    assert_eq!(attrs.len(), 30_001);
    assert_eq!(crate::table::steps::take(), 2 * count);
    assert_eq!(html.warnings.borrow().len(), 10_000);
}

/// Nested `Div [Div [ ... ], Para]` on the section path.
/// Each div walks its first block for the heading level; with memoized
/// earlier walks, the chain is walked once.
#[test]
fn a_div_chain_with_a_div_first_walks_each_div_once() {
    let steps_for = |levels: usize| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || {
                let mut block = Block::Para(vec![Inline::Str("x".into())]);
                for _ in 0..levels {
                    block = Block::div(
                        Attr::default(),
                        vec![block, Block::Para(vec![Inline::Str("p".into())])],
                    );
                }
                let doc = Pandoc {
                    meta: Default::default(),
                    blocks: vec![block],
                };
                let mut context = Context::pure();
                context.limits.max_nesting_depth = 4 * levels;
                crate::table::steps::take();
                let out = write(
                    &doc,
                    &WriterOptions::default(),
                    &mut context,
                    Version::Html5,
                );
                let steps = crate::table::steps::take();
                assert_eq!(out.map(|o| o.matches("<div>").count()).ok(), Some(levels));
                std::mem::forget(doc);
                steps
            })
            .unwrap()
            .join()
            .unwrap()
    };
    let small = steps_for(250);
    let large = steps_for(1_000);
    // Linear work gives a ratio of 4; the walk at each level gave 16.
    assert!(large <= small * 5, "{small} steps, then {large} steps");
}

/// Sibling headings of levels 1 to N make a chain of N nested sections.
/// Each list of blocks gets its section spans once, so the work grows linearly.
#[test]
fn a_heading_chain_gets_its_section_spans_once() {
    let steps_for = |levels: usize| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || {
                let blocks: Vec<Block> = (1..=levels)
                    .map(|level| {
                        Block::header(
                            i64::try_from(level).unwrap(),
                            Attr::default(),
                            vec![Inline::Str("h".into())],
                        )
                    })
                    .collect();
                let doc = Pandoc {
                    meta: Default::default(),
                    blocks,
                };
                let mut context = Context::pure();
                context.limits.max_nesting_depth = 4 * levels;
                crate::table::steps::take();
                let out = write(
                    &doc,
                    &WriterOptions::default(),
                    &mut context,
                    Version::Html5,
                );
                let steps = crate::table::steps::take();
                assert!(out.is_ok());
                std::mem::forget(doc);
                steps
            })
            .unwrap()
            .join()
            .unwrap()
    };
    let small = steps_for(250);
    let large = steps_for(1_000);
    // Linear work gives a ratio of 4; a new scan of each child list gave 16.
    assert!(large <= small * 5, "{small} steps, then {large} steps");
}

/// Replays `src/math_email.jsonl` (`tools/math_email.py`): each math
/// method in an e-mail link with reference obfuscation and without it.
#[test]
fn the_math_email_matrix_has_no_difference() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/math_email.jsonl");
    let data = std::fs::read_to_string(path).unwrap();
    let mut failures = Vec::new();
    let mut cases = 0;
    for line in data.lines() {
        let case: serde_json::Value = serde_json::from_str(line).unwrap();
        let [tex, format, opts, doc, expected] = case.as_array().unwrap().as_slice() else {
            panic!("a case has five parts: {line}");
        };
        let format = format.as_str().unwrap();
        let doc = weavon_ast::json::from_json(doc.as_str().unwrap()).unwrap();
        let mut options = WriterOptions::default();
        options.extensions = weavon_core::FormatSpec::parse(format).extensions().unwrap();
        options.html_math_method = match opts["math"].as_str().unwrap() {
            "mathjax" => HtmlMathMethod::MathJax(
                "https://cdn.jsdelivr.net/npm/mathjax@4/tex-chtml.js".into(),
            ),
            "katex" => {
                HtmlMathMethod::KaTex("https://cdn.jsdelivr.net/npm/katex@0.16.21/dist/".into())
            }
            "plain" => HtmlMathMethod::PlainMath,
            "gladtex" => HtmlMathMethod::GladTex,
            "webtex" => HtmlMathMethod::WebTex("https://latex.codecogs.com/png.latex?".into()),
            _ => HtmlMathMethod::MathMl,
        };
        if opts["email"].as_str() == Some("references") {
            options.email_obfuscation = ObfuscationMethod::ReferenceObfuscation;
        }
        let version = if format == "html4" {
            Version::Html4
        } else {
            Version::Html5
        };
        let output = write(&doc, &options, &mut Context::pure(), version);
        cases += 1;
        if output.as_deref().ok() != expected.as_str() {
            failures.push(format!("{tex} {format} {opts}: {output:?}"));
        }
    }
    assert!(cases >= 500, "only {cases} cases");
    assert!(
        failures.is_empty(),
        "{} differences: {failures:#?}",
        failures.len()
    );
}

#[test]
fn obfuscation_uses_hex_for_odd_and_decimal_for_even_code_points() {
    assert_eq!(obfuscate("ab"), "&#x61;&#98;");
}

#[test]
fn attribute_lists_are_checked() {
    assert!(is_html5_attribute("href"));
    assert!(is_html5_attribute("onclick"));
    assert!(!is_html5_attribute("not-an-attr"));
    assert!(html4_keeps_heading_attribute("align"));
    assert!(!html4_keeps_heading_attribute("href"));
}

/// Review Neon 1.3.4: the fragment output, without a template, keeps to the
/// output limit and the deadline of the context.
#[test]
fn a_fragment_stops_at_the_output_limit_and_the_deadline() {
    let blocks = vec![Block::Para(vec![Inline::Str("0123456789".into())])];
    let options = WriterOptions::default();
    let doc = Pandoc {
        meta: Default::default(),
        blocks: blocks.clone(),
    };
    let mut context = Context::pure();
    context.limits.max_output_size = 8;
    let error = write(&doc, &options, &mut context, Version::Html5).unwrap_err();
    assert!(error.to_string().contains("output limit"), "{error}");
    let error = write_blocks(&blocks, &options, &mut context, Version::Html5).unwrap_err();
    assert!(error.to_string().contains("output limit"), "{error}");
    context.limits.max_output_size = 1 << 20;
    assert_eq!(
        write_blocks(&blocks, &options, &mut context, Version::Html5).unwrap(),
        "<p>0123456789</p>"
    );
    context.set_deadline(Some(std::time::Instant::now()));
    let error = write(&doc, &options, &mut context, Version::Html5).unwrap_err();
    assert!(error.to_string().contains("deadline"), "{error}");
    let error = write_blocks(&blocks, &options, &mut context, Version::Html5).unwrap_err();
    assert!(error.to_string().contains("deadline"), "{error}");
}

fn render_mode(blocks: Vec<Block>, mode: weavon_core::CompatMode) -> Text {
    let doc = Pandoc {
        meta: Default::default(),
        blocks,
    };
    let mut context = Context::pure().with_compat(mode);
    let mut options = unwrapped();
    options.native_features = mode.is_native();
    write(&doc, &options, &mut context, Version::Html5).unwrap()
}

fn unwrapped() -> WriterOptions {
    let mut options = WriterOptions::default();
    options.wrap_text = WrapOption::WrapNone;
    options
}

fn render_native(blocks: Vec<Block>) -> Text {
    render_mode(blocks, weavon_core::CompatMode::Native)
}

#[test]
fn native_html_keeps_explicit_scope_on_table_headers() {
    let cell = |text, scope: Option<&str>| weavon_ast::Cell {
        attr: Attr::new(
            "",
            vec![],
            scope
                .into_iter()
                .map(|value| ("scope".into(), value.into()))
                .collect(),
        ),
        content: vec![Block::Plain(vec![Inline::Str(Text::new(text))])],
        ..Default::default()
    };
    let table = Block::Table(Box::new(weavon_ast::Table {
        col_specs: vec![weavon_ast::ColSpec::default(); 3],
        bodies: vec![weavon_ast::TableBody {
            body: vec![weavon_ast::Row {
                cells: vec![
                    cell("EU", None),
                    cell("Germany", Some("ROW")),
                    cell("Berlin", None),
                ],
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    }));
    let native = render_native(vec![table.clone()]);
    assert!(
        native.contains(r#"<th scope="ROW">Germany</th>"#),
        "{native}"
    );
    assert!(native.contains("<td>Berlin</td>"), "{native}");
    let compat = render_mode(vec![table], weavon_core::CompatMode::Pandoc3_14);
    assert!(
        compat.contains(r#"<td scope="ROW">Germany</td>"#),
        "{compat}"
    );
}

fn callout_div(pairs: &[(&str, &str)], body: Vec<Block>) -> Block {
    Block::div(
        Attr::new(
            "",
            vec!["callout".into()],
            pairs
                .iter()
                .map(|(key, value)| (Text::new(key), Text::new(value)))
                .collect(),
        ),
        body,
    )
}

fn text_para(text: &str) -> Block {
    Block::Para(vec![Inline::Str(text.into())])
}

#[test]
fn native_callouts_are_aside_elements() {
    let titled = callout_div(
        &[("kind", "warning"), ("title", "Be <careful>")],
        vec![text_para("Body")],
    );
    assert_eq!(
        render_native(vec![titled]),
        "<aside class=\"callout callout-warning\" data-callout=\"warning\">\n\
         <div class=\"callout-title\">Be &lt;careful&gt;</div>\n\
         <div class=\"callout-body\">\n<p>Body</p>\n</div>\n</aside>"
    );
    let mut untitled = callout_div(&[("kind", "Hint"), ("data-x", "1"), ("k", "v")], vec![]);
    if let Block::Div(b) = &mut untitled {
        let (attr, body) = &mut **b;
        attr.id = "c1".into();
        attr.classes.push("wide".into());
        body.push(text_para("A"));
        body.push(text_para("B"));
    }
    assert_eq!(
        render_native(vec![untitled]),
        "<aside id=\"c1\" class=\"callout callout-tip wide\" data-callout=\"tip\" \
         data-x=\"1\" data-k=\"v\">\n<div class=\"callout-title\">Tip</div>\n\
         <div class=\"callout-body\">\n<p>A</p>\n<p>B</p>\n</div>\n</aside>"
    );
}

#[test]
fn native_callouts_that_fold_are_details_elements() {
    for (collapse, open) in [("open", " open"), ("closed", "")] {
        let block = callout_div(
            &[("kind", "recipe"), ("collapse", collapse)],
            vec![text_para("Body")],
        );
        assert_eq!(
            render_native(vec![block]),
            format!(
                "<details class=\"callout callout-recipe\" data-callout=\"recipe\"{open}>\n\
                 <summary class=\"callout-title\">Recipe</summary>\n\
                 <div class=\"callout-body\">\n<p>Body</p>\n</div>\n</details>"
            )
        );
    }
    // A nested callout renders inside the body of the outer callout.
    let inner = callout_div(&[("kind", "note")], vec![text_para("In")]);
    let outer = callout_div(&[("kind", "tip"), ("collapse", "closed")], vec![inner]);
    let html = render_native(vec![outer]);
    assert!(html.contains("<div class=\"callout-body\">\n<aside class=\"callout callout-note\""));
}

#[test]
fn native_tracked_changes_are_ins_and_del_elements() {
    let span = |class: &str, pairs: &[(&str, &str)]| {
        Inline::span(
            Attr::new(
                "",
                vec![class.into()],
                pairs
                    .iter()
                    .map(|(key, value)| (Text::new(key), Text::new(value)))
                    .collect(),
            ),
            vec![Inline::Str("w".into())],
        )
    };
    let blocks = || {
        vec![Block::Para(vec![
            span("insertion", &[("author", "Ann"), ("date", "2026-01-02")]),
            span("deletion", &[("author", "Bo")]),
            span("mark", &[]),
        ])]
    };
    assert_eq!(
        render_native(blocks()),
        "<p><ins class=\"insertion\" data-author=\"Ann\" data-date=\"2026-01-02\">w</ins>\
         <del class=\"deletion\" data-author=\"Bo\">w</del><mark>w</mark></p>"
    );
    assert_eq!(
        render_mode(blocks(), weavon_core::CompatMode::Pandoc3_14),
        "<p><span class=\"insertion\" data-author=\"Ann\" data-date=\"2026-01-02\">w</span>\
         <span class=\"deletion\" data-author=\"Bo\">w</span><mark>w</mark></p>"
    );
}

#[test]
fn compat_mode_keeps_the_pandoc_output_of_callouts() {
    let block = || {
        callout_div(
            &[("kind", "tip"), ("title", "T"), ("collapse", "open")],
            vec![text_para("Body")],
        )
    };
    let compat = render_mode(vec![block()], weavon_core::CompatMode::Pandoc3_14);
    assert_eq!(compat, render(vec![block()], &unwrapped()).unwrap());
    assert_eq!(
        compat,
        "<div class=\"callout\" kind=\"tip\" title=\"T\" data-collapse=\"open\">\n\
         <p>Body</p>\n</div>"
    );
}

#[test]
fn native_callouts_and_changes_are_safe_on_a_small_stack() {
    fn nested_native(callouts: bool, levels: usize) -> Vec<Block> {
        if callouts {
            let mut block = text_para("x");
            for _ in 0..levels {
                block = callout_div(&[("kind", "note")], vec![block]);
            }
            return vec![block];
        }
        let mut inline = Inline::Str("x".into());
        for _ in 0..levels {
            inline = Inline::span(
                Attr::new("", vec!["insertion".into()], vec![]),
                vec![inline],
            );
        }
        vec![Block::Para(vec![inline])]
    }
    fn render_native_owned(blocks: Vec<Block>) -> Result<Text> {
        let doc = Pandoc {
            meta: Default::default(),
            blocks,
        };
        let mut context = Context::pure().with_compat(weavon_core::CompatMode::Native);
        let mut options = WriterOptions::default();
        options.native_features = true;
        let result = write(&doc, &options, &mut context, Version::Html5);
        std::mem::forget(doc);
        result
    }
    for callouts in [true, false] {
        let (deepest_ok, deep_error) = std::thread::Builder::new()
            .stack_size(crate::SMALL_STACK)
            .spawn(move || {
                let mut deepest = 0;
                for levels in 1..=130 {
                    if render_native_owned(nested_native(callouts, levels)).is_ok() {
                        deepest = levels;
                    }
                }
                let deep = render_native_owned(nested_native(callouts, 10_000));
                (deepest, deep.unwrap_err().to_string())
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(deepest_ok >= 40, "{callouts}: {deepest_ok}");
        assert!(deep_error.contains("nested too deeply"), "{callouts}");
    }
}

#[test]
fn live_html_emission_matches_recorded_and_doc_layout() {
    let blocks = vec![
        Block::Para(vec![
            Inline::Str("adjacent".into()),
            Inline::Str("".into()),
            Inline::Str("words".into()),
            Inline::Space,
            Inline::Str("a&b<c>".into()),
            Inline::Space,
            Inline::Str("café".into()),
            Inline::SoftBreak,
            Inline::Str("日本語".into()),
            Inline::Space,
            Inline::Str("two  spaces".into()),
            Inline::Space,
            Inline::Emph(vec![
                Inline::Str("emph".into()),
                Inline::Space,
                Inline::Str("tail".into()),
            ]),
            Inline::Str(".".into()),
        ]),
        Block::code_block(
            Attr::new("", vec!["python".into()], vec![]),
            "def f(x):\n    return x + 1\n".into(),
        ),
    ];
    let doc = Pandoc {
        blocks,
        ..Pandoc::default()
    };
    for wrap in [
        WrapOption::WrapAuto,
        WrapOption::WrapNone,
        WrapOption::WrapPreserve,
    ] {
        for columns in [12, 24, 72] {
            let mut options = WriterOptions::default();
            options.wrap_text = wrap;
            options.columns = columns;
            let recorded = write(&doc, &options, &mut Context::pure(), Version::Html5).unwrap();
            let live = with_forced_live_sink(|| {
                write(&doc, &options, &mut Context::pure(), Version::Html5).unwrap()
            });
            assert_eq!(live, recorded, "wrap={wrap:?} columns={columns}");
        }
    }
    // Also verify output-size limit fails consistently on live and recorded paths.
    let mut limited = Context::pure();
    limited.limits.max_output_size = 20;
    let rec_err = write(
        &doc,
        &WriterOptions::default(),
        &mut limited,
        Version::Html5,
    );
    let mut live_limited = Context::pure();
    live_limited.limits.max_output_size = 20;
    let live_err = with_forced_live_sink(|| {
        write(
            &doc,
            &WriterOptions::default(),
            &mut live_limited,
            Version::Html5,
        )
    });
    assert!(rec_err.is_err() && live_err.is_err());
}
