use weavon_ast::{
    Attr, Block, Format, Inline, MetaValue, Pandoc, Target,
    json::{JsonKind, parse_value},
};
use weavon_core::{
    Context, Error, IpynbOutput, ReaderOptions, Sources, WrapOption, WriterOptions,
    default_extensions,
};

fn read(source: &str, context: &mut Context) -> weavon_core::Result<Pandoc> {
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("ipynb");
    super::reader::read(&Sources::from_text(source), &options, context)
}

fn write(doc: &Pandoc, context: &mut Context) -> weavon_core::Result<String> {
    let mut options = WriterOptions::default();
    options.extensions = default_extensions("ipynb");
    options.wrap_text = WrapOption::WrapNone;
    options.native_features = context.compat_mode().is_native();
    super::writer::write(doc, &options, context).map(weavon_ast::Text::into_string)
}

#[test]
fn exact_numbers_in_metadata_and_outputs() {
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives these number strings for the same JSON tokens.
    let expanded_400 = format!("1{}", "0".repeat(400));
    let expanded_1024 = format!("1{}", "0".repeat(1024));
    let expanded_1025 = format!("1{}", "0".repeat(1025));
    let cases = [
        ("0", "0", "0", "0"),
        ("0.0", "0", "0.0", "0.0"),
        ("-0", "0", "0", "0"),
        ("-0.0", "0", "0.0", "0.0"),
        ("0e10", "0", "0", "0"),
        ("0e1025", "0", "0.0", "0"),
        ("0e-400", "0", "0.0", "0.0"),
        ("1", "1", "1", "1"),
        ("1.0", "1", "1.0", "1.0"),
        ("2e0", "2", "2", "2"),
        ("1500", "1500", "1500", "1500"),
        ("1500.0", "1500", "1500.0", "1500.0"),
        ("10.50e1", "105", "105.0", "105.0"),
        ("1e6", "1000000", "1000000", "1000000"),
        ("1000000.0", "1000000", "1000000.0", "1000000.0"),
        ("10000000.0", "10000000", "1.0e7", "1.0e7"),
        ("1e7", "10000000", "10000000", "10000000"),
        ("1.0e7", "10000000", "10000000", "10000000"),
        ("1e8", "100000000", "100000000", "100000000"),
        ("1e10", "10000000000", "10000000000", "10000000000"),
        ("1.0e10", "10000000000", "10000000000", "10000000000"),
        ("0.1", "0.1", "0.1", "0.1"),
        ("0.01", "1.0e-2", "1.0e-2", "1.0e-2"),
        ("1e-8", "1.0e-8", "1.0e-8", "1.0e-8"),
        ("1.5e-7", "1.5e-7", "1.5e-7", "1.5e-7"),
        ("1e-400", "1.0e-400", "1.0e-400", "1.0e-400"),
        ("1e400", &expanded_400, &expanded_400, "1.0e400"),
        ("1e1024", &expanded_1024, &expanded_1024, "1.0e1024"),
        ("1e1025", &expanded_1025, "1.0e1025", "1.0e1025"),
        (
            "1e19",
            "10000000000000000000",
            "10000000000000000000",
            "10000000000000000000",
        ),
        (
            "1.0e19",
            "10000000000000000000",
            "10000000000000000000",
            "10000000000000000000",
        ),
        (
            "1.2e19",
            "12000000000000000000",
            "12000000000000000000",
            "1.2e19",
        ),
        (
            "-1.2e19",
            "-12000000000000000000",
            "-12000000000000000000",
            "-1.2e19",
        ),
        (
            "10000000000000000001",
            "10000000000000000001",
            "10000000000000000001",
            "1.0000000000000000001e19",
        ),
        (
            "9223372036854775808",
            "9223372036854775808",
            "9223372036854775808",
            "9223372036854775808",
        ),
        (
            "12345678901234567890",
            "12345678901234567890",
            "12345678901234567890",
            "1.234567890123456789e19",
        ),
    ];
    let raw = cases.map(|(raw, _, _, _)| raw).join(",");
    let compact = cases.map(|(_, _, compact, _)| compact).join(",");
    let source = format!(
        r#"{{"nbformat":4,"metadata":{{"x":[{raw}]}},"cells":[
            {{"id":"code","cell_type":"code","metadata":{{"x":[{raw}]}},"source":"","outputs":[
                {{"output_type":"display_data","metadata":{{"image/png":{{"x":[{raw}]}}}},
                 "data":{{"application/json":[{raw}],"image/png":"YQ=="}}}}]}}]}}"#
    );
    let mut options = ReaderOptions::default();
    options.ipynb_output = IpynbOutput::All;
    let mut context = Context::pure();
    let mut doc = super::reader::read(&Sources::from_text(source), &options, &mut context).unwrap();
    let Some(MetaValue::MetaMap(meta)) = doc.meta.get("jupyter") else {
        unreachable!()
    };
    let MetaValue::MetaList(values) = &meta["x"] else {
        unreachable!()
    };
    assert_eq!(
        values,
        &cases.map(|(_, meta, _, _)| MetaValue::MetaString(meta.into()))
    );
    let [Block::Div(b)] = doc.blocks.as_mut_slice() else {
        unreachable!()
    };
    let (cell, body) = &mut **b;
    let [_, Block::Div(b)] = body.as_mut_slice() else {
        unreachable!()
    };
    let (_, outputs) = &mut **b;
    let [Block::CodeBlock(b), Block::Para(image)] = outputs.as_mut_slice() else {
        unreachable!()
    };
    let (_, json) = &mut **b;
    let [Inline::Image(b)] = image.as_mut_slice() else {
        unreachable!()
    };
    let (image, _, _) = &mut **b;
    let compact = format!("[{compact}]");
    assert_eq!(cell.get("x"), Some(compact.as_str()));
    assert_eq!(image.get("x"), Some(compact.as_str()));
    assert_eq!(*json, compact);

    // Give the writer the original tokens to test its own number rules.
    let raw = weavon_ast::Text::from(format!("[{raw}]"));
    cell.attributes[0].1.clone_from(&raw);
    image.attributes[0].1.clone_from(&raw);
    *json = raw;
    let written = write(&doc, &mut context).unwrap();
    let tape = parse_value(&written, 128).unwrap();
    let root = tape.root();
    let cell = root.lookup("cells").unwrap().items().next().unwrap();
    let output = cell.lookup("outputs").unwrap().items().next().unwrap();
    for value in [
        cell.lookup("metadata").unwrap().lookup("x").unwrap(),
        output.lookup("metadata").unwrap().lookup("x").unwrap(),
        output
            .lookup("data")
            .unwrap()
            .lookup("application/json")
            .unwrap(),
    ] {
        assert_eq!(
            value.items().map(|item| item.kind()).collect::<Vec<_>>(),
            cases.map(|(_, _, _, pretty)| JsonKind::Number(pretty))
        );
    }
    assert_eq!(
        root.lookup("metadata")
            .unwrap()
            .lookup("x")
            .unwrap()
            .items()
            .map(|item| item.kind())
            .collect::<Vec<_>>(),
        cases.map(|(_, meta, _, _)| JsonKind::String(meta))
    );
}

#[test]
fn exponent_expansion_uses_the_budget() {
    let source = r#"{"nbformat":4,"metadata":{"x":1e2000000000},"cells":[]}"#;
    assert!(matches!(
        read(source, &mut Context::pure()),
        Err(Error::IpynbDecoding(message)) if message == "Notebook exceeds the conversion size limit"
    ));
    let source =
        r#"{"nbformat":4,"cells":[{"cell_type":"raw","metadata":{"x":1e1024},"source":""}]}"#;
    let mut context = Context::pure();
    context.limits.max_archive_size = 1024;
    assert!(matches!(
        read(source, &mut context),
        Err(Error::IpynbDecoding(message)) if message == "Notebook exceeds the conversion size limit"
    ));
}

#[test]
fn exact_json_decoding_errors() {
    for (input, expected) in [
        ("x", r#"Unexpected "x\n\n", expecting JSON value"#),
        ("x\n", r#"Unexpected "x\n\n", expecting JSON value"#),
        (
            "{",
            "Unexpected end-of-input, expecting record key literal or }",
        ),
        (
            r#"{"a":1,}"#,
            r#"Unexpected ",}\n\n", expecting key literal"#,
        ),
        (r#"{"a":[1,2"#, "Unexpected end-of-input, expecting , or ]"),
        (r#"{"a" 1}"#, r#"Unexpected "1}\n\n", expecting :"#),
        (
            r#"{"nbformat":4,"#,
            "Unexpected end-of-input, expecting key literal",
        ),
        (
            r#"{"nbformat":4,"cells":[]} x"#,
            "Error in $: expected nbformat <= 3",
        ),
        (
            r#"{"a": éyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy"#,
            r#"Unexpected "\195\169yyyyyyyyyyyyyyyyyyyyyyyyyyyy", expecting JSON value"#,
        ),
    ] {
        let Err(Error::IpynbDecoding(message)) = read(input, &mut Context::pure()) else {
            panic!("Expected an ipynb decoding error for {input:?}");
        };
        assert_eq!(message, expected, "{input:?}");
    }
}

#[test]
fn duplicate_fields_keep_the_first_value() {
    let source = r#"{"nbformat":4,"nbformat":5,"cells":[],"metadata":{"x":{"y":1,"y":2}}}"#;
    let doc = read(source, &mut Context::pure()).unwrap();
    let Some(MetaValue::MetaMap(meta)) = doc.meta.get("jupyter") else {
        unreachable!()
    };
    assert_eq!(
        meta["x"],
        MetaValue::MetaMap([("y".into(), MetaValue::MetaString("1".into()))].into())
    );
}

#[test]
fn legacy_schema() {
    let input = r#"{"nbformat":3,"worksheets":[{"cells":[
        {"cell_type":"heading","level":2,"source":["An H","2"]},
        {"cell_type":"code","language":"python","input":"x","prompt_number":0,
         "outputs":[{"output_type":"pyout","prompt_number":1,"text":["x","\n"]}]}
    ]}]}"#;
    let doc = read(input, &mut Context::pure()).unwrap();
    let [Block::Div(heading_div), Block::Div(code_div)] = doc.blocks.as_slice() else {
        unreachable!()
    };
    let (_, heading) = &**heading_div;
    let (attr, code) = &**code_div;
    assert!(matches!(heading.as_slice(), [Block::Header(b)] if b.0 == 2));
    assert_eq!(attr.get("execution_count"), Some("0"));
    let [Block::CodeBlock(_), Block::Div(out_div)] = code.as_slice() else {
        unreachable!()
    };
    let (attr, blocks) = &**out_div;
    assert_eq!(attr.get("execution_count"), Some("1"));
    assert_eq!(blocks, &[Block::code_block(Attr::default(), "x\n".into())]);
}

#[test]
fn schema_errors() {
    for (input, expected) in [
        ("{}", "key \"worksheets\" not found"),
        (
            r#"{"nbformat":4,"cells":[{"cell_type":"bad","metadata":{},"source":""}]}"#,
            "expected nbformat <= 3",
        ),
        (
            r#"{"nbformat":4,"cells":[{"cell_type":"markdown","metadata":{},"source":[1]}]}"#,
            "expected nbformat <= 3",
        ),
    ] {
        let error = read(input, &mut Context::pure()).unwrap_err();
        assert_eq!(error.exit_code(), 93);
        assert!(error.to_string().ends_with(expected));
    }
}

#[test]
fn raw_precedence_and_separate_cells() {
    let doc = read(r##"{"nbformat":4,"cells":[
        {"cell_type":"raw","metadata":{"format":"text/html","raw_mimetype":"application/pdf"},"source":""},
        {"cell_type":"markdown","metadata":{},"source":"# Hi"},
        {"cell_type":"markdown","metadata":{},"source":"# Hi"}
    ]}"##, &mut Context::pure()).unwrap();
    let [
        Block::Div(raw_div),
        Block::Div(first_div),
        Block::Div(second_div),
    ] = doc.blocks.as_slice()
    else {
        unreachable!()
    };
    assert_eq!(
        raw_div.1,
        [Block::raw_block(Format("latex".into()), Default::default())]
    );
    assert_eq!(first_div.1, second_div.1);
}

#[test]
fn output_modes_and_media() {
    let source = r#"{"nbformat":4,"cells":[{"cell_type":"code","metadata":{},"source":"x",
        "outputs":[{"output_type":"display_data","metadata":{},"data":{"image/png":"YQ==","text/html":"<b>H</b>","text/plain":"P"}}]}]}"#;
    for (mode, format, len) in [
        (IpynbOutput::All, "json", 3),
        (IpynbOutput::None, "json", 0),
        (IpynbOutput::Best, "json", 1),
        (IpynbOutput::Best, "html", 1),
        (IpynbOutput::Best, "ipynb", 3),
    ] {
        let mut context = Context::pure();
        let mut options = ReaderOptions::default();
        options.ipynb_output = mode;
        options.output_format = Some(format.into());
        let doc = super::reader::read(&Sources::from_text(source), &options, &mut context).unwrap();
        let [Block::Div(bx)] = doc.blocks.as_slice() else {
            unreachable!()
        };
        let (_, blocks) = &**bx;
        let Block::Div(bx) = &blocks[1] else {
            unreachable!()
        };
        let (_, output) = &**bx;
        assert_eq!(output.len(), len);
        if format == "html" {
            assert!(matches!(output.as_slice(), [Block::RawBlock(_)]));
        } else if len != 0 {
            assert_eq!(
                context
                    .media
                    .get("86f7e437faa5a7fce15d1ddcb9eaeaea377667b8.png")
                    .unwrap()
                    .contents,
                b"a"
            );
        }
    }
}

#[test]
fn attachment_round_trip_leaves_links_unchanged() {
    let mut context = Context::pure();
    let doc = read(
        r#"{"nbformat":4,"cells":[{"id":"m","cell_type":"markdown",
        "metadata":{},"source":"![image](attachment:a%20b.png) [link](attachment:a%20b.png)",
        "attachments":{"a b.png":{"image/png":"YQ=="}}}]}"#,
        &mut context,
    )
    .unwrap();
    assert_eq!(context.media.get("m-a%20b.png").unwrap().contents, b"a");
    let written = write(&doc, &mut context).unwrap();
    let tape = parse_value(&written, 128).unwrap();
    let cell = tape.root().lookup("cells").unwrap().items().next().unwrap();
    assert_eq!(cell.lookup("id").unwrap().as_str(), Some("m"));
    assert_eq!(
        cell.lookup("source")
            .unwrap()
            .items()
            .next()
            .unwrap()
            .as_str(),
        Some("![image](attachment:m-a%20b.png) [link](attachment:a%20b.png)")
    );
    assert_eq!(
        cell.lookup("attachments")
            .unwrap()
            .lookup("m-a%20b.png")
            .unwrap()
            .lookup("image/png")
            .unwrap()
            .as_str(),
        Some("YQ==\n")
    );
}

#[test]
fn attachment_names_without_ids_use_the_last_payload() {
    let cell = |data: &str| {
        format!(
            r#"{{"cell_type":"markdown","source":"![x](attachment:a.png)",
        "metadata":{{}},"attachments":{{"a.png":{{"image/png":"{data}"}}}}}}"#
        )
    };
    let source = format!(
        r#"{{"nbformat":4,"cells":[{},{}]}}"#,
        cell("YQ=="),
        cell("Yg==")
    );
    let mut context = Context::pure();
    let doc = read(&source, &mut context).unwrap();
    assert_eq!(context.media.get("a.png").unwrap().contents, b"b");
    assert_eq!(doc.blocks[0], doc.blocks[1]);
}

#[test]
fn native_attachments_without_cell_ids_keep_both_payloads() {
    let cell = |label: &str| {
        format!(
            r#"{{"cell_type":"markdown","metadata":{{}},
            "source":"![first](attachment:figure.svg) ![again](attachment:figure.svg)",
            "attachments":{{"figure.svg":{{"image/svg+xml":"<svg xmlns=\"http://www.w3.org/2000/svg\"><text>{label}</text></svg>"}}}}}}"#,
        )
    };
    let source = format!(
        r#"{{"nbformat":4,"nbformat_minor":4,"metadata":{{}},"cells":[{},{}]}}"#,
        cell("first"),
        cell("second")
    );
    let mut context = Context::pure().with_compat(weavon_core::CompatMode::Native);
    let mut doc = read(&source, &mut context).unwrap();
    let mut urls = Vec::new();
    weavon_ast::walk::walk_inlines_mut(&mut doc, |inline| {
        if let Inline::Image(image) = inline {
            urls.push(image.2.url.clone());
        }
    });
    let [first, repeated_first, second, repeated_second] = urls.as_slice() else {
        panic!("expected two image references in each cell");
    };
    assert_eq!(first, repeated_first);
    assert_eq!(second, repeated_second);
    assert_ne!(first, second);
    for (url, label) in [(first, "first"), (second, "second")] {
        assert_eq!(
            context.media.get(url.as_str()).unwrap().contents,
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text>{label}</text></svg>"#)
                .as_bytes()
        );
    }
}

#[test]
fn native_attachments_with_colliding_cell_prefixes_keep_both_payloads() {
    let svg = |label: &str| {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text>{label}</text></svg>"#)
    };
    let cell = |id: &str, name: &str, label: &str| {
        let image = svg(label).replace('"', r#"\""#);
        format!(
            r#"{{"id":"{id}","cell_type":"markdown","metadata":{{}},
            "source":"![{label}](attachment:{name})",
            "attachments":{{"{name}":{{"image/svg+xml":"{image}"}}}}}}"#,
        )
    };
    let source = format!(
        r#"{{"nbformat":4,"nbformat_minor":5,"metadata":{{}},"cells":[{},{}]}}"#,
        cell("report", "summary-chart.svg", "first"),
        cell("report-summary", "chart.svg", "second")
    );
    let mut context = Context::pure().with_compat(weavon_core::CompatMode::Native);
    let mut doc = read(&source, &mut context).unwrap();
    let mut urls = Vec::new();
    weavon_ast::walk::walk_inlines_mut(&mut doc, |inline| {
        if let Inline::Image(image) = inline {
            urls.push(image.2.url.clone());
        }
    });
    let [first, second] = urls.as_slice() else {
        panic!("expected one image reference in each cell");
    };
    assert_ne!(first, second);
    for (url, label) in [(first, "first"), (second, "second")] {
        assert_eq!(
            context.media.get(url.as_str()).unwrap().contents,
            svg(label).as_bytes()
        );
    }
}

#[test]
fn markdown_cells_keep_internal_line_breaks_and_trim_the_end() {
    let doc = Pandoc {
        blocks: vec![Block::raw_block(
            Format("markdown".into()),
            "  x\n  y\u{85}\u{a0}\t\n\n".into(),
        )],
        ..Pandoc::default()
    };
    let written = write(&doc, &mut Context::pure()).unwrap();
    let tape = parse_value(&written, 128).unwrap();
    let source: Vec<_> = tape
        .root()
        .lookup("cells")
        .unwrap()
        .items()
        .next()
        .unwrap()
        .lookup("source")
        .unwrap()
        .items()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert_eq!(source, ["  x\n", "  y\u{85}"]);
}

#[test]
fn native_keeps_null_execute_result_counts() {
    let source = r#"{"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[
        {"id":"count","cell_type":"code","metadata":{},"source":"17 + 24",
         "execution_count":null,"outputs":[
          {"output_type":"execute_result","execution_count":null,"metadata":{},
           "data":{"text/plain":"41"}},
          {"output_type":"execute_result","execution_count":7,"metadata":{},
           "data":{"text/plain":"42"}}
        ]}
    ]}"#;
    assert!(read(source, &mut Context::pure()).is_err());
    let mut context = Context::pure();
    context.set_compat_mode(weavon_core::CompatMode::Native);
    for invalid in [
        source.replace(r#""execution_count":7,"#, ""),
        source.replace(r#""execution_count":7"#, r#""execution_count":"7""#),
    ] {
        assert!(read(&invalid, &mut context).is_err());
    }
    let doc = read(source, &mut context).unwrap();
    let rendered = write(&doc, &mut context).unwrap();
    let json = parse_value(&rendered, 128).unwrap();
    let cell = json.root().lookup("cells").unwrap().items().next().unwrap();
    let outputs = cell.lookup("outputs").unwrap();
    let mut outputs = outputs.items();
    let first = outputs.next().unwrap();
    assert!(matches!(
        first.lookup("execution_count").unwrap().kind(),
        JsonKind::Null
    ));
    assert_eq!(
        first
            .lookup("data")
            .unwrap()
            .lookup("text/plain")
            .unwrap()
            .items()
            .next()
            .unwrap()
            .as_str(),
        Some("41")
    );
    let second = outputs.next().unwrap();
    assert!(matches!(
        second.lookup("execution_count").unwrap().kind(),
        JsonKind::Number("7")
    ));
}

#[test]
fn writer_keeps_base64_images_and_traceback_lines() {
    let source = r#"{"nbformat":4,"cells":[{"cell_type":"code","metadata":{},"source":"","outputs":[
       {"output_type":"display_data","metadata":{},"data":{"image/png":"YQ==","image/svg+xml":"<svg/>"}},
       {"output_type":"error","ename":"A","evalue":"B","traceback":["one","two\n"]}]}]}"#;
    let mut context = Context::pure();
    let mut options = ReaderOptions::default();
    options.output_format = Some("ipynb".into());
    let doc = super::reader::read(&Sources::from_text(source), &options, &mut context).unwrap();
    let written = write(&doc, &mut context).unwrap();
    let tape = parse_value(&written, 128).unwrap();
    let outputs: Vec<_> = tape
        .root()
        .lookup("cells")
        .unwrap()
        .items()
        .next()
        .unwrap()
        .lookup("outputs")
        .unwrap()
        .items()
        .collect();
    let data = outputs[0].lookup("data").unwrap();
    assert_eq!(data.lookup("image/png").unwrap().as_str(), Some("YQ==\n"));
    assert_eq!(
        data.lookup("image/svg+xml").unwrap().as_str(),
        Some("PHN2Zy8+\n")
    );
    let traceback: Vec<_> = outputs[1]
        .lookup("traceback")
        .unwrap()
        .items()
        .map(|item| item.as_str().unwrap())
        .collect();
    assert_eq!(traceback, ["one\n", "two\n", "\n"]);
}

#[test]
fn native_notebook_ids_are_unique() {
    let reserved = "00000000-0000-4000-8000-000000000000";
    let mut doc = Pandoc::default();
    for id in ["same", "same", reserved, ""] {
        doc.blocks.push(Block::div(
            Attr::new(id, vec!["cell".into(), "markdown".into()], vec![]),
            vec![],
        ));
    }
    let ids = |context: &mut Context| {
        let written = write(&doc, context).unwrap();
        let tape = parse_value(&written, 128).unwrap();
        tape.root()
            .lookup("cells")
            .unwrap()
            .items()
            .map(|cell| cell.lookup("id").unwrap().as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let native = ids(&mut Context::pure().with_compat(weavon_core::CompatMode::Native));
    assert_eq!(native[0], "same");
    assert_eq!(native[2], reserved);
    assert_eq!(
        native
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        4
    );
    let compat = ids(&mut Context::pure());
    assert_eq!(&compat[..3], ["same", "same", reserved]);
}

#[test]
fn missing_resources_and_uuid() {
    let doc = Pandoc {
        blocks: vec![Block::Para(vec![Inline::image(
            Attr::default(),
            vec![],
            Target::new("missing.png", ""),
        )])],
        ..Pandoc::default()
    };
    assert_eq!(
        write(&doc, &mut Context::pure()).unwrap_err().exit_code(),
        99
    );
    let doc = Pandoc {
        blocks: vec![Block::Para(vec![Inline::Str("text".into())])],
        ..Pandoc::default()
    };
    let written = write(&doc, &mut Context::pure()).unwrap();
    let tape = parse_value(&written, 128).unwrap();
    let id = tape
        .root()
        .lookup("cells")
        .unwrap()
        .items()
        .next()
        .unwrap()
        .lookup("id")
        .unwrap()
        .as_str();
    assert_eq!(id, Some("00000000-0000-4000-8000-000000000000"));
}

#[test]
fn reader_on_two_mib_stack() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let source = |depth| {
                let nested = format!("{}null{}", "[".repeat(depth), "]".repeat(depth));
                format!(r#"{{"nbformat":4,"metadata":{{"nested":{nested}}},"cells":[]}}"#)
            };
            let mut context = Context::pure();
            assert!(read(&source(126), &mut context).is_ok());
            assert!(matches!(
                read(&source(127), &mut context),
                Err(Error::IpynbDecoding(message)) if message == "Notebook exceeds the nesting limit"
            ));
            context.limits.max_nesting_depth = 1000;
            let doc = read(&source(998), &mut context).unwrap();
            let Some(MetaValue::MetaMap(meta)) = doc.meta.get("jupyter") else {
                unreachable!()
            };
            let mut value = &meta["nested"];
            for _ in 0..998 {
                let MetaValue::MetaList(items) = value else {
                    unreachable!()
                };
                value = &items[0];
            }
            assert_eq!(*value, MetaValue::MetaString(Default::default()));
            assert!(read(&source(999), &mut context).is_err());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn writer_on_two_mib_stack() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let mut blocks = vec![Block::Plain(vec![Inline::Str("text".into())])];
            for _ in 0..96 {
                blocks = vec![Block::BlockQuote(blocks)];
            }
            let doc = Pandoc {
                blocks,
                ..Pandoc::default()
            };
            let mut context = Context::pure();
            assert!(write(&doc, &mut context).is_ok());
            context.limits.max_nesting_depth = 95;
            assert!(matches!(write(&doc, &mut context), Err(Error::App(_))));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn writer_json_depth_on_two_mib_stack() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            for depth in [128, 1000] {
                let raw = weavon_ast::Text::from(format!(
                    "{}1.0{}",
                    "[".repeat(depth),
                    "]".repeat(depth)
                ));
                let doc = Pandoc {
                    blocks: vec![Block::div(
                        Attr::new(
                            "code",
                            vec!["cell".into(), "code".into()],
                            vec![("x".into(), raw.clone())],
                        ),
                        vec![
                            Block::code_block(Attr::default(), Default::default()),
                            Block::div(
                                Attr::new("", vec!["output".into(), "display_data".into()], vec![]),
                                vec![Block::code_block(
                                    Attr::new("", vec!["json".into()], vec![]),
                                    raw,
                                )],
                            ),
                        ],
                    )],
                    ..Pandoc::default()
                };
                let mut context = Context::pure();
                context.limits.max_nesting_depth = depth;
                let text = write(&doc, &mut context).unwrap();
                let tape = parse_value(&text, depth + 10).unwrap();
                let cell = tape.root().lookup("cells").unwrap().items().next().unwrap();
                let output = cell.lookup("outputs").unwrap().items().next().unwrap();
                for mut value in [
                    cell.lookup("metadata").unwrap().lookup("x").unwrap(),
                    output
                        .lookup("data")
                        .unwrap()
                        .lookup("application/json")
                        .unwrap(),
                ] {
                    for _ in 0..depth {
                        value = value.items().next().unwrap();
                    }
                    assert_eq!(value.kind(), JsonKind::Number("1.0"));
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn registered_writer_enforces_max_output_size_including_escaping_and_newline() {
    let Some(weavon_core::Writer::Text(writer)) = super::writer("ipynb") else {
        panic!("ipynb writer missing");
    };
    let doc = Pandoc {
        blocks: vec![Block::Para(vec![Inline::Str(
            "quote \"and\" slash \\ line".into(),
        )])],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    options.extensions = default_extensions("ipynb");
    options.wrap_text = WrapOption::WrapNone;

    let mut ctx = Context::pure();
    let baseline = writer.write(&doc, &options, &mut ctx).unwrap();
    let exact_len = baseline.len() as u64;
    assert!(baseline.ends_with('\n'));
    assert!(baseline.contains("\\\"and\\\""));

    // Exact serialized byte length (indentation + escaping + trailing newline) must succeed.
    let mut exact_ctx = Context::pure();
    exact_ctx.limits.max_output_size = exact_len;
    let exact = writer.write(&doc, &options, &mut exact_ctx).unwrap();
    assert_eq!(exact, baseline);

    // One byte less (fails on trailing newline) must return a limit error.
    let mut short_ctx = Context::pure();
    short_ctx.limits.max_output_size = exact_len - 1;
    assert!(writer.write(&doc, &options, &mut short_ctx).is_err());

    // Zero output budget must also fail.
    let mut zero_ctx = Context::pure();
    zero_ctx.limits.max_output_size = 0;
    assert!(writer.write(&doc, &options, &mut zero_ctx).is_err());
}
