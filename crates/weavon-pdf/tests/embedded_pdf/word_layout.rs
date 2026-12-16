use std::sync::Arc;

use weavon_scene::tree::{PandocCell, TreePath};
use weavon_scene::{
    self as scene, Align, Attach, Border, Color, ColorRef, DocSettings, Family, FieldKind, Indent,
    Length, NonEmpty, Orientation, PageMargins, PageSetup, PageSize, ParaFormat, ParaPiece,
    Paragraph, PositiveLength, Run, RunFormat, RunKind, SceneBuilder, SceneDoc, Section,
    SectionKind, Shading, SignedLength, Space, WordSection,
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
    let table = scene::Table::new(grid, rows, cells, scene::TableFormat::default()).unwrap();
    let (table, _) = b.table(body, table).unwrap();
    b.attach(TreePath::top(0), Attach::Table { table }).unwrap();
    for word in 0..4 {
        let cell = PandocCell::new(word / 2, word % 2);
        b.attach_cell(TreePath::top(0), cell, word).unwrap();
    }
    b.finish(reader_doc).scene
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
