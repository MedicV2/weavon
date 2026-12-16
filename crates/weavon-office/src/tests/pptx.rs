use super::*;

#[test]
fn pptx_reader_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = Context::pure();
        context.limits.max_nesting_depth = 2100;
        let make = |depth| {
            zipped(&[
                (
                    "ppt/presentation.xml",
                    &format!(
                        r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId r:id="slide" /></p:sldIdLst></p:presentation>"#
                    ),
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    &format!(
                        r#"<Relationships xmlns="{RELS}"><Relationship Id="slide" Type="{R}/slide" Target="slides/custom.xml" /></Relationships>"#
                    ),
                ),
                (
                    "ppt/slides/custom.xml",
                    &format!(
                        r#"<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>OK</a:t></a:r></a:p></p:txBody></p:sp>{}{}</p:spTree></p:cSld></p:sld>"#,
                        "<p:grpSp>".repeat(depth),
                        "</p:grpSp>".repeat(depth)
                    ),
                ),
            ])
        };
        let doc = read("pptx", &make(2000), &mut context).unwrap();
        assert_eq!(doc.blocks, [compat_untitled_slide_heading(), para("OK")]);
        drop(doc);
        assert!(read("pptx", &make(2100), &mut context).is_err());
    });
}

#[test]
fn pptx_writer_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = Context::pure();
        context.limits.max_nesting_depth = 180;
        let mut inline = Inline::Str("deep".into());
        for _ in 0..150 {
            inline = Inline::Emph(vec![inline]);
        }
        let doc = Pandoc {
            blocks: vec![Block::Para(vec![inline])],
            ..Pandoc::default()
        };
        let options = WriterOptions::default();
        let bytes = write(&doc, &options, &mut context).unwrap();
        assert_eq!(
            read("pptx", &bytes, &mut context).unwrap().blocks,
            [
                compat_untitled_slide_heading(),
                Block::Para(vec![Inline::Emph(vec![Inline::Str("deep".into())])])
            ]
        );
        context.limits.max_nesting_depth = 150;
        assert!(
            write(&doc, &options, &mut context)
                .unwrap_err()
                .to_string()
                .contains("nested deeper")
        );
        drop(doc);
        context.limits.max_nesting_depth = Limits::default().max_nesting_depth;
        let mut block = para("deep block");
        for depth in 0..context.limits.max_nesting_depth - 1 {
            block = match depth % 3 {
                0 => Block::div(Attr::default(), vec![block]),
                1 => Block::BlockQuote(vec![block]),
                _ => Block::BulletList(vec![vec![block]]),
            };
        }
        let mut doc = Pandoc {
            blocks: vec![block],
            ..Pandoc::default()
        };
        let bytes = write(&doc, &options, &mut context).unwrap();
        assert_eq!(
            read("pptx", &bytes, &mut context).unwrap().blocks,
            [
                compat_untitled_slide_heading(),
                Block::BulletList(vec![plain_item("deep block")]),
            ]
        );
        doc.blocks = vec![Block::BlockQuote(std::mem::take(&mut doc.blocks))];
        assert!(
            write(&doc, &options, &mut context)
                .unwrap_err()
                .to_string()
                .contains("nested deeper")
        );
    });
}

#[test]
fn pptx_uses_shared_slide_level_for_nested_heading() {
    let doc = Pandoc {
        blocks: vec![
            header(4, "A"),
            Block::div(Attr::default(), vec![header(2, "B"), para("q")]),
        ],
        ..Pandoc::default()
    };
    let mut context = Context::pure();
    let bytes = write(&doc, &WriterOptions::default(), &mut context).unwrap();
    let round_trip = read("pptx", &bytes, &mut context).unwrap();
    assert_eq!(
        round_trip.blocks,
        [
            Block::header(
                2,
                Attr::new("slide-1", vec![], vec![]),
                vec![Inline::Str("A".into())]
            ),
            para("B"),
            para("q")
        ]
    );
}

#[test]
fn pptx_packages_math_links_notes_images_and_animation() {
    let image = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB";
    let doc = Pandoc {
        blocks: vec![
            header(2, "first"),
            Block::Para(vec![
                Inline::Math(MathType::DisplayMath, "x^2".into()),
                Inline::link(
                    Attr::default(),
                    vec![Inline::Str("next".into())],
                    Target::new("#second", ""),
                ),
                Inline::Note(vec![para("Endnote")]),
            ]),
            Block::BulletList(vec![vec![para("One")], vec![para("Two")]]),
            Block::div(
                Attr::new("", vec!["notes".into()], vec![]),
                vec![para("Speaker one")],
            ),
            Block::div(
                Attr::new("", vec!["notes".into()], vec![]),
                vec![para("Speaker two")],
            ),
            header(2, "second"),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![],
                Target::new(image, ""),
            )]),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![],
                Target::new(image, ""),
            )]),
        ],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    options.incremental = true;
    options.table_of_contents = true;
    let host = PureHost {
        environment: BTreeMap::from([("SOURCE_DATE_EPOCH".into(), "1700000000".into())]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    let bytes = write(&doc, &options, &mut context).unwrap();
    assert_eq!(bytes, write(&doc, &options, &mut context).unwrap());
    let mut archive = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let names: HashSet<_> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        names
            .iter()
            .filter(|name| name.starts_with("ppt/media/"))
            .count(),
        1
    );
    assert_eq!(
        names
            .iter()
            .filter(|name| name.starts_with("ppt/slideLayouts/slideLayout"))
            .count(),
        7
    );
    assert_eq!(
        names
            .iter()
            .filter(|name| name.starts_with("ppt/slides/slide"))
            .count(),
        4
    );
    for path in names.iter().filter(|name| name.ends_with(".rels")) {
        let data = archive.read(path).unwrap().unwrap();
        let doc = parse(
            std::str::from_utf8(&data).unwrap(),
            &XmlLimits::default(),
            XmlOptions::default(),
        )
        .unwrap();
        let (base, file) = path.rsplit_once("_rels/").unwrap();
        let owner = format!("{base}{}", file.strip_suffix(".rels").unwrap());
        for rel in parse_relationships(&doc)
            .into_iter()
            .filter(|rel| !rel.external)
        {
            let target = resolve_target(&owner, &rel.target).unwrap();
            assert!(names.contains(&target), "{owner}: {target}");
        }
    }
    let get = |archive: &mut Archive<'_>, path| {
        String::from_utf8(archive.read(path).unwrap().unwrap()).unwrap()
    };
    let slide = get(&mut archive, "ppt/slides/slide2.xml");
    let slide_xml = parse(&slide, &XmlLimits::default(), XmlOptions::default()).unwrap();
    let mc = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    let a14 = "http://schemas.microsoft.com/office/drawing/2010/main";
    let m = "http://schemas.openxmlformats.org/officeDocument/2006/math";
    let alternate = slide_xml
        .root
        .child(P, "cSld")
        .unwrap()
        .child(P, "spTree")
        .unwrap()
        .child(mc, "AlternateContent")
        .unwrap();
    let choice = alternate.child(mc, "Choice").unwrap();
    assert_eq!(choice.attr_unqualified("Requires"), Some("a14"));
    let body = choice.child(P, "sp").unwrap().child(P, "txBody").unwrap();
    let math = body
        .children_ns(A, "p")
        .next()
        .unwrap()
        .child(a14, "m")
        .unwrap();
    let alignment = math
        .child(m, "oMathPara")
        .unwrap()
        .child(m, "oMathParaPr")
        .unwrap()
        .child(m, "jc")
        .unwrap();
    assert_eq!(alignment.attr(m, "val"), Some("center"));
    assert!(slide.contains(&format!(
        "<a14:m><m:oMathPara xmlns:m=\"{m}\"><m:oMathParaPr>"
    )));
    assert!(slide.contains("<p:pRg st=\"1\" end=\"1\""));
    let timing = slide_xml.root.child(P, "timing").unwrap();
    fn child_timing(node: &weavon_archive::xml::XmlElement) -> &weavon_archive::xml::XmlElement {
        node.child(P, "par")
            .unwrap()
            .child(P, "cTn")
            .unwrap()
            .child(P, "childTnLst")
            .unwrap()
    }
    let seq = child_timing(timing.child(P, "tnLst").unwrap());
    let seq = seq.child(P, "seq").unwrap();
    let events = seq.child(P, "cTn").unwrap().child(P, "childTnLst").unwrap();
    let event = child_timing(events);
    let click = child_timing(event);
    let effect = click.child(P, "par").unwrap().child(P, "cTn").unwrap();
    assert_eq!(effect.attr_unqualified("nodeType"), Some("clickEffect"));
    assert_eq!(effect.attr_unqualified("grpId"), Some("0"));
    assert!(
        effect
            .child(P, "childTnLst")
            .unwrap()
            .child(P, "set")
            .is_some()
    );
    for (condition, event) in [("prevCondLst", "onPrev"), ("nextCondLst", "onNext")] {
        let condition = seq.child(P, condition).unwrap().child(P, "cond").unwrap();
        assert_eq!(condition.attr_unqualified("evt"), Some(event));
        assert!(
            condition
                .child(P, "tgtEl")
                .unwrap()
                .child(P, "sldTgt")
                .is_some()
        );
    }
    let build = timing.child(P, "bldLst").unwrap().child(P, "bldP").unwrap();
    assert_eq!(build.attr_unqualified("build"), Some("p"));
    assert_eq!(build.attr_unqualified("uiExpand"), Some("1"));
    let toc = "ppt/slides/slide1.xml";
    let toc_xml = part(&mut archive, toc);
    let toc_body = toc_xml
        .root
        .child(P, "cSld")
        .unwrap()
        .child(P, "spTree")
        .unwrap()
        .children_ns(P, "sp")
        .nth(1)
        .unwrap()
        .child(P, "txBody")
        .unwrap();
    let notes = toc_body
        .children_ns(A, "p")
        .last()
        .unwrap()
        .child(A, "r")
        .unwrap();
    assert_eq!(notes.child(A, "t").unwrap().text(), "Notes");
    let link = notes
        .child(A, "rPr")
        .unwrap()
        .child(A, "hlinkClick")
        .unwrap();
    let rels = part(&mut archive, "ppt/slides/_rels/slide1.xml.rels");
    let rel = parse_relationships(&rels)
        .into_iter()
        .find(|rel| Some(rel.id.as_str()) == link.attr(R, "id"))
        .unwrap();
    assert_eq!(
        resolve_target(toc, &rel.target).as_deref(),
        Some("ppt/slides/slide4.xml")
    );
    let notes = get(&mut archive, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.find("Speaker one").unwrap() < notes.find("Speaker two").unwrap());
    assert!(get(&mut archive, "ppt/slides/slide4.xml").contains("1. Endnote"));
    assert!(get(&mut archive, "docProps/core.xml").contains("2023-11-14T22:13:20Z"));
    let round_trip = read("pptx", &bytes, &mut context).unwrap();
    assert_eq!(context.media.len(), 1);
    assert!(
        round_trip
            .blocks
            .contains(&Block::Para(words("1. Endnote")))
    );
}

#[test]
fn pptx_reference_lookup_prefers_explicit_resource() {
    let mut doc = Pandoc::default();
    doc.meta
        .insert("title", MetaValue::MetaString("Title".into()));
    let mut options = WriterOptions::default();
    let reference = write(&doc, &options, &mut Context::pure()).unwrap();
    let host = PureHost {
        files: BTreeMap::from([
            ("assets/example.pptx".into(), reference),
            ("data/reference.pptx".into(), b"invalid reference".to_vec()),
        ]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    context.state.user_data_dir = Some("data".into());
    context.state.resource_path = vec!["assets".into()];
    assert!(write(&doc, &options, &mut context).is_err());
    options.reference_doc = Some("example.pptx".into());
    let bytes = write(&doc, &options, &mut context).unwrap();
    let result = read("pptx", &bytes, &mut context).unwrap();
    assert_eq!(result.blocks.len(), 1);
}

/// The order in which Pandoc reports layouts that a reference lacks.
const PANDOC_LAYOUT_ORDER: [&str; 7] = [
    "Title Slide",
    "Section Header",
    "Title and Content",
    "Two Content",
    "Comparison",
    "Content with Caption",
    "Blank",
];

fn missing_layouts(warnings: &[String]) -> Vec<&str> {
    warnings
        .iter()
        .filter_map(|text| text.strip_prefix("Couldn't find layout named \""))
        .filter_map(|text| text.split_once('"').map(|(name, _)| name))
        .collect()
}

#[test]
fn pptx_reports_missing_layouts_in_the_order_of_pandoc() {
    let mut doc = Pandoc::default();
    doc.meta
        .insert("title", MetaValue::MetaString("Title".into()));
    let options = WriterOptions::default();
    let deck = write(&doc, &options, &mut Context::pure()).unwrap();
    let mut archive = Archive::open(&deck, ArchiveLimits::from_limits(&Limits::default())).unwrap();
    let mut renamed = ArchiveWriter::new();
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    for name in names {
        let bytes = archive.read(&name).unwrap().unwrap();
        let text = String::from_utf8_lossy(&bytes)
            .replace("name=\"Title and Content\"", "name=\"Other 1\"")
            .replace("name=\"Section Header\"", "name=\"Other 2\"");
        renamed.write_deflated(&name, text.as_bytes()).unwrap();
    }
    let mut context = Context::new(Box::new(PureHost {
        files: BTreeMap::from([("ref.pptx".into(), renamed.finish().unwrap())]),
        ..PureHost::default()
    }));
    let mut options = options.clone();
    options.reference_doc = Some("ref.pptx".into());
    write(&doc, &options, &mut context).unwrap();
    let warnings: Vec<String> = context
        .log()
        .iter()
        .filter_map(|message| match message {
            LogMessage::PowerpointTemplateWarning(text) => Some(text.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        missing_layouts(&warnings),
        ["Section Header", "Title and Content"]
    );
}

#[test]
fn pptx_reference_keeps_the_entries_and_types_that_pandoc_keeps() {
    let doc = Pandoc::default();
    let options = WriterOptions::default();
    let deck = write(&doc, &options, &mut Context::pure()).unwrap();
    let mut archive = Archive::open(&deck, ArchiveLimits::from_limits(&Limits::default())).unwrap();
    let mut reference = ArchiveWriter::new();
    let names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let theme = archive.read("ppt/theme/theme1.xml").unwrap().unwrap();
    for name in names {
        let mut bytes = archive.read(&name).unwrap().unwrap();
        if name == "_rels/.rels" {
            bytes = String::from_utf8(bytes)
                .unwrap()
                .replace(
                    "</Relationships>",
                    "<Relationship Id=\"rId9\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties\" Target=\"docProps/missing.xml\"/></Relationships>",
                )
                .into_bytes();
        }
        reference.write_deflated(&name, &bytes).unwrap();
    }
    for (name, bytes) in [
        ("ppt/theme/theme9.xml", theme.as_slice()),
        ("ppt/media/image1.png", b"png"),
        ("ppt/fonts/font1.fntdata", b"font"),
        ("ppt/foo.xml", b"<a/>"),
        ("x.txt", b"x"),
    ] {
        reference.write_deflated(name, bytes).unwrap();
    }
    let mut context = Context::new(Box::new(PureHost {
        files: BTreeMap::from([("ref.pptx".into(), reference.finish().unwrap())]),
        ..PureHost::default()
    }));
    let mut options = options.clone();
    options.reference_doc = Some("ref.pptx".into());
    let bytes = write(&doc, &options, &mut context).unwrap();
    let mut output = Archive::open(&bytes, ArchiveLimits::from_limits(&Limits::default())).unwrap();
    let names = output.entry_names().join(" ");
    for kept in [
        "ppt/theme/theme9.xml",
        "ppt/media/image1.png",
        "ppt/fonts/font1.fntdata",
    ] {
        assert!(names.contains(kept), "{kept} missing from {names}");
    }
    for dropped in ["ppt/foo.xml", "x.txt", "docProps/missing.xml"] {
        assert!(!names.contains(dropped), "{dropped} kept in {names}");
    }
    let types = String::from_utf8(output.read("[Content_Types].xml").unwrap().unwrap()).unwrap();
    let defaults: Vec<&str> = types
        .split("<Default Extension=\"")
        .skip(1)
        .filter_map(|rest| rest.split_once('"').map(|(extension, _)| extension))
        .collect();
    assert_eq!(defaults, ["xml", "rels", "png", "fntdata"]);
    assert!(types.contains(
        "<Override PartName=\"/ppt/theme/theme9.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\" />"
    ));
}

#[test]
fn pptx_reference_without_a_presentation_is_joined_with_the_default_deck() {
    fn entries(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
        let mut archive =
            Archive::open(bytes, ArchiveLimits::from_limits(&Limits::default())).unwrap();
        let names: Vec<String> = archive
            .entry_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        names
            .into_iter()
            .filter(|name| name != "docProps/core.xml")
            .map(|name| {
                let bytes = archive.read(&name).unwrap().unwrap();
                (name, bytes)
            })
            .collect()
    }
    let mut doc = Pandoc::default();
    doc.meta
        .insert("title", MetaValue::MetaString("Title".into()));
    doc.blocks.push(Block::header(
        1,
        Attr::default(),
        vec![Inline::Str("One".into())],
    ));
    let options = WriterOptions::default();
    let deck = write(&doc, &options, &mut Context::pure()).unwrap();
    let root_rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="ppt/presentation.xml" /></Relationships>"#
    );
    let theme =
        format!(r#"<a:theme xmlns:a="{A}" name="Reference Theme"><a:themeElements /></a:theme>"#);
    let references = [
        ("rels.pptx", zipped(&[("_rels/.rels", &root_rels)])),
        (
            "theme.pptx",
            zipped(&[
                ("_rels/.rels", &root_rels),
                ("ppt/theme/theme1.xml", &theme),
            ]),
        ),
        ("empty.pptx", zipped(&[])),
    ];
    let mut files = BTreeMap::from([("data/reference.pptx".into(), deck)]);
    files.extend(
        references
            .iter()
            .map(|(name, bytes)| ((*name).into(), bytes.clone())),
    );
    let mut context = Context::new(Box::new(PureHost {
        files,
        ..PureHost::default()
    }));
    context.state.user_data_dir = Some("data".into());
    let expected = entries(&write(&doc, &options, &mut context).unwrap());
    for (name, _) in &references {
        let mut options = options.clone();
        options.reference_doc = Some((*name).into());
        let before = context.log().len();
        let bytes =
            write(&doc, &options, &mut context).unwrap_or_else(|error| panic!("{name}: {error}"));
        let warnings: Vec<_> = context.log()[before..]
            .iter()
            .filter_map(|message| match message {
                LogMessage::PowerpointTemplateWarning(text) => Some(text.to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(missing_layouts(&warnings), PANDOC_LAYOUT_ORDER, "{name}");
        let mut output = entries(&bytes);
        if *name == "theme.pptx" {
            assert_eq!(
                output.remove("ppt/theme/theme1.xml").unwrap(),
                theme.as_bytes(),
                "{name}"
            );
            let mut expected = expected.clone();
            expected.remove("ppt/theme/theme1.xml");
            assert_eq!(output, expected, "{name}");
        } else {
            assert_eq!(output, expected, "{name}");
        }
    }

    let mut context = Context::new(Box::new(PureHost {
        files: references
            .iter()
            .map(|(name, bytes)| ((*name).into(), bytes.clone()))
            .collect(),
        ..PureHost::default()
    }));
    let mut options = options.clone();
    options.reference_doc = Some("theme.pptx".into());
    let bytes = write(&doc, &options, &mut context).unwrap();
    assert_eq!(entries(&bytes)["ppt/theme/theme1.xml"], theme.as_bytes());
}

#[test]
fn pptx_reference_skips_unsafe_zip_entries() {
    let mut doc = Pandoc::default();
    doc.blocks.push(para("Slide body"));
    let mut options = WriterOptions::default();
    let original = write(&doc, &options, &mut Context::pure()).unwrap();
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&original, limits).unwrap();
    let mut reference = ArchiveWriter::new();
    for name in archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        let bytes = archive.read(&name).unwrap().unwrap();
        reference.write_stored(&name, &bytes).unwrap();
    }
    let unsafe_names = [
        "../outside.txt",
        "/absolute.txt",
        "C:drive.txt",
        "ppt//bad.txt",
    ];
    for name in unsafe_names {
        reference.write_stored(name, b"unsafe").unwrap();
    }
    reference
        .write_stored("ppt/media/image9.txt", b"safe")
        .unwrap();
    let host = PureHost {
        files: BTreeMap::from([("reference.pptx".into(), reference.finish().unwrap())]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    options.reference_doc = Some("reference.pptx".into());
    let output = write(&doc, &options, &mut context).unwrap();
    let mut result = Archive::open(&output, limits).unwrap();
    assert_eq!(
        result.read("ppt/media/image9.txt").unwrap().unwrap(),
        b"safe"
    );
    for name in unsafe_names {
        assert!(!result.contains(name), "{name}");
    }
}

#[test]
fn pptx_charges_only_generated_cells() {
    let mut table = weavon_ast::Table {
        head: TableHead {
            rows: vec![
                Row {
                    cells: vec![Cell::default(); 2],
                    ..Row::default()
                };
                2
            ],
            ..TableHead::default()
        },
        ..weavon_ast::Table::default()
    };
    let mut context = Context::pure();
    context.limits.max_table_cells = 0;
    let options = WriterOptions::default();
    let document = |table| Pandoc {
        blocks: vec![Block::Table(Box::new(table))],
        ..Pandoc::default()
    };
    let bytes = write(&document(table.clone()), &options, &mut context).unwrap();
    let doc = read("pptx", &bytes, &mut context).unwrap();
    let [Block::Header(..), Block::Table(dense)] = doc.blocks.as_slice() else {
        panic!("table")
    };
    assert_eq!(dense.head.rows[0].cells.len(), 2);
    assert_eq!(dense.bodies[0].body[0].cells.len(), 2);

    table.head.rows[0].cells = vec![Cell {
        col_span: 2,
        row_span: 2,
        ..Cell::default()
    }];
    table.head.rows[1].cells.truncate(1);
    let doc = document(table);
    context.limits.max_table_cells = 2;
    assert!(
        write(&doc, &options, &mut context)
            .unwrap_err()
            .to_string()
            .contains("cell limit")
    );
    context.limits.max_table_cells = 3;
    let bytes = write(&doc, &options, &mut context).unwrap();

    let mut pkg = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let mut output = ArchiveWriter::new();
    for name in pkg
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        let mut bytes = pkg.read(&name).unwrap().unwrap();
        if name == "ppt/slides/slide1.xml" {
            let slide = std::str::from_utf8(&bytes).unwrap();
            let (before, after) = slide.split_once("<a:tc>").unwrap();
            let (_, after) = after.split_once("</a:tc>").unwrap();
            bytes = format!("{before}{after}").into_bytes();
        }
        output.write_deflated(&name, &bytes).unwrap();
    }
    let bytes = output.finish().unwrap();
    context.limits.max_table_cells = 0;
    assert!(
        read("pptx", &bytes, &mut context)
            .unwrap_err()
            .to_string()
            .contains("cell limit")
    );
    context.limits.max_table_cells = 1;
    assert!(read("pptx", &bytes, &mut context).is_ok());
}

#[test]
fn pptx_highlights_code_with_the_selected_style() {
    let doc = Pandoc {
        blocks: vec![Block::code_block(
            Attr::new("", vec!["python".into()], vec![]),
            "def f():\n    return 2".into(),
        )],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    let slide = |options: &WriterOptions| {
        let mut context = Context::pure();
        let bytes = write(&doc, options, &mut context).unwrap();
        let mut archive =
            Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
        String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap()
    };
    let pygments = slide(&options);
    assert!(pygments.contains(r#"<a:pPr lvl="0" indent="0"><a:buNone />"#));
    assert!(pygments.contains(r#"<a:rPr b="1"><a:solidFill><a:srgbClr val="007020" /></a:solidFill><a:latin typeface="Courier" /></a:rPr><a:t>def</a:t>"#));
    assert!(pygments.contains("<a:br />"));
    options.highlight_method = HighlightMethod::Style("monochrome".into());
    assert_ne!(slide(&options), pygments);
    options.highlight_method = HighlightMethod::None;
    let plain = slide(&options);
    assert!(!plain.contains("srgbClr"));
    assert!(plain.contains("<a:t>def f():\n    return 2</a:t>"));
}

#[test]
fn pptx_master_styles_and_ordered_list_indents() {
    let doc = Pandoc {
        blocks: vec![Block::ordered_list(
            ListAttributes::default(),
            vec![vec![
                para("Outer"),
                Block::ordered_list(
                    ListAttributes {
                        start: 4,
                        ..ListAttributes::default()
                    },
                    vec![vec![para("Inner")]],
                ),
            ]],
        )],
        ..Pandoc::default()
    };
    let mut context = Context::pure();
    let bytes = write(&doc, &WriterOptions::default(), &mut context).unwrap();
    let mut pkg = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let master = part(&mut pkg, "ppt/slideMasters/slideMaster1.xml");
    let styles = master.root.child(P, "txStyles").unwrap();
    assert!(styles.child(P, "titleStyle").is_some());
    assert!(styles.child(P, "otherStyle").is_some());
    let body = styles.child(P, "bodyStyle").unwrap();
    for level in 1..=9 {
        let para = body.child(A, &format!("lvl{level}pPr")).unwrap();
        assert_eq!(
            para.attr_unqualified("marL")
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            342_900 * level
        );
        assert_eq!(para.attr_unqualified("indent"), Some("-285750"));
        assert!(para.child(A, "buChar").is_some());
    }
    let main = "ppt/presentation.xml";
    let rels = parse_relationships(&part(&mut pkg, "ppt/_rels/presentation.xml.rels"));
    let types = part(&mut pkg, "[Content_Types].xml");
    for kind in ["presProps", "viewProps", "tableStyles"] {
        let rel = rels.iter().find(|rel| rel.kind.ends_with(kind)).unwrap();
        let path = resolve_target(main, &rel.target).unwrap();
        assert!(pkg.contains(&path));
        assert!(
            types
                .root
                .elements()
                .any(|node| node.attr_unqualified("PartName") == Some(&format!("/{path}")))
        );
    }
    let theme = part(&mut pkg, "ppt/theme/theme1.xml");
    assert_eq!(theme.root.attr_unqualified("name"), Some("Weavon"));
    let slide = String::from_utf8(pkg.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    assert!(slide.contains(
        r#"<a:pPr lvl="0" indent="-342900" marL="342900"><a:buAutoNum type="arabicPeriod" />"#
    ));
    assert!(slide.contains(r#"<a:pPr lvl="1" indent="-342900" marL="685800"><a:buAutoNum type="arabicPeriod" startAt="4" />"#));
}

#[test]
fn pptx_falls_back_to_the_missing_named_layout() {
    let mut context = Context::pure();
    let doc = Pandoc {
        blocks: vec![header(1, "Section"), header(2, "Content"), para("Text")],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    options.slide_level = Some(2);
    let bytes = write(&doc, &options, &mut context).unwrap();
    let mut package = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let mut modified = ArchiveWriter::new();
    for name in package
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    {
        let bytes = package.read(&name).unwrap().unwrap();
        if name.starts_with("ppt/slideLayouts/slideLayout") {
            let xml = std::str::from_utf8(&bytes)
                .unwrap()
                .replace("Section Header", "Former Section Header");
            modified.write_deflated(&name, xml.as_bytes()).unwrap();
        } else {
            modified.write_deflated(&name, &bytes).unwrap();
        }
    }
    let host = PureHost {
        files: BTreeMap::from([
            ("ref.pptx".into(), modified.finish().unwrap()),
            ("bad.pptx".into(), b"invalid ZIP".to_vec()),
        ]),
        ..PureHost::default()
    };
    let mut context = Context::new(Box::new(host));
    options.reference_doc = Some("bad.pptx".into());
    let error = write(&doc, &options, &mut context).unwrap_err();
    assert_eq!(error.exit_code(), 64);
    assert_eq!(
        error.to_string(),
        "Could not parse reference-doc \"bad.pptx\": Did not find end of central directory signature"
    );
    options.reference_doc = Some("ref.pptx".into());
    let bytes = write(&doc, &options, &mut context).unwrap();
    assert!(
        matches!(context.log(), [LogMessage::PowerpointTemplateWarning(message)] if message == "Couldn't find layout named \"Section Header\" in provided reference doc. Falling back to the default included with pandoc.")
    );
    let mut package = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let slide = "ppt/slides/slide1.xml";
    let rels = parse_relationships(&part(&mut package, "ppt/slides/_rels/slide1.xml.rels"));
    let layout = resolve_target(slide, &rels[0].target).unwrap();
    let layout_xml = part(&mut package, &layout);
    assert_eq!(
        layout_xml
            .root
            .child(P, "cSld")
            .unwrap()
            .attr_unqualified("name"),
        Some("Section Header")
    );
    let rels = parse_relationships(&part(
        &mut package,
        &weavon_archive::opc::rels_part_for(&layout),
    ));
    let master = resolve_target(&layout, &rels[0].target).unwrap();
    assert!(
        part(&mut package, &master)
            .root
            .child(P, "txStyles")
            .is_some()
    );
    let rels = parse_relationships(&part(&mut package, "ppt/_rels/presentation.xml.rels"));
    assert!(rels.iter().any(
        |rel| resolve_target("ppt/presentation.xml", &rel.target).as_deref() == Some(&master)
    ));
}

#[test]
fn pptx_toc_handles_minimum_heading_level_and_keeps_column_notes() {
    let class = |name: &str| Attr::new("", vec![name.into()], vec![]);
    let doc = Pandoc {
        blocks: vec![
            header(i64::MIN, "Minimum level"),
            para("Before columns"),
            Block::div(
                class("columns"),
                vec![Block::div(
                    class("column"),
                    vec![
                        Block::div(class("notes"), vec![para("Column notes")]),
                        para("Column text"),
                    ],
                )],
            ),
        ],
        ..Pandoc::default()
    };
    let mut options = WriterOptions::default();
    options.table_of_contents = true;
    options.slide_level = Some(2);
    let mut context = Context::pure();
    let bytes = write(&doc, &options, &mut context).unwrap();
    let mut package = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let toc = String::from_utf8(package.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    assert!(toc.contains(r#"<a:pPr lvl="0" />"#));
    assert!(toc.contains("Minimum level"));
    assert!(!toc.contains(">Notes<"));
    let notes = String::from_utf8(
        package
            .read("ppt/notesSlides/notesSlide1.xml")
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert!(notes.contains("Column notes"));
}

#[test]
fn pptx_reference_orders_manifest_and_presentation_relationships() {
    let doc = Pandoc {
        blocks: vec![
            header(1, "First"),
            para("Text"),
            header(1, "Second"),
            para("Text"),
        ],
        ..Pandoc::default()
    };
    let bytes = write_with_reference(&doc);
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&bytes, limits).unwrap();
    let rels = parse_relationships(&part(&mut archive, "ppt/_rels/presentation.xml.rels"));
    let pairs: Vec<_> = rels
        .iter()
        .map(|rel| (rel.id.as_str(), rel.target.as_str()))
        .collect();
    assert_eq!(
        pairs,
        [
            ("rId2", "slides/slide1.xml"),
            ("rId3", "slides/slide2.xml"),
            ("rId1", "slideMasters/slideMaster1.xml"),
            ("rId4", "presProps.xml"),
            ("rId5", "viewProps.xml"),
            ("rId6", "tableStyles.xml"),
        ]
    );
    let manifest = part(&mut archive, "[Content_Types].xml");
    let paths: Vec<_> = manifest
        .root
        .elements()
        .filter_map(|el| el.attr_unqualified("PartName"))
        .collect();
    assert_eq!(paths[0], "/docProps/app.xml");
    assert_eq!(paths[1], "/ppt/slideLayouts/slideLayout7.xml");
    assert_eq!(paths[7], "/ppt/slideLayouts/slideLayout1.xml");
    assert_eq!(
        &paths[paths.len() - 6..],
        [
            "/docProps/core.xml",
            "/docProps/custom.xml",
            "/ppt/presentation.xml",
            "/ppt/viewProps.xml",
            "/ppt/slides/slide1.xml",
            "/ppt/slides/slide2.xml",
        ]
    );
}

#[test]
fn pptx_reference_serializes_the_master_and_presentation_xml() {
    let doc = Pandoc {
        blocks: vec![para("Body")],
        ..Pandoc::default()
    };
    let bytes = write_with_reference(&doc);
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&bytes, limits).unwrap();
    for path in [
        "ppt/presentation.xml",
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        "ppt/viewProps.xml",
    ] {
        let xml = String::from_utf8(archive.read(path).unwrap().unwrap()).unwrap();
        assert!(xml.starts_with(r#"<?xml version="1.0" encoding="UTF-8"?>"#));
        assert!(!xml.replace(" />", "").contains("/>"));
    }
    let main = part(&mut archive, "ppt/presentation.xml");
    let slides = main.root.child(P, "sldIdLst").unwrap();
    assert!(slides.ns_decls.is_empty());
    assert_eq!(
        slides.child(P, "sldId").unwrap().attr(R, "id"),
        Some("rId2")
    );
}

#[test]
fn pptx_reference_uses_layout_placeholders_and_formats_body_headings() {
    let doc = Pandoc {
        blocks: vec![
            header(1, "Title"),
            para("Body"),
            header(2, "Heading"),
            para("More"),
        ],
        ..Pandoc::default()
    };
    let bytes = write_with_reference(&doc);
    let limits = ArchiveLimits::from_limits(&Limits::default());
    let mut archive = Archive::open(&bytes, limits).unwrap();
    let slide = String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    assert!(slide.contains(&format!(
        r#"<p:sld xmlns:a="{A}" xmlns:r="{R}" xmlns:p="{P}">"#
    )));
    assert!(slide.contains(r#"<p:ph type="title" idx="0" />"#));
    assert!(slide.contains(r#"<p:cNvPr id="27" name="Body &amp; Content" />"#));
    assert!(slide.contains(r#"<p:ph type="obj" idx="1" /></p:nvPr></p:nvSpPr><p:spPr />"#));
    assert!(slide.contains(r#"<a:spcBef><a:spcPts val="3000" /></a:spcBef>"#));
    assert!(slide.contains(r#"<a:rPr b="1" /><a:t>Heading</a:t>"#));
    assert!(!slide.contains(" sz="));
    assert!(!slide.contains("clrMapOvr"));
}

#[test]
fn pptx_source_date_epoch_gives_byte_identical_archives() {
    use weavon_core::CompatMode;

    let doc = Pandoc {
        blocks: vec![header(1, "Same"), para("bytes")],
        ..Pandoc::default()
    };
    let options = WriterOptions::default();
    let mut first = clock_context(CompatMode::Native, 1_000, None);
    first.set_source_date_epoch(Some(1_700_000_000));
    let mut second = clock_context(CompatMode::Native, 2_000_000, None);
    second.set_source_date_epoch(Some(1_700_000_000));
    let pptx = write(&doc, &options, &mut first).unwrap();
    assert_eq!(write(&doc, &options, &mut second).unwrap(), pptx);
    let core = core_xml(&pptx);
    assert!(core.contains(
        r#"<dcterms:created xsi:type="dcterms:W3CDTF">2023-11-14T22:13:20Z</dcterms:created>"#
    ));
    assert!(core.contains(
        r#"<dcterms:modified xsi:type="dcterms:W3CDTF">2023-11-14T22:13:20Z</dcterms:modified>"#
    ));

    // In native mode the host variable gives the same fixed time.
    for seconds in [5, 86_400 * 900] {
        let mut context = clock_context(CompatMode::Native, seconds, Some("1700000000"));
        assert_eq!(write(&doc, &options, &mut context).unwrap(), pptx);
    }

    // The fixed time of the context comes before the host variable.
    let mut pinned = clock_context(CompatMode::Native, 5, Some("1700000000"));
    pinned.set_source_date_epoch(Some(0));
    let pinned = write(&doc, &options, &mut pinned).unwrap();
    assert!(core_xml(&pinned).contains("1970-01-01T00:00:00Z"));

    // With no fixed time, the host clock gives the time.
    let unpinned = |seconds| {
        let mut context = clock_context(CompatMode::Native, seconds, None);
        write(&doc, &options, &mut context).unwrap()
    };
    assert_ne!(unpinned(0), unpinned(86_400 * 400));
}

#[test]
fn pptx_compat_mode_reads_source_date_epoch_as_before() {
    use weavon_core::CompatMode;

    let doc = Pandoc {
        blocks: vec![para("x")],
        ..Pandoc::default()
    };
    let options = WriterOptions::default();
    let mut first = clock_context(CompatMode::Pandoc3_14, 1, Some("86400"));
    let mut second = clock_context(CompatMode::Pandoc3_14, 2, Some("86400"));
    let pptx = write(&doc, &options, &mut first).unwrap();
    assert_eq!(write(&doc, &options, &mut second).unwrap(), pptx);
    assert!(core_xml(&pptx).contains("1970-01-02T00:00:00Z"));
}

#[test]
fn pptx_native_reads_nested_group_shapes() {
    let group_props = r#"<p:nvGrpSpPr><p:cNvPr id="9" name="G" /></p:nvGrpSpPr><p:grpSpPr />"#;
    let tree = format!(
        "{}<p:grpSp>{group_props}{}<p:grpSp>{group_props}{}</p:grpSp></p:grpSp>{}",
        text_shape("before"),
        text_shape("outer"),
        text_shape("inner"),
        text_shape("after"),
    );
    let bytes = grouped_pptx(&tree);
    let doc = read("pptx", &bytes, &mut native()).unwrap();
    assert_eq!(
        doc.blocks,
        [
            untitled_slide_heading(),
            para("before"),
            para("outer"),
            para("inner"),
            para("after"),
        ]
    );
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compat mode also reads group shapes.
    let doc = read("pptx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(
        doc.blocks,
        [
            compat_untitled_slide_heading(),
            para("before"),
            para("outer"),
            para("inner"),
            para("after"),
        ]
    );
}

#[test]
fn pptx_native_reads_deep_group_shapes_on_two_mib_stack() {
    on_small_stack(|| {
        let mut context = native();
        context.limits.max_nesting_depth = 2100;
        let tree = format!(
            "{}{}{}",
            "<p:grpSp>".repeat(2000),
            text_shape("deep"),
            "</p:grpSp>".repeat(2000)
        );
        let doc = read("pptx", &grouped_pptx(&tree), &mut context).unwrap();
        assert_eq!(doc.blocks, [untitled_slide_heading(), para("deep")]);
    });
}

#[test]
fn pptx_reference_keeps_the_notes_master_only_for_speaker_notes() {
    let with_notes = Pandoc {
        blocks: vec![
            header(1, "Chapter"),
            para("Body"),
            Block::div(
                Attr::new("", vec!["notes".into()], vec![]),
                vec![para("Speaker notes")],
            ),
        ],
        ..Pandoc::default()
    };
    let reference = write(&with_notes, &WriterOptions::default(), &mut Context::pure()).unwrap();
    let mut context = Context::new(Box::new(PureHost {
        files: [("reference.pptx".into(), reference)].into(),
        ..PureHost::default()
    }));
    let mut options = WriterOptions::default();
    options.reference_doc = Some("reference.pptx".into());
    let mut no_notes = Pandoc {
        blocks: vec![para("Body")],
        ..Pandoc::default()
    };
    no_notes
        .meta
        .insert("date", MetaValue::MetaString("2023-11-14".into()));
    for (doc, keep_notes) in [(&no_notes, false), (&with_notes, true)] {
        let bytes = write(doc, &options, &mut context).unwrap();
        let mut archive = Archive::open(&bytes, ArchiveLimits::default()).unwrap();
        assert_eq!(
            archive.contains("ppt/notesMasters/notesMaster1.xml"),
            keep_notes
        );
        assert_eq!(
            archive.contains("ppt/notesMasters/_rels/notesMaster1.xml.rels"),
            keep_notes
        );
        let main = part(&mut archive, "ppt/presentation.xml");
        assert_eq!(main.root.child(P, "notesMasterIdLst").is_some(), keep_notes);
        let rels = parse_relationships(&part(&mut archive, "ppt/_rels/presentation.xml.rels"));
        assert_eq!(
            rels.iter().any(|rel| rel.kind.ends_with("/notesMaster")),
            keep_notes
        );
        if !keep_notes {
            let slide =
                String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
            assert!(slide.contains(r#"<a:pPr lvl="0" indent="0" marL="0"><a:buNone /></a:pPr>"#));
            assert!(slide.contains("<a:t>2023-11-14</a:t>"));
        }
    }
}

#[test]
fn native_pptx_round_trip_preserves_layout_notes_columns_and_merges() {
    let source = native_presentation();
    let mut ctx = shadow_context();
    let doc = read("pptx", &source, &mut ctx).unwrap();
    let original = pptx_parts(&source);
    let shadow = ctx.office_shadow.as_ref().unwrap();
    assert_eq!(shadow.family, weavon_core::OfficeFamily::Pptx);
    assert_eq!(shadow.slides.len(), 3);
    assert_eq!(
        shadow.slides[0].layout_name.as_deref(),
        Some("Custom Split")
    );
    assert!(
        pptx_xml(&original, shadow.slides[0].notes_path.as_deref().unwrap())
            .contains("Speaker notes")
    );
    let Block::Header(heading) = &doc.blocks[0] else {
        panic!("Expected a slide heading");
    };
    assert_eq!(heading.1.get("layout"), Some("Custom Split"));
    let Block::Div(columns) = &doc.blocks[1] else {
        panic!("Expected columns");
    };
    assert!(columns.0.has_class("columns"));
    assert_eq!(columns.1.len(), 2);
    let Block::Div(notes) = &doc.blocks[2] else {
        panic!("Expected notes");
    };
    assert!(notes.0.has_class("notes"));
    let Block::Div(columns) = &doc.blocks[4] else {
        panic!("Expected columns");
    };
    assert_eq!(columns.1.len(), 3);
    let Block::Table(table) = &doc.blocks[6] else {
        panic!("Expected a table");
    };
    assert_eq!(table.head.rows[0].cells[0].col_span, 2);
    assert_eq!(table.head.rows[0].cells[0].row_span, 2);
    let table_xml = pptx_xml(&original, "ppt/slides/slide3.xml");
    for marker in [
        r#"gridSpan="2""#,
        r#"rowSpan="2""#,
        r#"hMerge="1""#,
        r#"vMerge="1""#,
    ] {
        assert!(table_xml.contains(marker), "{marker}");
    }
    let output = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    assert_eq!(source, output);
}

#[test]
fn native_pptx_partial_edit_selects_the_named_layout_and_replays_other_slides() {
    let source = native_presentation();
    let original = pptx_parts(&source);
    let mut ctx = shadow_context();
    let mut doc = read("pptx", &source, &mut ctx).unwrap();
    let layout_path = ctx.office_shadow.as_ref().unwrap().slides[0]
        .layout_path
        .clone()
        .unwrap();
    let Block::Header(heading) = &mut doc.blocks[0] else {
        panic!("Expected a heading");
    };
    heading.2 = vec![Inline::Str("Edited slide".into())];
    heading.1.attributes[0].1 = "custom split".into();
    let output = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    let changed = pptx_parts(&output);
    let first = pptx_xml(&changed, "ppt/slides/slide1.xml");
    assert!(first.contains("Edited slide"));
    assert_ne!(
        changed["ppt/slides/slide1.xml"],
        original["ppt/slides/slide1.xml"]
    );
    let rels = pptx_xml(&changed, "ppt/slides/_rels/slide1.xml.rels");
    assert!(rels.contains(layout_path.rsplit('/').next().unwrap()));
    for (path, bytes) in &original {
        if [
            "ppt/slideMasters/",
            "ppt/slideLayouts/",
            "ppt/theme/",
            "ppt/notesMasters/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix))
            || matches!(
                path.as_str(),
                "ppt/slides/slide2.xml" | "ppt/slides/slide3.xml"
            )
        {
            assert_eq!(&changed[path], bytes, "{path}");
        }
    }
    let mut reread = shadow_context();
    let _ = read("pptx", &output, &mut reread).unwrap();
    assert_eq!(
        reread.office_shadow.as_ref().unwrap().slides[0]
            .layout_name
            .as_deref(),
        Some("Custom Split")
    );
    assert!(
        pptx_xml(
            &changed,
            reread.office_shadow.as_ref().unwrap().slides[0]
                .notes_path
                .as_deref()
                .unwrap()
        )
        .contains("Speaker notes")
    );
}

#[test]
fn compat_pptx_read_and_write_do_not_use_the_shadow() {
    let source = native_presentation();
    let mut ctx = Context::pure();
    ctx.set_preserve_office_shadow(true);
    let doc = read("pptx", &source, &mut ctx).unwrap();
    assert!(ctx.office_shadow.is_none());
    let expected = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    let mut other = shadow_context();
    let _ = read("pptx", &source, &mut other).unwrap();
    ctx.office_shadow = other.office_shadow.take();
    let actual = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    assert_eq!(pptx_parts(&expected), pptx_parts(&actual));
}

#[test]
fn pptx_native_mode_rasterizes_svg_to_2x_png_and_compat_keeps_svg() {
    use weavon_archive::media::image_size_and_mime;
    use weavon_core::MediaItem;

    let svg =
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50" viewBox="0 0 100 50">
<defs><filter id="fx"/></defs>
<rect x="2" y="2" width="96" height="46" fill="#0ea5e9" filter="url(#fx)"/>
</svg>"##;

    let slide_with_svg = |title: &str| {
        vec![
            header(1, title),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![Inline::Str("diagram".into())],
                Target::new("media/diagram-1.svg", ""),
            )]),
        ]
    };
    let mut blocks = slide_with_svg("Slide One");
    blocks.extend(slide_with_svg("Slide Two"));
    let doc = Pandoc {
        blocks,
        ..Pandoc::default()
    };

    // Native mode rasterizes SVG once into a 2x PNG (200x100) and reuses it across slides.
    let mut native_ctx = native();
    native_ctx.media.insert(
        "media/diagram-1.svg",
        MediaItem {
            mime_type: "image/svg+xml".into(),
            contents: svg.to_vec(),
        },
    );
    let native_pptx = write(&doc, &WriterOptions::default(), &mut native_ctx).unwrap();
    let parts = pptx_parts(&native_pptx);
    let png_entries: Vec<_> = parts
        .keys()
        .filter(|path| path.starts_with("ppt/media/") && path.ends_with(".png"))
        .cloned()
        .collect();
    assert_eq!(
        png_entries.len(),
        1,
        "expected 1 deduplicated PNG: {png_entries:?}"
    );
    assert!(
        !parts.keys().any(|path| path.ends_with(".svg")),
        "native PPTX should not embed raw SVG when rasterization succeeds"
    );
    let (dims, mime) = image_size_and_mime(&parts[&png_entries[0]], None);
    assert_eq!(mime, Some("image/png"));
    assert_eq!(dims, Some((200, 100)));
    let types = pptx_xml(&parts, "[Content_Types].xml");
    assert!(
        types.contains(&format!(
            "PartName=\"/{}\" ContentType=\"image/png\"",
            png_entries[0]
        )),
        "{types}"
    );
    assert!(
        native_ctx
            .diagnostics()
            .iter()
            .any(|d| d.code == "W_SVG_FEATURE_UNSUPPORTED"),
        "expected W_SVG_FEATURE_UNSUPPORTED, got {:?}",
        native_ctx.diagnostics()
    );

    // Compat mode keeps the original SVG untouched without rasterizing.
    let mut compat_ctx = Context::pure();
    compat_ctx.media.insert(
        "media/diagram-1.svg",
        MediaItem {
            mime_type: "image/svg+xml".into(),
            contents: svg.to_vec(),
        },
    );
    let compat_pptx = write(&doc, &WriterOptions::default(), &mut compat_ctx).unwrap();
    let compat_parts = pptx_parts(&compat_pptx);
    let svg_entry = compat_parts
        .keys()
        .find(|path| path.starts_with("ppt/media/") && path.ends_with(".svg"))
        .cloned()
        .expect("compat PPTX should keep original SVG");
    assert_eq!(compat_parts[&svg_entry], svg);
    assert!(compat_ctx.diagnostics().is_empty());
}

#[test]
fn pptx_shadow_is_opt_in_and_uses_one_archive_budget() {
    let source = native_presentation();
    let mut ctx = native();
    let without = read("pptx", &source, &mut ctx).unwrap();
    assert!(ctx.office_shadow.is_none());

    ctx.set_preserve_office_shadow(true);
    let parts = pptx_parts(&source);
    ctx.limits.max_archive_size = parts.values().map(|part| part.len() as u64).sum();
    let with = read("pptx", &source, &mut ctx).unwrap();
    assert_eq!(with, without);
    assert_eq!(ctx.office_shadow.as_ref().unwrap().package.entries, parts);
}

#[test]
fn pptx_edit_keeps_slide_ids_and_core_properties_and_prunes_sections() {
    const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
    let mut parts = pptx_parts(&native_presentation());
    let main_path = "ppt/presentation.xml";
    let sections = format!(
        concat!(
            r#"<p:extLst><p:ext uri="{{521415D9-36F7-43E2-AB2F-B90AF26B5E84}}"><p14:sectionLst xmlns:p14="{0}">"#,
            r#"<p14:section name="Main" id="{{1C865E1D-7ADE-4A4B-909C-1600DC1F0C2D}}">"#,
            r#"<p14:sldIdLst><p14:sldId id="510"/><p14:sldId id="900"/><p14:sldId id="705"/></p14:sldIdLst>"#,
            "</p14:section></p14:sectionLst></p:ext></p:extLst></p:presentation>",
        ),
        P14
    );
    let main = pptx_xml(&parts, main_path)
        .replace(r#"id="256""#, r#"id="510""#)
        .replace(r#"id="257""#, r#"id="900""#)
        .replace(r#"id="258""#, r#"id="705""#)
        .replace("</p:presentation>", &sections);
    parts.insert(main_path.into(), main.into_bytes());
    let core_path = "docProps/core.xml";
    let core = pptx_xml(&parts, core_path)
        .replace("<dc:title></dc:title>", "<dc:title>Source title</dc:title>")
        .replace(
            "<dc:creator></dc:creator>",
            "<dc:creator>Source author</dc:creator>",
        );
    parts.insert(core_path.into(), core.as_bytes().to_vec());

    let mut zip = ArchiveWriter::new();
    for (path, bytes) in &parts {
        zip.write_deflated(path, bytes).unwrap();
    }
    let mut ctx = shadow_context();
    let mut doc = read("pptx", &zip.finish().unwrap(), &mut ctx).unwrap();
    doc.blocks.drain(3..5);
    doc.blocks
        .extend([header(2, "New slide"), para("New content")]);
    let output = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    let mut zip = Archive::open(&output, ArchiveLimits::default()).unwrap();
    let main = part(&mut zip, main_path);

    let ids = |node: &weavon_archive::xml::XmlElement, ns: &str| {
        node.children_ns(ns, "sldId")
            .map(|slide| {
                slide
                    .attr_unqualified("id")
                    .unwrap()
                    .parse::<u32>()
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(main.root.child(P, "sldIdLst").unwrap(), P),
        [510, 705, 901]
    );
    let section_slides = main
        .root
        .child(P, "extLst")
        .unwrap()
        .child(P, "ext")
        .unwrap()
        .child(P14, "sectionLst")
        .unwrap()
        .child(P14, "section")
        .unwrap()
        .child(P14, "sldIdLst")
        .unwrap();
    assert_eq!(ids(section_slides, P14), [510, 705]);
    assert_eq!(zip.read(core_path).unwrap().unwrap(), core.as_bytes());
    for path in ["ppt/slides/slide1.xml", "ppt/slides/slide3.xml"] {
        assert_eq!(zip.read(path).unwrap().unwrap(), parts[path]);
    }
    assert!(!zip.contains("ppt/slides/slide2.xml"));
}

/// Regression: native mode dropped each shape and table in
/// `mc:AlternateContent` (the wrapper of math), with all its text.
#[test]
fn pptx_native_reads_math_shapes_and_tables() {
    let x_squared = Inline::Math(MathType::InlineMath, "x^{2}".into());
    let table = crate::package::table(
        2,
        [Row {
            cells: vec![
                Cell {
                    content: vec![Block::Plain(vec![x_squared.clone()])],
                    ..Cell::default()
                },
                Cell {
                    content: vec![Block::Plain(words("b"))],
                    ..Cell::default()
                },
            ],
            ..Row::default()
        }],
    );
    let doc = Pandoc {
        blocks: vec![
            header(2, "Math"),
            Block::Para(words("Before math.")),
            Block::Para(vec![Inline::Math(
                MathType::DisplayMath,
                "x^{2} + y^{2} = z^{2}".into(),
            )]),
            Block::Para(words("After math.")),
            header(2, "Table"),
            table,
        ],
        ..Pandoc::default()
    };
    let bytes = write(&doc, &WriterOptions::default(), &mut native()).unwrap();
    let slide = String::from_utf8(pptx_parts(&bytes)["ppt/slides/slide1.xml"].clone()).unwrap();
    assert!(slide.contains("<mc:AlternateContent>"), "{slide}");
    let read_back = read("pptx", &bytes, &mut native()).unwrap();
    assert_eq!(read_back.blocks[1..4], doc.blocks[1..4]);
    let Block::Table(table) = &read_back.blocks[5] else {
        panic!("Expected a table: {:?}", read_back.blocks)
    };
    let cells: Vec<_> = table.bodies[0]
        .body
        .iter()
        .chain(&table.head.rows)
        .flat_map(|row| row.cells.iter().map(|cell| cell.content.clone()))
        .collect();
    assert!(
        cells.contains(&vec![Block::Plain(vec![x_squared])]),
        "{cells:?}"
    );
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compat mode also reads mc:AlternateContent shapes and tables.
    let compat = read("pptx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(compat.blocks.len(), 6, "{:?}", compat.blocks);
}

/// Regression: native mode flattened each run to plain text with a space
/// between runs, and read list items as paragraphs.
#[test]
fn pptx_native_keeps_run_formatting_links_and_lists() {
    let mut first = words("Hello ");
    first.pop();
    first.extend([
        Inline::Emph(words("italic")),
        Inline::Space,
        Inline::Str("and".into()),
        Inline::Space,
        Inline::Strong(words("bold")),
        Inline::Space,
        Inline::code(Attr::default(), "code".into()),
        Inline::Space,
        Inline::Strikeout(words("gone")),
        Inline::Space,
        Inline::link(
            Attr::default(),
            words("a link"),
            Target::new("https://example.com", ""),
        ),
        Inline::Str(".".into()),
    ]);
    let doc = Pandoc {
        blocks: vec![
            header(2, "Formats"),
            Block::Para(first),
            Block::BulletList(vec![
                vec![
                    Block::Plain(words("One")),
                    Block::BulletList(vec![plain_item("Nested item")]),
                ],
                plain_item("Two"),
            ]),
            Block::ordered_list(
                ListAttributes {
                    start: 3,
                    style: weavon_ast::ListNumberStyle::UpperAlpha,
                    delim: weavon_ast::ListNumberDelim::OneParen,
                },
                vec![plain_item("Third"), plain_item("Fourth")],
            ),
        ],
        ..Pandoc::default()
    };
    let bytes = write(&doc, &WriterOptions::default(), &mut native()).unwrap();
    let read_back = read("pptx", &bytes, &mut native()).unwrap();
    assert_eq!(read_back.blocks[1..], doc.blocks[1..]);
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compat mode also preserves run formatting, links, and lists.
    let compat = read("pptx", &bytes, &mut Context::pure()).unwrap();
    assert_eq!(compat.blocks[1..], doc.blocks[1..]);
}

#[test]
fn pptx_native_reads_slide_jump_links_breaks_and_fallbacks() {
    let tree = format!(
        concat!(
            r#"<p:sp><p:txBody><a:p><a:r><a:rPr><a:hlinkClick r:id="self" action="ppaction://hlinksldjump" /></a:rPr><a:t>Back</a:t></a:r>"#,
            r#"<a:br /><a:r><a:rPr baseline="30000" /><a:t>up</a:t></a:r></a:p></p:txBody></p:sp>"#,
            r#"<mc:AlternateContent xmlns:mc="{mc}"><mc:Choice Requires="cx1">{unknown}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#,
        ),
        mc = "http://schemas.openxmlformats.org/markup-compatibility/2006",
        unknown = text_shape("choice"),
        fallback = text_shape("fallback"),
    );
    let mut parts = pptx_parts(&grouped_pptx(&tree));
    let slide = std::str::from_utf8(&parts["ppt/slides/slide1.xml"])
        .unwrap()
        .replace(r#"xmlns:a="#, &format!(r#"xmlns:r="{R}" xmlns:a="#));
    parts.insert("ppt/slides/slide1.xml".into(), slide.into_bytes());
    parts.insert(
        "ppt/slides/_rels/slide1.xml.rels".into(),
        format!(
            r#"<Relationships xmlns="{RELS}"><Relationship Id="self" Type="{R}/slide" Target="slide1.xml" /></Relationships>"#
        )
        .into_bytes(),
    );
    let mut zip = ArchiveWriter::new();
    for (path, bytes) in &parts {
        zip.write_deflated(path, bytes).unwrap();
    }
    let doc = read("pptx", &zip.finish().unwrap(), &mut native()).unwrap();
    assert_eq!(
        doc.blocks[1..],
        [
            Block::Para(vec![
                Inline::link(Attr::default(), words("Back"), Target::new("#slide-1", "")),
                Inline::LineBreak,
                Inline::Superscript(words("up")),
            ]),
            para("fallback"),
        ]
    );
}

#[test]
fn pptx_accepts_undeclared_a14_math_wrapper_in_table_cell() {
    use weavon_ast::MathType;

    // Matches <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->'s slide XML output for `# A\n\n| H |\n|---|\n| $x$ |\n`:
    // `<a14:m>` is emitted inside the table cell without `xmlns:a14` on `<p:sld>`.
    let slide = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
        r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">"#,
        r#"<p:cSld><p:spTree>"#,
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:cNvSpPr/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>"#,
        r#"<p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>A</a:t></a:r></a:p></p:txBody></p:sp>"#,
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="6" name="Table"/><p:cNvGraphicFramePr/><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvGraphicFramePr>"#,
        r#"<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl>"#,
        r#"<a:tblGrid><a:gridCol w="8229600"/></a:tblGrid>"#,
        r#"<a:tr h="0"><a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>H</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc></a:tr>"#,
        r#"<a:tr h="0"><a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>"#,
        r#"<a14:m><m:oMath xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><m:r><m:t>x</m:t></m:r></m:oMath></a14:m>"#,
        r#"</a:p></a:txBody><a:tcPr/></a:tc></a:tr>"#,
        r#"</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
        r#"</p:spTree></p:cSld></p:sld>"#,
    );
    let pres = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<p:presentation xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
        r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">"#,
        r#"<p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#,
    );
    let pres_rels = concat!(
        r#"<?xml version="1.0" encoding="UTF-8"?>"#,
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>"#,
        r#"</Relationships>"#,
    );
    let mut zip = ArchiveWriter::new();
    zip.write_deflated("ppt/presentation.xml", pres.as_bytes())
        .unwrap();
    zip.write_deflated("ppt/_rels/presentation.xml.rels", pres_rels.as_bytes())
        .unwrap();
    zip.write_deflated("ppt/slides/slide1.xml", slide.as_bytes())
        .unwrap();
    let bytes = zip.finish().unwrap();

    for mut ctx in [native(), Context::pure()] {
        let doc = read("pptx", &bytes, &mut ctx).unwrap();
        let [Block::Header(h), Block::Table(table)] = doc.blocks.as_slice() else {
            panic!("expected slide header + table, got: {:?}", doc.blocks);
        };
        assert_eq!(h.2, vec![Inline::Str("A".into())]);
        assert_eq!(
            table.head.rows[0].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("H".into())])]
        );
        assert_eq!(
            table.bodies[0].body[0].cells[0].content,
            vec![Block::Plain(vec![Inline::Math(
                MathType::InlineMath,
                "x".into()
            )])]
        );
    }
}

#[test]
fn pptx_native_mode_reused_svg_targets_rasterized_png_on_every_slide() {
    use weavon_core::MediaItem;

    let svg =
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 80 40">
<rect x="0" y="0" width="80" height="40" fill="#0ea5e9"/>
</svg>"##;

    let slide_with_svg = |title: &str, src: &str| {
        vec![
            header(1, title),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![Inline::Str("diagram".into())],
                Target::new(src, ""),
            )]),
        ]
    };

    let mut blocks = slide_with_svg("Slide One", "media/diagram-1.svg");
    blocks.extend(slide_with_svg("Slide Two", "media/diagram-1.svg"));
    blocks.extend(slide_with_svg("Slide Three", "media/diagram-copy.svg"));
    let doc = Pandoc {
        blocks,
        ..Pandoc::default()
    };

    let mut ctx = native();
    for path in ["media/diagram-1.svg", "media/diagram-copy.svg"] {
        ctx.media.insert(
            path,
            MediaItem {
                mime_type: "image/svg+xml".into(),
                contents: svg.to_vec(),
            },
        );
    }

    let bytes = write(&doc, &WriterOptions::default(), &mut ctx).unwrap();
    let parts = pptx_parts(&bytes);
    let png_entries: Vec<_> = parts
        .keys()
        .filter(|path| path.starts_with("ppt/media/") && path.ends_with(".png"))
        .cloned()
        .collect();
    assert_eq!(png_entries.len(), 1, "expected 1 PNG: {png_entries:?}");
    let expected_target = png_entries[0].replace("ppt/media/", "../media/");

    for slide_num in 1..=3 {
        let rels_path = format!("ppt/slides/_rels/slide{slide_num}.xml.rels");
        let rels = pptx_xml(&parts, &rels_path);
        assert!(
            rels.contains(&format!("Target=\"{expected_target}\"")),
            "{rels_path} should target {expected_target}, got: {rels}"
        );
        assert!(
            !rels.contains(".svg"),
            "{rels_path} should not target removed .svg part, got: {rels}"
        );
    }

    let roundtrip = read("pptx", &bytes, &mut native()).unwrap();
    assert!(!roundtrip.blocks.is_empty());
}

#[test]
fn pptx_compat_reads_title_breaks_as_spaces_and_keeps_a_trailing_space() {
    let doc = Pandoc {
        blocks: vec![
            Block::header(2, Attr::default(), words("Venn diagram")),
            Block::Para(words("Some text")),
        ],
        ..Pandoc::default()
    };
    let bytes = write(&doc, &WriterOptions::default(), &mut native()).unwrap();
    let mut parts = pptx_parts(&bytes);
    let slide = std::str::from_utf8(&parts["ppt/slides/slide1.xml"])
        .unwrap()
        .replace(
            "<a:t>Venn diagram</a:t></a:r>",
            "<a:t>Venn </a:t></a:r><a:br /><a:r><a:rPr /><a:t>diagram</a:t></a:r>",
        )
        .replace("<a:t>Some text</a:t>", "<a:t>Some text </a:t>");
    assert!(slide.contains("<a:br />") && slide.contains("Some text </a:t>"));
    parts.insert("ppt/slides/slide1.xml".into(), slide.into_bytes());
    let mut zip = ArchiveWriter::new();
    for (path, bytes) in &parts {
        zip.write_deflated(path, bytes).unwrap();
    }
    let read_back = read("pptx", &zip.finish().unwrap(), &mut Context::pure()).unwrap();
    let mut text = words("Some text");
    text.push(Inline::Space);
    assert_eq!(
        read_back.blocks,
        [
            Block::header(
                2,
                Attr::new("slide-1", vec![], vec![]),
                words("Venn diagram")
            ),
            Block::Para(text),
        ]
    );
}

#[test]
fn pptx_native_keeps_first_row_in_body_without_header_row() {
    let row = |label: &str, value: &str| Row {
        cells: [label, value]
            .into_iter()
            .map(|text| Cell {
                content: vec![Block::Plain(words(text))],
                ..Cell::default()
            })
            .collect(),
        ..Row::default()
    };
    let rows = [row("North", "42"), row("South", "17")];
    let doc = Pandoc {
        blocks: vec![Block::Table(Box::new(weavon_ast::Table {
            col_specs: vec![weavon_ast::ColSpec::default(); 2],
            bodies: vec![weavon_ast::TableBody {
                body: rows.to_vec(),
                ..weavon_ast::TableBody::default()
            }],
            ..weavon_ast::Table::default()
        }))],
        ..Pandoc::default()
    };
    let bytes = write(&doc, &WriterOptions::default(), &mut native()).unwrap();
    let mut parts = pptx_parts(&bytes);
    let path = "ppt/slides/slide1.xml";
    let original = String::from_utf8(parts[path].clone()).unwrap();
    assert!(original.contains(r#" firstRow="0""#));
    for (flag, header) in [
        (r#" firstRow="0""#, false),
        ("", false),
        (r#" firstRow="1""#, true),
    ] {
        let slide = original.replace(r#" firstRow="0""#, flag);
        parts.insert(path.into(), slide.into_bytes());
        let mut zip = ArchiveWriter::new();
        for (path, bytes) in &parts {
            zip.write_deflated(path, bytes).unwrap();
        }
        let bytes = zip.finish().unwrap();
        for (mut context, has_header) in [(native(), header), (Context::pure(), true)] {
            let read_back = read("pptx", &bytes, &mut context).unwrap();
            let Block::Table(table) = &read_back.blocks[1] else {
                panic!("expected table");
            };
            let n = usize::from(has_header);
            assert_eq!(table.head.rows, rows[..n], "header state: {flag:?}");
            assert_eq!(table.bodies[0].body, rows[n..], "header state: {flag:?}");
        }
    }
}

#[test]
fn pptx_compat_drops_the_trailing_space_of_a_table_cell() {
    let row = |a: &str, b: &str| Row {
        cells: [a, b]
            .iter()
            .map(|text| Cell {
                content: vec![Block::Plain(words(text))],
                ..Cell::default()
            })
            .collect(),
        ..Row::default()
    };
    let table = weavon_ast::Table {
        col_specs: vec![weavon_ast::ColSpec::default(); 2],
        head: TableHead {
            rows: vec![row("a", "b")],
            ..TableHead::default()
        },
        bodies: vec![weavon_ast::TableBody {
            body: vec![row("c", "d")],
            ..weavon_ast::TableBody::default()
        }],
        ..weavon_ast::Table::default()
    };
    let doc = Pandoc {
        blocks: vec![Block::Table(Box::new(table))],
        ..Pandoc::default()
    };
    let bytes = write(&doc, &WriterOptions::default(), &mut native()).unwrap();
    let mut parts = pptx_parts(&bytes);
    let slide = std::str::from_utf8(&parts["ppt/slides/slide1.xml"])
        .unwrap()
        .replace("<a:t>c</a:t>", "<a:t>c </a:t>");
    assert!(slide.contains("<a:t>c </a:t>"));
    parts.insert("ppt/slides/slide1.xml".into(), slide.into_bytes());
    let mut zip = ArchiveWriter::new();
    for (path, bytes) in &parts {
        zip.write_deflated(path, bytes).unwrap();
    }
    let read_back = read("pptx", &zip.finish().unwrap(), &mut Context::pure()).unwrap();
    let Block::Table(table) = &read_back.blocks[1] else {
        panic!("expected a table, got {:?}", read_back.blocks);
    };
    assert_eq!(
        table.bodies[0].body[0].cells[0].content,
        [Block::Plain(words("c"))]
    );
}

#[test]
fn pptx_escapes_quotes_in_text_and_in_refused_math() {
    let doc = Pandoc {
        blocks: vec![Block::Para(vec![
            Inline::Str("a\"b'c".into()),
            Inline::Math(MathType::InlineMath, r#"\text{\"{}}"#.into()),
        ])],
        ..Pandoc::default()
    };
    let mut context = Context::pure();
    let bytes = write(&doc, &WriterOptions::default(), &mut context).unwrap();
    let mut archive = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let slide = String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    assert!(slide.contains("a&quot;b&#39;c"), "{slide}");
    assert!(slide.contains(r"$\text{\&quot;{}}$"), "{slide}");
}

#[test]
fn pptx_writes_the_tex_of_refused_math_in_its_own_run() {
    let doc = Pandoc {
        blocks: vec![Block::Para(vec![
            Inline::Str("a".into()),
            Inline::Space,
            Inline::Math(MathType::InlineMath, r"\text{\textbf{x}}".into()),
            Inline::Space,
            Inline::Str("b".into()),
        ])],
        ..Pandoc::default()
    };
    let mut context = Context::pure();
    let bytes = write(&doc, &WriterOptions::default(), &mut context).unwrap();
    let mut archive = Archive::open(&bytes, ArchiveLimits::from_limits(&context.limits)).unwrap();
    let slide = String::from_utf8(archive.read("ppt/slides/slide1.xml").unwrap().unwrap()).unwrap();
    let texts: Vec<&str> = slide
        .split("<a:t>")
        .skip(1)
        .filter_map(|part| part.split_once("</a:t>").map(|(text, _)| text))
        .collect();
    assert!(
        texts
            .windows(3)
            .any(|run| run == ["a ", r"$\text{\textbf{x}}$", " b"]),
        "{texts:?}"
    );
}

#[test]
fn pptx_reader_keeps_picture_alt_text() {
    let source = "chart.svg";
    let alt = Inline::Str("Sales & returns".into());
    let doc = Pandoc {
        blocks: vec![
            header(1, "Report"),
            Block::Para(vec![Inline::image(
                Attr::default(),
                vec![alt.clone()],
                Target::new(source, ""),
            )]),
        ],
        ..Pandoc::default()
    };
    let mut context = native();
    context.media.insert(
        source,
        weavon_core::MediaItem {
            mime_type: "image/svg+xml".into(),
            contents: br#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8"><rect width="12" height="8" /></svg>"#.to_vec(),
        },
    );
    let bytes = write(&doc, &WriterOptions::default(), &mut context).unwrap();
    for mut ctx in [Context::pure(), native()] {
        let slides = read("pptx", &bytes, &mut ctx).unwrap();
        assert!(
            slides.blocks.iter().any(|block| {
                matches!(block, Block::Para(inlines) if inlines.iter().any(|inline|
                matches!(inline, Inline::Image(image) if image.1.as_slice() == std::slice::from_ref(&alt))))
            }),
            "{:?}",
            slides.blocks
        );
    }
}
