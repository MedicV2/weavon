use std::sync::Arc;

use weavon_scene::tree::{PandocCell, Slot, TreePath};
use weavon_scene::{
    self as scene, Align, Attach, Border, BreakKind, Color, ColorRef, DocSettings, Family,
    FieldKind, FontFace, Indent, LabelSuffix, Length, LevelDef, LineSpacing, ListDef, ListInstance,
    ListLevel, ListMark, ListRef, NonEmpty, Orientation, PageMargins, PageSetup, PageSize,
    ParaFormat, ParaPiece, Paragraph, PositiveLength, Run, RunFormat, RunKind, SceneBuilder,
    SceneDoc, Section, SectionKind, Shading, SignedLength, Space, WordSection,
};

use super::*;

fn twips(n: u32) -> PositiveLength {
    PositiveLength::new(Length::twips(n)).unwrap()
}

fn centred_a4_scene(reader_doc: &Pandoc, page_field: bool) -> SceneDoc {
    let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
    let body = b.body();
    let mut format = ParaFormat::default();
    format.space_after = Space::Abs {
        length: Length::twips(240),
    };
    format.start = Indent::Abs {
        length: SignedLength::twips(1440),
    };
    format.align = Align::Center;
    let format = b.para_format(format).unwrap();
    let mut run = RunFormat::default();
    run.size = PositiveLength::new(Length::half_points(28)).unwrap();
    run.color = ColorRef::Rgb {
        color: Color::rgb(255, 0, 0),
    };
    let run = b.run_format(run).unwrap();
    let mut para = Paragraph::new(format, run);
    para.runs = vec![Run::new(
        RunKind::Text {
            text: "Source text".into(),
        },
        run,
    )];
    let para = b.para(body, para).unwrap();
    let pieces = NonEmpty::one(ParaPiece::new(para, 0..1));
    b.attach(TreePath::top(0), Attach::Paras { pieces })
        .unwrap();
    let mut section = WordSection::default();
    let a4 = PageSize::new(twips(11_906), twips(16_838));
    section.page = PageSetup::new(a4, PageMargins::default(), Orientation::Portrait);
    if page_field {
        let footer = b.footer().unwrap();
        let defaults = b.current_defaults();
        let mut para = Paragraph::new(defaults.para, defaults.run);
        let page = RunKind::FieldBegin {
            instruction: "PAGE".into(),
            kind: FieldKind::Page,
        };
        para.runs = vec![Run::new(page, defaults.run)];
        b.para(footer, para).unwrap();
        section.footers.default = Some(footer);
    }
    let section = Section::new(SectionKind::Word {
        section: Box::new(section),
    });
    b.end_section(section).unwrap();
    b.finish(reader_doc).scene
}

fn render_word(document: &Pandoc, scene: Option<SceneDoc>) -> Vec<u8> {
    let mut context = Context::pure();
    context.set_compat_mode(CompatMode::Native);
    context.scene = scene.map(Arc::new);
    write_embedded_pdf(document, &EmbeddedPdfOptions::default(), &mut context).unwrap()
}

fn media_box(pdf: &[u8]) -> (f64, f64) {
    let body = text(pdf);
    let start = body.find("/MediaBox [0 0 ").unwrap() + 15;
    let mut numbers = body[start..]
        .split([' ', ']'])
        .map(|number| number.parse::<f64>().unwrap());
    (numbers.next().unwrap(), numbers.next().unwrap())
}

#[test]
fn a_word_source_gives_its_page_and_paragraph_format() {
    let reader_doc = doc(&[], vec![para("Source text")]);
    let plain = render_word(&reader_doc, None);
    assert_eq!(media_box(&plain), (612.0, 792.0), "Letter with no source");

    let pdf = render_word(&reader_doc, Some(centred_a4_scene(&reader_doc, false)));
    check_structure(&pdf);
    let (width, height) = media_box(&pdf);
    assert!((width - 595.3).abs() < 0.1 && (height - 841.9).abs() < 0.1);
    let body = text(&pdf);
    assert!(body.contains(" 14 Tf"), "the 14 pt run size");
    assert!(body.contains("1 0 0 rg"), "the red run colour");
}

#[test]
fn an_edited_block_keeps_the_format_of_its_source() {
    let reader_doc = doc(&[], vec![para("Source text")]);
    let filtered = doc(&[], vec![para("Source text with an addition")]);
    let pdf = render_word(&filtered, Some(centred_a4_scene(&reader_doc, false)));
    let body = text(&pdf);
    assert!(body.contains(" 14 Tf") && body.contains("1 0 0 rg"));
}

#[test]
fn a_heading_keeps_the_format_of_its_source() {
    let reader_doc = doc(&[], vec![header(1, "", "Source text")]);
    let pdf = render_word(&reader_doc, Some(centred_a4_scene(&reader_doc, false)));
    let body = text(&pdf);
    assert!(body.contains(" 14 Tf") && body.contains("1 0 0 rg"));
}

#[test]
fn page_numbers_follow_the_footer_of_the_source() {
    let reader_doc = doc(&[], vec![para("Source text")]);
    let numbered = |page_field| {
        let pdf = render_word(&reader_doc, Some(centred_a4_scene(&reader_doc, page_field)));
        text(&pdf).contains("(1) Tj")
    };
    assert!(numbered(true), "a PAGE field keeps the page numbers");
    assert!(!numbered(false), "no PAGE field, no page numbers");
}

fn border(eighths: u32, color: Color) -> Border {
    let mut border = Border::default();
    border.width = Length::eighth_points(eighths);
    border.color = ColorRef::Rgb { color };
    border
}

fn shading(color: Color) -> Shading {
    let mut shading = Shading::default();
    shading.fill = ColorRef::Rgb { color };
    shading
}

/// A Word table with a head row and a body row, and grid columns of 90 pt
/// and 270 pt. With `lines`, each cell has red outer borders of 2 pt and
/// blue inner borders of 1 pt, the first cell is yellow and the last cell
/// is green.
fn word_table_scene(reader_doc: &Pandoc, lines: bool) -> SceneDoc {
    let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
    add_word_table(&mut b, TreePath::top(0), lines);
    b.finish(reader_doc).scene
}

/// Adds the table of [`word_table_scene`] for the tree table at `path`.
fn add_word_table(b: &mut SceneBuilder, path: TreePath, lines: bool) {
    let body = b.body();
    let red = border(16, Color::rgb(255, 0, 0));
    let blue = border(8, Color::rgb(0, 0, 255));
    let mut cells = Vec::new();
    for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let mut cell = scene::Cell::new(row, col);
        if lines {
            let outer = |outer| Some(if outer { red } else { blue });
            let borders = &mut cell.format.borders;
            borders.top = outer(row == 0);
            borders.bottom = outer(row == 1);
            borders.start = outer(col == 0);
            borders.end = outer(col == 1);
            cell.format.shading = match (row, col) {
                (0, 0) => Some(shading(Color::rgb(255, 255, 0))),
                (1, 1) => Some(shading(Color::rgb(0, 255, 0))),
                _ => None,
            };
        }
        cells.push(cell);
    }
    let mut head = scene::Row::default();
    head.header = true;
    let grid = vec![Length::twips(1800), Length::twips(5400)];
    let rows = vec![head, scene::Row::default()];
    let mut format = scene::TableFormat::default();
    format.cell_margins.start = Length::twips(108);
    format.cell_margins.end = Length::twips(108);
    let table = scene::Table::new(grid, rows, cells, format).unwrap();
    let (table, _) = b.table(body, table).unwrap();
    b.attach(path.clone(), Attach::Table { table }).unwrap();
    for word in 0..4 {
        let cell = PandocCell::new(word / 2, word % 2);
        b.attach_cell(path.clone(), cell, word).unwrap();
    }
}

/// The `[x, y, width, height]` of each rectangle that the fill colour `rg`
/// paints.
fn filled_rects(body: &str, rg: &str) -> Vec<[f64; 4]> {
    let op = format!("{rg} rg ");
    body.match_indices(&op)
        .map(|(at, _)| {
            let tokens: Vec<&str> = body[at + op.len()..].split_whitespace().take(6).collect();
            assert_eq!(tokens[4..], ["re", "f"], "a filled rectangle");
            let number = |index: usize| tokens[index].parse::<f64>().unwrap();
            [number(0), number(1), number(2), number(3)]
        })
        .collect()
}

#[test]
fn a_word_table_keeps_its_borders_fills_and_grid_widths() {
    let reader_doc = doc(
        &[],
        vec![table_of(
            vec![vec![para("A1")], vec![para("B1")]],
            vec![vec![vec![para("A2")], vec![para("B2")]]],
        )],
    );
    let pdf = render_word(&reader_doc, Some(word_table_scene(&reader_doc, true)));
    check_structure(&pdf);
    let body = text(&pdf);
    let yellow = filled_rects(&body, "1 1 0");
    let green = filled_rects(&body, "0 1 0");
    assert_eq!(
        (yellow.len(), green.len()),
        (1, 1),
        "one fill for each filled cell"
    );
    let ([x, _, first, _], [green_x, _, second, _]) = (yellow[0], green[0]);
    assert_eq!((first, second), (90.0, 270.0), "the widths of the grid");
    assert_eq!(
        green_x,
        x + 90.0,
        "the second column starts after the first"
    );
    assert!(
        body.contains("q 2 J\n1 0 0 RG 2 w "),
        "a red outer border of 2 pt"
    );
    assert!(
        body.contains("0 0 1 RG 1 w "),
        "a blue inner border of 1 pt"
    );
    assert!(!body.contains("0.8 0.82 0.85 RG"), "no default grid lines");
    assert!(!body.contains("0.92 0.94 0.97 rg"), "no default head fill");

    let plain = render_word(&reader_doc, Some(word_table_scene(&reader_doc, false)));
    let body = text(&plain);
    assert!(
        body.contains("0.8 0.82 0.85 RG"),
        "a table with no lines keeps the grid"
    );
    let head = filled_rects(&body, "0.92 0.94 0.97");
    let widths: Vec<f64> = head.iter().map(|rect| rect[2]).collect();
    assert_eq!(
        widths,
        [90.0, 270.0],
        "the default head fill, in the widths of the grid"
    );
}

/// A body paragraph of a test scene and the tree block that it is the
/// source of.
struct Source {
    runs: Vec<RunKind>,
    format: ParaFormat,
    font: Option<&'static str>,
    path: Option<TreePath>,
    /// The list label, its level and what follows it.
    label: Option<(&'static str, u8, LabelSuffix)>,
}

impl Source {
    fn text(text: &str, path: TreePath) -> Self {
        Self {
            runs: vec![RunKind::Text { text: text.into() }],
            format: ParaFormat::default(),
            font: None,
            path: Some(path),
            label: None,
        }
    }

    /// A paragraph that the reader leaves out of the tree.
    fn blank(runs: Vec<RunKind>) -> Self {
        Self {
            runs,
            format: ParaFormat::default(),
            font: None,
            path: None,
            label: None,
        }
    }

    fn indent(mut self, start: i32, first_line: i32) -> Self {
        let abs = |twips| Indent::Abs {
            length: SignedLength::twips(twips),
        };
        self.format.start = abs(start);
        self.format.first_line = abs(first_line);
        self
    }

    fn after(mut self, twips: u32) -> Self {
        self.format.space_after = Space::Abs {
            length: Length::twips(twips),
        };
        self
    }
}

/// A Word scene with the body paragraphs `sources` in 11 pt text, on a
/// Letter page with one-inch margins.
fn flow_scene(reader_doc: &Pandoc, sources: Vec<Source>) -> SceneDoc {
    let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
    for source in sources {
        add_para(&mut b, source);
    }
    end_scene(b, reader_doc)
}

fn add_para(b: &mut SceneBuilder, source: Source) {
    let body = b.body();
    let mut run = RunFormat::default();
    run.size = PositiveLength::new(Length::half_points(22)).unwrap();
    if let Some(font) = source.font {
        run.fonts.ascii = Some(b.font(FontFace::new(font.into())).unwrap());
    }
    let run = b.run_format(run).unwrap();
    let format = b.para_format(source.format).unwrap();
    let mut para = Paragraph::new(format, run);
    if let Some((text, level, suffix)) = source.label {
        let mut levels = [(); 9].map(|_| LevelDef::new("".into(), run, format));
        levels[usize::from(level)].suffix = suffix;
        let def = b.list_def(ListDef::new(levels)).unwrap();
        let list = b.list(ListInstance::new(def)).unwrap();
        let level = ListLevel::new(level).unwrap();
        para.list = Some(ListMark::new(ListRef::new(list, level), text.into()));
    }
    let count = source.runs.len() as u32;
    para.runs = source
        .runs
        .into_iter()
        .map(|kind| Run::new(kind, run))
        .collect();
    let para = b.para(body, para).unwrap();
    if let Some(path) = source.path {
        let pieces = NonEmpty::one(ParaPiece::new(para, 0..count));
        b.attach(path, Attach::Paras { pieces }).unwrap();
    }
}

/// Ends the scene with a section on a Letter page with one-inch margins.
fn end_scene(mut b: SceneBuilder, reader_doc: &Pandoc) -> SceneDoc {
    let section = Section::new(SectionKind::Word {
        section: Box::default(),
    });
    b.end_section(section).unwrap();
    b.finish(reader_doc).scene
}

#[test]
fn a_word_paragraph_takes_the_line_height_of_its_font() {
    let reader_doc = doc(&[], vec![para("One"), para("Two")]);
    let pitch = |font| {
        let sources = ["One", "Two"]
            .into_iter()
            .zip(0..)
            .map(|(text, at)| Source {
                font,
                ..Source::text(text, TreePath::top(at))
            })
            .collect();
        let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
        let ys = text_positions(&pdf);
        ys[0] - ys[1]
    };
    let calibri = pitch(Some("Calibri"));
    assert!((calibri - 11.0 * 1.2207).abs() < 0.02, "Calibri: {calibri}");
    let other = pitch(Some("Times New Roman"));
    assert!(
        (other - 11.0 * 1.15).abs() < 0.02,
        "Times New Roman: {other}"
    );
}

#[test]
fn empty_word_paragraphs_keep_their_height() {
    let reader_doc = doc(&[], vec![para("Above"), para("Below")]);
    let gap = |blanks: usize| {
        let mut sources = vec![Source::text("Above", TreePath::top(0)).after(160)];
        sources.extend((0..blanks).map(|_| Source::blank(Vec::new()).after(160)));
        sources.push(Source::text("Below", TreePath::top(1)).after(160));
        let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
        let ys = text_positions(&pdf);
        ys[0] - ys[1]
    };
    let line = 11.0 * 1.15 + 8.0;
    assert!((gap(0) - line).abs() < 0.02, "one line: {}", gap(0));
    assert!(
        (gap(2) - 3.0 * line).abs() < 0.02,
        "two empty lines: {}",
        gap(2)
    );
}

#[test]
fn a_word_paragraph_with_only_a_page_break_starts_a_page() {
    let reader_doc = doc(&[], vec![para("Before"), para("After")]);
    let page = RunKind::Break {
        kind: BreakKind::Page,
    };
    let sources = vec![
        Source::text("Before", TreePath::top(0)),
        Source::blank(vec![page]),
        Source::text("After", TreePath::top(1)),
    ];
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    check_structure(&pdf);
    let pages = content_streams(&pdf);
    assert_eq!(pages.len(), 2, "the break starts a second page");
    assert!(pages[0].contains("(Before) Tj") && pages[1].contains("(After) Tj"));
}

/// The `(x, y)` of each text object of the first page.
fn text_origins(pdf: &[u8]) -> Vec<(f64, f64)> {
    let page = &content_streams(pdf)[0];
    page.split(" Td ")
        .filter_map(|part| {
            let mut numbers = part.split_whitespace().rev();
            let y = numbers.next()?.parse().ok()?;
            Some((numbers.next()?.parse().ok()?, y))
        })
        .collect()
}

#[test]
fn an_indented_word_paragraph_keeps_its_indent_and_no_quote_bar() {
    let quote = Block::BlockQuote(vec![para("Indented")]);
    let reader_doc = doc(&[], vec![quote]);
    let path = TreePath::top(0).child(Slot::Blocks, 0);
    let sources = vec![Source::text("Indented", path).indent(720, 0)];
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    check_structure(&pdf);
    assert_eq!(text_origins(&pdf)[0].0, 108.0, "the left indent of 0.5 in");
    assert!(
        filled_rects(&text(&pdf), "0.75 0.78 0.82").is_empty(),
        "no quote bar"
    );

    let plain = render_word(&reader_doc, None);
    assert_eq!(filled_rects(&text(&plain), "0.75 0.78 0.82").len(), 1);
}

#[test]
fn a_hanging_word_paragraph_starts_its_first_line_at_the_margin() {
    let long = "The first line of a hanging paragraph starts at the margin and \
                each next line starts at the indent of half an inch";
    let reader_doc = doc(&[], vec![para(long)]);
    let sources = vec![Source::text(long, TreePath::top(0)).indent(720, -720)];
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    let lines: Vec<f64> = text_origins(&pdf).iter().map(|(x, _)| *x).collect();
    assert!(lines.len() >= 2, "the text wraps: {lines:?}");
    assert_eq!(lines[0], 72.0, "the first line hangs");
    assert!(lines[1..].iter().all(|x| *x == 108.0), "{lines:?}");
}

#[test]
fn a_word_table_keeps_the_body_text_and_the_cell_margins() {
    let table = table_of(
        vec![vec![para("A1")], vec![para("B1")]],
        vec![vec![vec![para("A2")], vec![para("B2")]]],
    );
    let reader_doc = doc(&[], vec![para("Before"), table, para("After")]);
    let calibri = |text, at| Source {
        font: Some("Calibri"),
        ..Source::text(text, TreePath::top(at))
    };
    let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
    add_para(&mut b, calibri("Before", 0));
    add_word_table(&mut b, TreePath::top(1), false);
    add_para(&mut b, calibri("After", 2));
    let pdf = render_word(&reader_doc, Some(end_scene(b, &reader_doc)));
    check_structure(&pdf);

    let page = &content_streams(&pdf)[0];
    let sizes: Vec<&str> = page
        .split(" Tf")
        .filter_map(|part| part.split_whitespace().next_back())
        .take(6)
        .collect();
    assert_eq!(sizes, ["11"; 6], "the cells keep the body size");
    let origins = text_origins(&pdf);
    let xs: Vec<f64> = origins[1..5].iter().map(|(x, _)| *x).collect();
    assert_eq!(xs, [77.4, 167.4, 77.4, 167.4], "a cell margin of 5.4 pt");
    let line = 11.0 * 1.2207;
    let row = origins[1].1 - origins[3].1;
    assert!(
        (row - line).abs() < 0.02,
        "a row is one Calibri line: {row}"
    );
    let after = origins[3].1 - origins[5].1;
    assert!(
        (after - line).abs() < 0.02,
        "no gap after the table: {after}"
    );
}

fn origin_of(page: &str, text: &str) -> (f64, f64) {
    let at = page.find(&format!("({text}) Tj")).unwrap();
    let td = page[..at].rfind(" Td ").unwrap();
    let mut numbers = page[..td].split_whitespace().rev();
    let y = numbers.next().unwrap().parse().unwrap();
    (numbers.next().unwrap().parse().unwrap(), y)
}

#[test]
fn a_word_header_and_footer_keep_their_text_and_page_fields() {
    let reader_doc = doc(&[], vec![para("Body")]);
    let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
    add_para(&mut b, Source::text("Body", TreePath::top(0)));
    let defaults = b.current_defaults();
    let field = |instruction: &str, kind, cached: &str| {
        let begin = RunKind::FieldBegin {
            instruction: instruction.into(),
            kind,
        };
        let cached = RunKind::Text {
            text: cached.into(),
        };
        [begin, RunKind::FieldSeparate, cached, RunKind::FieldEnd]
    };
    let text = |text: &str| RunKind::Text { text: text.into() };
    let mut runs = vec![text("Report"), RunKind::Tab, RunKind::Tab, text("Page ")];
    runs.extend(field("PAGE", FieldKind::Page, "7"));
    runs.push(text(" of "));
    runs.extend(field("NUMPAGES", FieldKind::NumPages, "9"));
    let header = b.header().unwrap();
    let mut para = Paragraph::new(defaults.para, defaults.run);
    para.runs = runs
        .into_iter()
        .map(|kind| Run::new(kind, defaults.run))
        .collect();
    b.para(header, para).unwrap();
    let footer = b.footer().unwrap();
    let mut centred = ParaFormat::default();
    centred.align = Align::Center;
    let mut para = Paragraph::new(b.para_format(centred).unwrap(), defaults.run);
    para.runs = vec![Run::new(text("Confidential"), defaults.run)];
    b.para(footer, para).unwrap();
    let mut section = WordSection::default();
    section.headers.default = Some(header);
    section.footers.default = Some(footer);
    let section = Section::new(SectionKind::Word {
        section: Box::new(section),
    });
    b.end_section(section).unwrap();
    let pdf = render_word(&reader_doc, Some(b.finish(&reader_doc).scene));
    check_structure(&pdf);

    let page = &content_streams(&pdf)[0];
    let (report, top) = origin_of(page, "Report");
    let (count, count_y) = origin_of(page, "Page 1 of 1");
    let (confidential, bottom) = origin_of(page, "Confidential");
    assert_eq!(report, 72.0, "the first part starts at the left margin");
    assert!(
        count > 306.0 && count_y == top,
        "the part after two tabs is at the right"
    );
    assert!(confidential > 72.0 && confidential < 306.0 && bottom < 72.0);
    assert!(!page.contains("(1) Tj"), "no second page number");
}

/// The `[width, x1, y1, x2, y2]` of each line that the stroke colour `rg`
/// draws.
fn stroked_lines(body: &str, rg: &str) -> Vec<[f64; 5]> {
    let op = format!("{rg} RG ");
    body.match_indices(&op)
        .map(|(at, _)| {
            let tokens: Vec<&str> = body[at + op.len()..].split_whitespace().take(10).collect();
            assert_eq!(
                [tokens[1], tokens[4], tokens[7], tokens[8]],
                ["w", "m", "l", "S"]
            );
            let number = |index: usize| tokens[index].parse::<f64>().unwrap();
            [number(0), number(2), number(3), number(5), number(6)]
        })
        .collect()
}

fn assert_near<const N: usize>(actual: [f64; N], expected: [f64; N]) {
    let near = actual
        .iter()
        .zip(expected)
        .all(|(a, e)| (a - e).abs() < 0.01);
    assert!(near, "{actual:?} is not {expected:?}");
}

impl Source {
    fn boxed(mut self) -> Self {
        let mut red = border(8, Color::rgb(255, 0, 0));
        red.space = Length::points(1);
        let mut blue = border(8, Color::rgb(0, 0, 255));
        blue.space = Length::points(4);
        let borders = &mut self.format.borders;
        (borders.top, borders.bottom) = (Some(red), Some(red));
        (borders.start, borders.end) = (Some(blue), Some(blue));
        self.format.shading = Some(shading(Color::rgb(255, 255, 0)));
        self
    }
}

#[test]
fn a_word_paragraph_draws_its_fill_and_borders() {
    let reader_doc = doc(&[], vec![para("Boxed")]);
    let sources = vec![Source::text("Boxed", TreePath::top(0)).boxed()];
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    check_structure(&pdf);
    let body = text(&pdf);
    let line = 11.0 * 1.15;
    let (text_top, text_bottom) = (720.0 - 2.0, 720.0 - 2.0 - line);
    assert_eq!(text_positions(&pdf).len(), 1);
    let [fill] = filled_rects(&body, "1 1 0")[..] else {
        panic!("one fill");
    };
    assert_near(
        fill,
        [68.0, text_bottom - 1.0, 476.0, text_top - text_bottom + 2.0],
    );
    let red = stroked_lines(&body, "1 0 0");
    assert_eq!(red.len(), 2, "a top and a bottom line: {red:?}");
    assert_near(red[0], [1.0, 67.0, 719.5, 545.0, 719.5]);
    assert_near(
        red[1],
        [1.0, 67.0, text_bottom - 1.5, 545.0, text_bottom - 1.5],
    );
    let blue = stroked_lines(&body, "0 0 1");
    assert_eq!(blue.len(), 2, "a line at each side: {blue:?}");
    let fill_bottom = text_bottom - 1.0;
    assert_near(blue[0], [1.0, 544.5, 719.0, 544.5, fill_bottom]);
    assert_near(blue[1], [1.0, 67.5, fill_bottom, 67.5, 719.0]);
}

#[test]
fn a_split_word_paragraph_draws_its_top_and_bottom_lines_once() {
    let long = "A shaded paragraph with borders that is long enough to wrap to \
                many lines so that it does not fit at the bottom of the page and \
                goes on at the top of the next page with the same fill and the \
                same side lines but only one bottom line at its end";
    let reader_doc = doc(&[], vec![para("First"), para(long)]);
    let sources = vec![
        Source::text("First", TreePath::top(0)).after(12_000),
        Source::text(long, TreePath::top(1)).boxed(),
    ];
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    check_structure(&pdf);
    let pages = content_streams(&pdf);
    assert_eq!(pages.len(), 2, "the paragraph goes on at the next page");
    for (page, top) in pages.iter().zip([true, false]) {
        let red = stroked_lines(page, "1 0 0");
        assert_eq!(red.len(), 1, "one line on each page: {red:?}");
        let y = red[0][2];
        let lowest = page
            .split(" Td ")
            .filter_map(|part| part.split_whitespace().next_back()?.parse::<f64>().ok())
            .fold(f64::MAX, f64::min);
        assert_eq!(
            y > lowest,
            top,
            "only the last page has the bottom line: {y}, {lowest}"
        );
        assert_eq!(filled_rects(page, "1 1 0").len(), 1);
        assert_eq!(stroked_lines(page, "0 0 1").len(), 2);
    }
}

#[test]
fn a_word_list_draws_its_labels_at_the_indents_of_word() {
    let ordered = |items| {
        Block::OrderedList(Box::new((
            ListAttributes {
                start: 1,
                style: ListNumberStyle::Decimal,
                delim: ListNumberDelim::Period,
            },
            items,
        )))
    };
    let reader_doc = doc(
        &[],
        vec![
            ordered(vec![
                vec![para("One"), ordered(vec![vec![para("Inner")]])],
                vec![para("Two")],
            ]),
            Block::BulletList(vec![vec![
                para("Dot"),
                Block::BulletList(vec![vec![para("Circle")]]),
            ]]),
            ordered(vec![vec![para("Wide")], vec![para("Spaced")]]),
        ],
    );
    let item = |list: u32, item: u32| TreePath::top(list).child(Slot::Item { item }, 0);
    let inner = |list: u32| {
        TreePath::top(list)
            .child(Slot::Item { item: 0 }, 1)
            .child(Slot::Item { item: 0 }, 0)
    };
    let labelled = |text, path, label, level: u8, suffix| Source {
        label: Some((label, level, suffix)),
        ..Source::text(text, path).indent(720 * (i32::from(level) + 1), -360)
    };
    let tab = LabelSuffix::Tab;
    let sources = vec![
        labelled("One", item(0, 0), "1.", 0, tab),
        labelled("Inner", inner(0), "a.", 1, tab),
        labelled("Two", item(0, 1), "2.", 0, tab),
        labelled("Dot", item(1, 0), "x", 0, tab),
        labelled("Circle", inner(1), "o", 1, tab),
        labelled("Wide", item(2, 0), "Item 1.", 0, tab),
        labelled("Spaced", item(2, 1), "a", 0, LabelSuffix::Space),
    ];
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    check_structure(&pdf);
    let page = &content_streams(&pdf)[0];
    let at = |text: &str| origin_of(page, text);
    for (label, text, marker_x, text_x) in [
        ("1.", "One", 90.0, 108.0),
        ("a.", "Inner", 126.0, 144.0),
        ("2.", "Two", 90.0, 108.0),
        ("x", "Dot", 90.0, 108.0),
        ("o", "Circle", 126.0, 144.0),
        ("Item 1.", "Wide", 90.0, 144.0),
    ] {
        let (label_at, text_at) = (at(label), at(text));
        assert_eq!(label_at, (marker_x, text_at.1), "the label of {text}");
        assert_eq!(text_at.0, text_x, "the text after the label {label}");
    }
    let (label, spaced) = (at("a"), at("Spaced"));
    assert_eq!(label.0, 90.0);
    assert!(
        spaced.0 > 90.0 && spaced.0 < 108.0,
        "a space after the label: {spaced:?}"
    );
}

/// Adds a Word table for the tree table at `path`. Each row of `rows` gives
/// the vertical alignment of its cells, and each grid column is 90 pt wide.
/// The cell margins `margins` are in twips, at the top, the end, the bottom
/// and the start.
fn add_cell_table(
    b: &mut SceneBuilder,
    path: TreePath,
    rows: &[&[scene::CellAlign]],
    margins: [u32; 4],
) {
    let body = b.body();
    let mut cells = Vec::new();
    for (row, aligns) in (0..).zip(rows) {
        for (col, align) in (0..).zip(*aligns) {
            let mut cell = scene::Cell::new(row, col);
            cell.format.vertical_align = *align;
            cells.push((PandocCell::new(row, col), cell));
        }
    }
    let grid = vec![Length::twips(1800); rows[0].len()];
    let mut format = scene::TableFormat::default();
    let insets = &mut format.cell_margins;
    [insets.top, insets.end, insets.bottom, insets.start] = margins.map(Length::twips);
    let (tree, cells): (Vec<_>, Vec<_>) = cells.into_iter().unzip();
    let rows = vec![scene::Row::default(); rows.len()];
    let table = scene::Table::new(grid, rows, cells, format).unwrap();
    let (table, _) = b.table(body, table).unwrap();
    b.attach(path.clone(), Attach::Table { table }).unwrap();
    for (word, cell) in (0..).zip(tree) {
        b.attach_cell(path.clone(), cell, word).unwrap();
    }
}

#[test]
fn a_word_cell_keeps_its_four_margins() {
    let mut table = table_of(
        vec![vec![para("A1")], vec![para("B1")]],
        vec![vec![vec![para("A2")], vec![para("B2")]]],
    );
    if let Block::Table(table) = &mut table {
        table.col_specs[1].align = Alignment::AlignRight;
    }
    let reader_doc = doc(&[], vec![table]);
    let render = |margins| {
        let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
        let top = [scene::CellAlign::Top; 2];
        add_cell_table(&mut b, TreePath::top(0), &[&top, &top], margins);
        let pdf = render_word(&reader_doc, Some(end_scene(b, &reader_doc)));
        check_structure(&pdf);
        let page = content_streams(&pdf).swap_remove(0);
        ["A1", "B1", "A2"].map(|text| origin_of(&page, text))
    };
    let [a1, b1, a2] = render([40, 400, 200, 108]);
    let [plain_a1, plain_b1, plain_a2] = render([0; 4]);
    assert_eq!(a1.0, 77.4, "a start margin of 5.4 pt");
    let row = |first: (f64, f64), second: (f64, f64)| first.1 - second.1;
    assert_near(
        [
            plain_b1.0 - b1.0,
            plain_a1.1 - a1.1,
            row(a1, a2) - row(plain_a1, plain_a2),
        ],
        [20.0, 2.0, 12.0],
    );
}

#[test]
fn a_word_cell_puts_its_lines_in_the_centre_or_at_the_bottom() {
    let lines = Block::Para(vec![
        Inline::Str("L1".into()),
        Inline::LineBreak,
        Inline::Str("L2".into()),
        Inline::LineBreak,
        Inline::Str("L3".into()),
    ]);
    let table = table_of(
        vec![vec![para("H1")], vec![para("H2")], vec![para("H3")]],
        vec![vec![vec![lines], vec![para("Mid")], vec![para("Low")]]],
    );
    let reader_doc = doc(&[], vec![table]);
    let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
    let body = {
        use scene::CellAlign::{Bottom, Center, Top};
        [Top, Center, Bottom]
    };
    let head = [scene::CellAlign::Top; 3];
    add_cell_table(&mut b, TreePath::top(0), &[&head, &body], [0; 4]);
    let pdf = render_word(&reader_doc, Some(end_scene(b, &reader_doc)));
    check_structure(&pdf);
    let page = &content_streams(&pdf)[0];
    let y = |text| origin_of(page, text).1;
    assert_near([y("Mid"), y("Low")], [y("L2"), y("L3")]);
}

#[test]
fn a_word_heading_draws_its_fill_and_borders_at_its_indent() {
    let reader_doc = doc(&[], vec![header(1, "", "Boxed")]);
    let sources = vec![
        Source::text("Boxed", TreePath::top(0))
            .indent(720, 0)
            .boxed(),
    ];
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    check_structure(&pdf);
    let body = text(&pdf);
    let [[x, y, w, h]] = filled_rects(&body, "1 1 0")[..] else {
        panic!("one fill");
    };
    assert_near([x, w], [104.0, 440.0]);
    let (text_x, text_y) = text_origins(&pdf)[0];
    assert_eq!(text_x, 108.0, "the heading starts at its indent");
    assert!(y < text_y && text_y < y + h, "the text is in the fill");
    assert_eq!(
        stroked_lines(&body, "1 0 0").len(),
        2,
        "a top and a bottom line"
    );
    assert_eq!(
        stroked_lines(&body, "0 0 1").len(),
        2,
        "a line at each side"
    );
}

#[test]
fn a_word_cell_gives_each_paragraph_its_spacing_alignment_and_line_height() {
    let table = table_of(
        vec![vec![para("H1")], vec![para("H2")]],
        vec![vec![vec![para("Mid"), para("Mid")], vec![para("Other")]]],
    );
    let reader_doc = doc(&[], vec![table]);
    let render = |formats: bool| {
        let mut b = SceneBuilder::new(Family::Docx, DocSettings::default(), 1 << 24);
        let mut cells = Vec::new();
        for word in 0..4 {
            let mut cell = scene::Cell::new(word / 2, word % 2);
            if word == 2 {
                cell.format.shading = Some(shading(Color::rgb(255, 255, 0)));
            }
            cells.push(cell);
        }
        let grid = vec![Length::twips(1800); 2];
        let rows = vec![scene::Row::default(); 2];
        let table = scene::Table::new(grid, rows, cells, scene::TableFormat::default()).unwrap();
        let body = b.body();
        let (table, stories) = b.table(body, table).unwrap();
        let path = TreePath::top(0);
        b.attach(path.clone(), Attach::Table { table }).unwrap();
        for word in 0..4 {
            let cell = PandocCell::new(word / 2, word % 2);
            b.attach_cell(path.clone(), cell, word).unwrap();
        }
        let spacing = [(Align::Center, 0, 240), (Align::End, 120, 0)];
        for (index, (align, before, after)) in (0..).zip(spacing).filter(|_| formats) {
            let mut format = ParaFormat::default();
            format.line = LineSpacing::Exact { length: twips(400) };
            format.align = align;
            format.space_before = Space::Abs {
                length: Length::twips(before),
            };
            format.space_after = Space::Abs {
                length: Length::twips(after),
            };
            let run = b.current_defaults().run;
            let mut para = Paragraph::new(b.para_format(format).unwrap(), run);
            para.runs = vec![Run::new(RunKind::Text { text: "Mid".into() }, run)];
            let para = b.para(stories[2], para).unwrap();
            let pieces = NonEmpty::one(ParaPiece::new(para, 0..1));
            let cell = path.clone().child(Slot::Cell { row: 1, col: 0 }, index);
            b.attach(cell, Attach::Paras { pieces }).unwrap();
        }
        let pdf = render_word(&reader_doc, Some(end_scene(b, &reader_doc)));
        check_structure(&pdf);
        pdf
    };
    let pdf = render(true);
    let origins = text_origins(&pdf);
    let [(centre, first), (end, second)] = [origins[2], origins[3]];
    assert_near([first - second], [20.0 + 12.0 + 6.0]);
    assert_near([end - 72.0], [2.0 * (centre - 72.0)]);
    assert!(centre > 72.0, "the first paragraph is in the centre");
    let [[x, _, w, h]] = filled_rects(&text(&pdf), "1 1 0")[..] else {
        panic!("one fill");
    };
    assert_near([x, w, h], [72.0, 90.0, 20.0 + 12.0 + 6.0 + 20.0]);
    let other = |pdf: &[u8]| origin_of(&content_streams(pdf)[0], "Other");
    assert_eq!(
        other(&pdf),
        other(&render(false)),
        "the other cell keeps its place"
    );
}

impl Source {
    fn keep(mut self, next: bool, lines: bool) -> Self {
        self.format.keep_next = next;
        self.format.keep_lines = lines;
        self
    }
}

type Restyle = fn(Source) -> Source;

fn pages_after_fillers(fillers: u32, last: &[(&str, Restyle)]) -> Vec<String> {
    let texts: Vec<String> = (0..fillers)
        .map(|n| format!("Filler{n}"))
        .chain(last.iter().map(|(text, _)| text.to_string()))
        .collect();
    let reader_doc = doc(&[], texts.iter().map(|text| para(text)).collect());
    let mut sources = Vec::new();
    for (at, text) in (0..).zip(&texts) {
        let source = Source::text(text, TreePath::top(at));
        let format = at.checked_sub(fillers).and_then(|k| last.get(k as usize));
        sources.push(match format {
            Some((_, format)) => format(source),
            None => source,
        });
    }
    let pdf = render_word(&reader_doc, Some(flow_scene(&reader_doc, sources)));
    check_structure(&pdf);
    content_streams(&pdf)
}

#[test]
fn a_chain_of_word_paragraphs_with_keep_next_goes_to_the_next_page_together() {
    let keep: Restyle = |source| source.keep(true, false);
    let last = [("Alpha", keep), ("Beta", keep), ("Gamma", |source| source)];
    let pages = pages_after_fillers(49, &last);
    assert_eq!(pages.len(), 2);
    assert!(
        pages[0].contains("(Filler48) Tj"),
        "the fillers fill page 1"
    );
    for text in ["Alpha", "Beta", "Gamma"] {
        assert!(
            pages[1].contains(&format!("({text}) Tj")),
            "{text} is on page 2"
        );
    }
}

#[test]
fn a_word_paragraph_with_keep_lines_goes_whole_to_the_next_page() {
    let long = format!("First {}Last", "word ".repeat(100));
    let kept: Restyle = |source| {
        let mut source = source.keep(false, true);
        source.format.line = LineSpacing::Exact { length: twips(480) };
        source
    };
    let pages = pages_after_fillers(43, &[(&long, kept)]);
    assert_eq!(pages.len(), 2);
    assert!(
        !pages[0].contains("First"),
        "no line of the paragraph on page 1"
    );
    assert!(pages[1].contains("First") && pages[1].contains("Last"));
}
