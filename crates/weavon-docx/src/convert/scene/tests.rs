use weavon_archive::zip::ArchiveWriter;
use weavon_core::CompatMode;
use weavon_scene::{
    Align, Color, ColorRef, Content, Indent, Orientation, RunKind, SectionKind, SignedLength, Space,
};

use super::*;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn two_section_docx() -> Vec<u8> {
    let root = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{REL}/footer" Target="footer1.xml"/><Relationship Id="rId3" Type="{REL}/theme" Target="theme/theme1.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:asciiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="24"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Indented"><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/></w:pPr><w:rPr><w:rFonts w:eastAsia="SimSun"/><w:color w:val="404040"/></w:rPr></w:style></w:styles>"#
    );
    let document = format!(
        r#"<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Indented"/><w:sectPr><w:footerReference w:type="default" r:id="rId2"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1417" w:right="1134" w:bottom="1134" w:left="1134" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:pPr><w:r><w:t>Quoted</w:t></w:r></w:p><w:p><w:r><w:br w:type="page"/></w:r><w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsiTheme="majorHAnsi"/></w:rPr><w:t>Wide</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:body></w:document>"#
    );
    let footer = format!(
        r#"<w:ftr xmlns:w="{W}"><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:ftr>"#
    );
    let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#.to_owned();
    let mut zip = ArchiveWriter::new();
    for (name, data) in [
        ("_rels/.rels", root),
        ("word/theme/theme1.xml", theme),
        ("word/_rels/document.xml.rels", rels),
        ("word/document.xml", document),
        ("word/styles.xml", styles),
        ("word/footer1.xml", footer),
    ] {
        zip.write_deflated(name, data.as_bytes()).unwrap();
    }
    zip.finish().unwrap()
}

fn read(mode: CompatMode, capture: bool) -> (Pandoc, Option<Arc<SceneDoc>>) {
    let mut context = Context::pure();
    context.set_compat_mode(mode);
    context.set_capture_scene(capture);
    let doc = read_docx(&two_section_docx(), &ReaderOptions::default(), &mut context).unwrap();
    (doc, context.scene.take())
}

fn word(scene: &SceneDoc, index: usize) -> &weavon_scene::WordSection {
    match &scene.sections()[index].kind {
        SectionKind::Word { section } => section,
        _ => panic!("not a Word section"),
    }
}

fn source(scene: &SceneDoc, block: usize) -> ParaId {
    let node = scene.node(scene.node_ix(block).unwrap());
    scene
        .attach_paras(node.attach.as_ref().unwrap())
        .next()
        .unwrap()
}

#[test]
fn a_page_writer_gets_the_sections_and_formats_of_the_source() {
    let (doc, scene) = read(CompatMode::Native, true);
    assert_eq!(doc.blocks.len(), 3);
    let scene = scene.unwrap();
    assert_eq!(scene.sections().len(), 2);
    let first = word(&scene, 0);
    assert_eq!(first.page.size().width.get(), Length::twips(11_906));
    assert_eq!(first.page.margins().top, SignedLength::twips(1417));
    assert_eq!(first.page.margins().left, Length::twips(1134));
    let footer = first.footers.default.unwrap();
    let page_field = scene.story(footer).items().iter().any(|item| match item {
        Content::Para { para } => scene.para(*para).runs.iter().any(|run| {
            matches!(
                run.kind,
                RunKind::FieldBegin {
                    kind: FieldKind::Page,
                    ..
                }
            )
        }),
        _ => false,
    });
    assert!(page_field);
    let second = word(&scene, 1);
    assert_eq!(second.page.orientation(), Orientation::Landscape);
    assert_eq!(second.footers, first.footers, "the footer carries on");

    let title = scene.para(source(&scene, 0));
    let format = scene.para_format(title.format);
    assert_eq!(format.align, Align::Center);
    assert_eq!(
        format.space_after,
        Space::Abs {
            length: Length::twips(160)
        }
    );
    let run = scene.run_format(title.runs[0].format);
    assert_eq!(run.size.get(), Length::half_points(24));

    let quote = scene.para(source(&scene, 1));
    assert_eq!(
        scene.para_format(quote.format).start,
        Indent::Abs {
            length: SignedLength::twips(720)
        }
    );
    let color = scene.run_format(quote.runs[0].format).color;
    assert_eq!(
        color,
        ColorRef::Rgb {
            color: Color::rgb(0x40, 0x40, 0x40)
        }
    );

    let wide = source(&scene, 2);
    assert!(matches!(
        scene.para(wide).runs[0].kind,
        RunKind::Break {
            kind: BreakKind::Page
        }
    ));
    assert_eq!(scene.para_section(wide), scene.section_id(1));
}

#[test]
fn a_run_gets_the_latin_font_of_its_theme_style_or_rfonts() {
    let (_, scene) = read(CompatMode::Native, true);
    let scene = scene.unwrap();
    let font = |block: usize, run: usize| {
        let para = scene.para(source(&scene, block));
        let ascii = scene.run_format(para.runs[run].format).fonts.ascii;
        scene.font(ascii.unwrap()).name.to_string()
    };
    assert_eq!(
        font(0, 0),
        "Calibri",
        "the minor theme font of the defaults"
    );
    assert_eq!(
        font(1, 0),
        "Calibri",
        "an rFonts with no Latin font keeps it"
    );
    assert_eq!(font(2, 1), "Georgia", "w:ascii comes before w:hAnsiTheme");
}

#[test]
fn the_tree_does_not_change_with_the_layout_model() {
    let (with, _) = read(CompatMode::Native, true);
    let (without, none) = read(CompatMode::Native, false);
    assert_eq!(with, without);
    assert!(none.is_none());
    let (compat, scene) = read(CompatMode::Pandoc3_14, true);
    assert!(scene.is_none(), "compat mode makes no layout model");
    assert_eq!(compat.blocks.len(), 3);
}

fn word_docx(body: &str, styles: &str, numbering: &str) -> Vec<u8> {
    let rels = |parts: &[(&str, &str)]| {
        let rels: String = parts
            .iter()
            .map(|(kind, target)| {
                format!(r#"<Relationship Id="{kind}" Type="{REL}/{kind}" Target="{target}"/>"#)
            })
            .collect();
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
        )
    };
    let mut zip = ArchiveWriter::new();
    for (name, data) in [
        (
            "_rels/.rels",
            rels(&[("officeDocument", "word/document.xml")]),
        ),
        (
            "word/_rels/document.xml.rels",
            rels(&[("styles", "styles.xml"), ("numbering", "numbering.xml")]),
        ),
        (
            "word/document.xml",
            format!(r#"<w:document xmlns:w="{W}"><w:body>{body}<w:sectPr/></w:body></w:document>"#),
        ),
        (
            "word/styles.xml",
            format!(r#"<w:styles xmlns:w="{W}">{styles}</w:styles>"#),
        ),
        (
            "word/numbering.xml",
            format!(r#"<w:numbering xmlns:w="{W}">{numbering}</w:numbering>"#),
        ),
    ] {
        zip.write_deflated(name, data.as_bytes()).unwrap();
    }
    zip.finish().unwrap()
}

fn read_word(docx: &[u8]) -> (Pandoc, Arc<SceneDoc>) {
    let mut context = Context::pure();
    context.set_compat_mode(CompatMode::Native);
    context.set_capture_scene(true);
    let doc = read_docx(docx, &ReaderOptions::default(), &mut context).unwrap();
    (doc, context.scene.take().unwrap())
}

fn rgb(r: u8, g: u8, b: u8) -> ColorRef {
    ColorRef::Rgb {
        color: Color::rgb(r, g, b),
    }
}

#[test]
fn a_paragraph_gets_its_borders_and_shading() {
    let line = |side: &str, color: &str| {
        format!(r#"<w:{side} w:val="single" w:sz="8" w:space="4" w:color="{color}"/>"#)
    };
    let styles = format!(
        r#"<w:style w:type="paragraph" w:styleId="Boxed"><w:pPr><w:pBdr>{}{}</w:pBdr><w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/></w:pPr></w:style>"#,
        line("top", "00FF00"),
        line("left", "0000FF"),
    );
    let body = format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Boxed"/><w:pBdr>{}<w:left w:val="nil"/>{}</w:pBdr></w:pPr><w:r><w:t>Boxed</w:t></w:r></w:p>"#,
        line("bottom", "FF0000"),
        line("right", "FF0000"),
    );
    let (_, scene) = read_word(&word_docx(&body, &styles, ""));
    let format = scene.para_format(scene.para(source(&scene, 0)).format);
    let line = |border: Option<weavon_scene::Border>| {
        border.map(|border| (border.width, border.space, border.color))
    };
    let red = Some((Length::eighth_points(8), Length::points(4), rgb(255, 0, 0)));
    let green = Some((Length::eighth_points(8), Length::points(4), rgb(0, 255, 0)));
    let borders = format.borders;
    assert_eq!(line(borders.top), green, "the top border of the style");
    assert_eq!(line(borders.bottom), red);
    assert_eq!(line(borders.end), red);
    assert_eq!(
        borders.start, None,
        "a nil side removes the side of the style"
    );
    let fill = format.shading.map(|shading| shading.fill);
    assert_eq!(fill, Some(rgb(255, 255, 0)));
}

#[test]
fn a_list_paragraph_gets_its_label_and_the_indent_of_its_level() {
    let level = |ilvl: u8, format: &str, text: &str, extra: &str| {
        let left = 720 * (u32::from(ilvl) + 1);
        format!(
            r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/>{extra}<w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        )
    };
    let numbering = [
        r#"<w:abstractNum w:abstractNumId="1">"#.to_owned(),
        level(0, "decimal", "%1.", ""),
        level(1, "lowerRoman", "%1.%2)", r#"<w:suff w:val="space"/>"#),
        level(2, "upperLetter", "%3", ""),
        r#"</w:abstractNum><w:abstractNum w:abstractNumId="2">"#.to_owned(),
        level(
            0,
            "bullet",
            "\u{F0B7}",
            r#"<w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol"/></w:rPr>"#,
        ),
        level(1, "bullet", "o", ""),
        r#"</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num><w:num w:numId="3"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>"#.to_owned(),
    ]
    .concat();
    let item = |num: u8, ilvl: u8, text: &str, ind: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num}"/></w:numPr>{ind}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let body = [
        item(1, 0, "One", ""),
        item(1, 1, "Inner", ""),
        item(1, 1, "Inner two", ""),
        item(1, 2, "Deep", ""),
        item(1, 0, "Two", r#"<w:ind w:left="1080"/>"#),
        item(1, 1, "Inner again", ""),
        item(2, 0, "Dot", ""),
        item(2, 1, "Circle", ""),
        item(3, 0, "Five", ""),
        item(0, 0, "Plain", ""),
    ]
    .concat();
    let (_, scene) = read_word(&word_docx(&body, "", &numbering));
    let paras: Vec<&Paragraph> = scene
        .story(scene.body())
        .items()
        .iter()
        .filter_map(|item| match item {
            Content::Para { para } => Some(scene.para(*para)),
            _ => None,
        })
        .collect();
    let labels: Vec<Option<&str>> = paras
        .iter()
        .map(|para| para.list.as_ref().map(|mark| &*mark.text))
        .collect();
    let expected = [
        "1.", "1.i)", "1.ii)", "A", "2.", "2.i)", "\u{2022}", "o", "5.",
    ];
    let expected: Vec<Option<&str>> = expected.into_iter().map(Some).chain([None]).collect();
    assert_eq!(labels, expected);
    let indents: Vec<(Indent, Indent)> = paras
        .iter()
        .map(|para| {
            let format = scene.para_format(para.format);
            (format.start, format.first_line)
        })
        .collect();
    let abs = |twips| Indent::Abs {
        length: SignedLength::twips(twips),
    };
    assert_eq!(indents[1], (abs(1440), abs(-360)), "the indent of level 1");
    assert_eq!(indents[4], (abs(1080), abs(-360)), "a direct indent wins");
    let mark = paras[1].list.as_ref().unwrap();
    let def = scene.list_def(scene.list(mark.list.list).def);
    let suffix = def.levels[usize::from(mark.list.level.get())].suffix;
    assert_eq!(suffix, weavon_scene::LabelSuffix::Space);
}

fn list_paras(scene: &SceneDoc) -> Vec<(Option<&str>, Indent, Indent)> {
    scene
        .story(scene.body())
        .items()
        .iter()
        .filter_map(|item| match item {
            Content::Para { para } => Some(scene.para(*para)),
            _ => None,
        })
        .map(|para| {
            let format = scene.para_format(para.format);
            let label = para.list.as_ref().map(|mark| &*mark.text);
            (label, format.start, format.first_line)
        })
        .collect()
}

fn abs(twips: i32) -> Indent {
    Indent::Abs {
        length: SignedLength::twips(twips),
    }
}

#[test]
fn numbering_of_a_style_comes_before_the_style_and_direct_numbering_after_it() {
    let numbering = r#"<w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#;
    let styles = r#"<w:style w:type="paragraph" w:styleId="Numbered"><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr><w:ind w:left="1440"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Indented"><w:pPr><w:ind w:left="1440"/></w:pPr></w:style>"#;
    let para = |style: &str, ppr: &str, text: &str| {
        format!(
            r#"<w:p><w:pPr><w:pStyle w:val="{style}"/>{ppr}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let direct = r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#;
    let body = [
        para("Numbered", "", "Style"),
        para("Indented", direct, "Direct"),
        para("Numbered", r#"<w:ind w:left="2160"/>"#, "Own indent"),
    ]
    .concat();
    let (_, scene) = read_word(&word_docx(&body, styles, numbering));
    assert_eq!(
        list_paras(&scene),
        [
            (Some("1."), abs(1440), abs(-360)),
            (Some("2."), abs(720), abs(-360)),
            (Some("3."), abs(2160), abs(-360)),
        ],
        "the style indent wins over its own numbering, a direct numbering wins over the style"
    );
}

#[test]
fn a_legal_level_writes_each_number_of_its_label_in_decimal() {
    let level = |ilvl: u8, format: &str, text: &str, legal: &str| {
        format!(
            r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="1"/><w:numFmt w:val="{format}"/>{legal}<w:lvlText w:val="{text}"/></w:lvl>"#
        )
    };
    let numbering = [
        r#"<w:abstractNum w:abstractNumId="1">"#.to_owned(),
        level(0, "upperRoman", "Article %1", ""),
        level(1, "lowerRoman", "%1.%2", "<w:isLgl/>"),
        level(2, "none", "%1.%2.%3", "<w:isLgl/>"),
        level(3, "lowerLetter", "(%4)", ""),
        r#"</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#.to_owned(),
    ]
    .concat();
    let item = |ilvl: u8| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Text</w:t></w:r></w:p>"#
        )
    };
    let body = [0, 0, 1, 2, 3].map(item).concat();
    let (_, scene) = read_word(&word_docx(&body, "", &numbering));
    let labels: Vec<Option<&str>> = list_paras(&scene)
        .into_iter()
        .map(|(label, ..)| label)
        .collect();
    assert_eq!(
        labels,
        [
            Some("Article I"),
            Some("Article II"),
            Some("2.1"),
            Some("2.1."),
            Some("(a)")
        ],
        "a legal level writes the higher levels and its own level in decimal, and a level of the format none stays empty"
    );
}

#[test]
fn a_document_with_no_default_tab_stop_gets_one_every_half_inch() {
    let (_, scene) = read_word(&word_docx("<w:p/>", "", ""));
    assert_eq!(scene.settings().default_tab, Length::twips(720));
}

#[test]
fn each_block_of_a_table_cell_gets_the_format_of_its_word_paragraph() {
    let para = |ppr: &str, text: &str| {
        format!(r#"<w:p><w:pPr>{ppr}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
    };
    let first = para(
        r#"<w:jc w:val="center"/><w:spacing w:after="240"/>"#,
        "First",
    );
    let second = para(
        r#"<w:jc w:val="right"/><w:spacing w:before="120"/>"#,
        "Second",
    );
    let only = para("", "Only");
    let body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="1800"/></w:tblGrid><w:tr><w:tc>{first}{second}</w:tc><w:tc><w:p/>{only}</w:tc></w:tr></w:tbl>"#
    );
    let (_, scene) = read_word(&word_docx(&body, "", ""));
    let abs = |twips| Space::Abs {
        length: Length::twips(twips),
    };
    let blocks: Vec<_> = scene
        .mirror()
        .iter()
        .filter_map(|node| {
            let Slot::Cell { row, col } = node.slot else {
                return None;
            };
            let para = scene.para(scene.attach_paras(node.attach.as_ref()?).next()?);
            let RunKind::Text { text } = &para.runs.first()?.kind else {
                return None;
            };
            let format = scene.para_format(para.format);
            let place = (row, col, node.index, text.to_string());
            Some((place, format.align, format.space_before, format.space_after))
        })
        .collect();
    let place = |col, index, text: &str| (0, col, index, text.to_owned());
    assert_eq!(
        blocks,
        [
            (place(0, 0, "First"), Align::Center, abs(0), abs(240)),
            (place(0, 1, "Second"), Align::End, abs(120), abs(0)),
            (place(1, 0, "Only"), Align::Start, abs(0), abs(0)),
        ],
        "each block of a cell has its paragraph, and the empty paragraph is left out"
    );
}

#[test]
fn a_paragraph_gets_the_keep_rules_of_its_style_and_its_own() {
    let styles =
        r#"<w:style w:type="paragraph" w:styleId="Kept"><w:pPr><w:keepNext/></w:pPr></w:style>"#;
    let para = |ppr: &str, text: &str| {
        format!(
            r#"<w:p><w:pPr><w:pStyle w:val="Kept"/>{ppr}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let body = [
        para("", "Style"),
        para(r#"<w:keepLines/>"#, "Both"),
        para(r#"<w:keepNext w:val="0"/>"#, "Neither"),
    ]
    .concat();
    let (_, scene) = read_word(&word_docx(&body, styles, ""));
    let keeps: Vec<(bool, bool)> = (0..3)
        .map(|block| {
            let format = scene.para_format(scene.para(source(&scene, block)).format);
            (format.keep_next, format.keep_lines)
        })
        .collect();
    assert_eq!(keeps, [(true, false), (true, true), (false, false)]);
}
