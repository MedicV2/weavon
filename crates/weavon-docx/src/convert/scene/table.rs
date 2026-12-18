use std::num::NonZeroU32;

use weavon_scene::{
    Border, BorderStyle, Cell, CellAlign, CellFormat, ColorRef, Fiftieths, Length, Row, Shading,
    Table, TableFormat, Width,
};

use super::props::{color, length, on, twips};
use crate::convert::tables::collect_table_children;
use crate::ns::DocxNs;
use crate::xml::ElemRef;

/// A border side as the source sets it. `None` means that the source does not
/// set the side. `Some(None)` means that the side draws no line.
type Side = Option<Option<Border>>;

/// The sides of `w:tblBorders`, `w:tcBorders` and `w:pBdr`, in the order of
/// [`side`].
pub(super) type Sides = [Side; 6];

pub(super) const TOP: usize = 0;
pub(super) const START: usize = 1;
pub(super) const BOTTOM: usize = 2;
pub(super) const END: usize = 3;
const INSIDE_H: usize = 4;
const INSIDE_V: usize = 5;

/// The cell margins at the top, the start, the bottom and the end when no
/// table style and no `w:tblCellMar` sets them. These are the margins of
/// the built-in Normal Table style of Word.
const CELL_MARGINS: [Length; 4] = [
    Length::twips(0),
    Length::twips(108),
    Length::twips(0),
    Length::twips(108),
];

fn side(local: &str) -> Option<usize> {
    Some(weavon_ast::match_name! { local,
        "top" => TOP,
        "left" | "start" => START,
        "bottom" => BOTTOM,
        "right" | "end" => END,
        "insideH" => INSIDE_H,
        "insideV" => INSIDE_V,
        _ => return None,
    })
}

/// The table properties of a table style or of `w:tblPr`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TableProps {
    borders: Sides,
    margins: [Option<Length>; 4],
}

impl TableProps {
    pub(super) fn read(ns: &DocxNs, tbl_pr: ElemRef<'_>) -> Self {
        let mut props = Self::default();
        if let Some(borders) = ns.w_child(tbl_pr, "tblBorders") {
            props.borders = sides(ns, borders);
        }
        if let Some(mar) = ns.w_child(tbl_pr, "tblCellMar") {
            for child in mar.elements().filter(|c| ns.in_w(*c)) {
                if let Some(slot) = side(child.local()).and_then(|i| props.margins.get_mut(i)) {
                    *slot = child.attr_w(ns.w_uri, "w").and_then(twips).map(length);
                }
            }
        }
        props
    }

    pub(super) fn over(&mut self, top: &Self) {
        over_sides(&mut self.borders, &top.borders);
        for (slot, value) in self.margins.iter_mut().zip(top.margins) {
            if value.is_some() {
                *slot = value;
            }
        }
    }
}

/// Reads a `w:tbl` over the properties `props` of its table style. Each side
/// of a cell takes the side of its `w:tcBorders`. Else it takes the outer or
/// the inner border of the table. Returns the table and the index in
/// [`Table::cells`] of each `w:tc`, or `None` for a table with no
/// `w:tblGrid`.
pub(super) fn read(
    ns: &DocxNs,
    tbl: ElemRef<'_>,
    mut props: TableProps,
    style: Option<&str>,
) -> Option<(Table, Vec<Option<u32>>)> {
    let tbl_pr = ns.w_child(tbl, "tblPr");
    if let Some(pr) = tbl_pr {
        props.over(&TableProps::read(ns, pr));
    }
    let number = |el: Option<ElemRef<'_>>| el.and_then(|el| ns.w_attr_val(el)?.trim().parse().ok());
    let mut grid = Vec::new();
    for col in ns.w_children(ns.w_child(tbl, "tblGrid")?, "gridCol") {
        grid.push(
            ns.w_attr(col, "w")
                .and_then(twips)
                .map_or(Length::ZERO, length),
        );
    }
    let columns = u32::try_from(grid.len()).ok().filter(|n| *n > 0)?;
    let (mut rows, mut cells, mut direct, mut owners) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut top_cell_by_column: Vec<Option<usize>> = vec![None; grid.len()];
    for (r, tr) in collect_table_children(tbl, ns, "tr")
        .into_iter()
        .enumerate()
    {
        let r = u32::try_from(r).ok()?;
        let tr_pr = ns.w_child(tr, "trPr");
        let row_prop = |name| tr_pr.and_then(|pr| ns.w_child(pr, name));
        let mut row = Row::default();
        row.header = row_prop("tblHeader").is_some_and(|h| on(ns, h));
        rows.push(row);
        let mut col = number(row_prop("gridBefore")).unwrap_or(0);
        for tc in collect_table_children(tr, ns, "tc") {
            let tc_pr = ns.w_child(tc, "tcPr");
            let prop = |name| tc_pr.and_then(|pr| ns.w_child(pr, name));
            let span = number(prop("gridSpan"))
                .unwrap_or(1)
                .max(1)
                .min(columns.saturating_sub(col));
            let Some(cols) = NonZeroU32::new(span) else {
                owners.push(None);
                continue;
            };
            let continues = prop("vMerge").is_some_and(|m| ns.w_attr_val(m) != Some("restart"));
            let above = top_cell_by_column
                .get(col as usize)
                .copied()
                .flatten()
                .filter(|_| continues)
                .and_then(|at| {
                    let cell: &mut Cell = cells.get_mut(at)?;
                    (cell.cols == cols && cell.row + cell.rows.get() == r).then_some((at, cell))
                });
            if let Some((at, cell)) = above {
                cell.rows = cell.rows.saturating_add(1);
                owners.push(Some(at as u32));
            } else {
                let mut cell = Cell::new(r, col);
                cell.cols = cols;
                cell.format = cell_format(ns, tc_pr);
                direct.push(prop("tcBorders").map_or_else(Sides::default, |b| sides(ns, b)));
                if let Some(top) = top_cell_by_column.get_mut(col as usize) {
                    *top = Some(cells.len());
                }
                owners.push(Some(cells.len() as u32));
                cells.push(cell);
            }
            col = col.saturating_add(span);
        }
    }
    let last_row = rows.len() as u32;
    let edges = props.borders;
    let pick = |own: Side, outer: bool, edge: usize, inside: usize| {
        own.or(edges[if outer { edge } else { inside }]).flatten()
    };
    for (cell, own) in cells.iter_mut().zip(direct) {
        if let (1, Width::Abs { length }) = (cell.cols.get(), cell.format.width)
            && let Some(slot) = grid
                .get_mut(cell.col as usize)
                .filter(|w| **w == Length::ZERO)
        {
            *slot = length;
        }
        let end = cell.col + cell.cols.get();
        let borders = &mut cell.format.borders;
        borders.top = pick(own[TOP], cell.row == 0, TOP, INSIDE_H);
        borders.bottom = pick(
            own[BOTTOM],
            cell.row + cell.rows.get() == last_row,
            BOTTOM,
            INSIDE_H,
        );
        borders.start = pick(own[START], cell.col == 0, START, INSIDE_V);
        borders.end = pick(own[END], end == columns, END, INSIDE_V);
    }
    let mut format = TableFormat::default();
    format.width = tbl_pr
        .and_then(|pr| ns.w_child(pr, "tblW"))
        .map_or(Width::Auto, |w| width(ns, w));
    let borders = &mut format.borders;
    (borders.top, borders.start) = (edges[TOP].flatten(), edges[START].flatten());
    (borders.bottom, borders.end) = (edges[BOTTOM].flatten(), edges[END].flatten());
    (borders.inside_h, borders.inside_v) = (edges[INSIDE_H].flatten(), edges[INSIDE_V].flatten());
    let margin = |side: usize| props.margins[side].unwrap_or(CELL_MARGINS[side]);
    let margins = &mut format.cell_margins;
    (margins.top, margins.start) = (margin(TOP), margin(START));
    (margins.bottom, margins.end) = (margin(BOTTOM), margin(END));
    format.style = style.map(Into::into);
    let table = Table::new(grid, rows, cells, format).ok()?;
    Some((table, owners))
}

fn cell_format(ns: &DocxNs, tc_pr: Option<ElemRef<'_>>) -> CellFormat {
    let mut format = CellFormat::default();
    let Some(tc_pr) = tc_pr else {
        return format;
    };
    for child in tc_pr.elements().filter(|c| ns.in_w(*c)) {
        let val = child.attr_w(ns.w_uri, "val");
        match child.local() {
            "tcW" => format.width = width(ns, child),
            "shd" => format.shading = shading(ns, child),
            "vAlign" if val == Some("center") => format.vertical_align = CellAlign::Center,
            "vAlign" if val == Some("bottom") => format.vertical_align = CellAlign::Bottom,
            _ => {}
        }
    }
    format
}

/// Reads the fill of a `w:shd`. An automatic fill is no fill.
pub(super) fn shading(ns: &DocxNs, shd: ElemRef<'_>) -> Option<Shading> {
    let fill = shd
        .attr_w(ns.w_uri, "fill")
        .and_then(color)
        .filter(|fill| matches!(fill, ColorRef::Rgb { .. }))?;
    let mut shading = Shading::default();
    shading.fill = fill;
    Some(shading)
}

pub(super) fn over_sides(sides: &mut Sides, top: &Sides) {
    for (slot, value) in sides.iter_mut().zip(top) {
        if value.is_some() {
            *slot = *value;
        }
    }
}

pub(super) fn sides(ns: &DocxNs, el: ElemRef<'_>) -> Sides {
    let mut out = Sides::default();
    for child in el.elements().filter(|c| ns.in_w(*c)) {
        if let Some(slot) = side(child.local()).and_then(|i| out.get_mut(i)) {
            *slot = Some(border(ns, child));
        }
    }
    out
}

/// Reads one border line. `nil`, `none` and a missing `w:val` draw no line.
fn border(ns: &DocxNs, el: ElemRef<'_>) -> Option<Border> {
    let attr = |name| el.attr_w(ns.w_uri, name);
    let style = weavon_ast::match_name! { attr("val")?,
        "nil" | "none" => return None,
        "double" => BorderStyle::Double,
        "dotted" => BorderStyle::Dotted,
        "dashed" => BorderStyle::Dashed,
        "thick" => BorderStyle::Thick,
        "triple" => BorderStyle::Triple,
        "wave" => BorderStyle::Wave,
        "dotDash" => BorderStyle::DotDash,
        "inset" => BorderStyle::Inset,
        "outset" => BorderStyle::Outset,
        _ => BorderStyle::Single,
    };
    let number = |name| {
        attr(name)
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(0)
    };
    let mut border = Border::default();
    border.style = style;
    border.width = Length::eighth_points(u32::from(number("sz")));
    border.space = Length::points(number("space"));
    border.color = attr("color").and_then(color).unwrap_or_default();
    Some(border)
}

/// Reads `ST_TblWidth`. A width in percent is in fiftieths of a percent. A
/// value with a `%` sign reads as `Width::Auto`.
fn width(ns: &DocxNs, el: ElemRef<'_>) -> Width {
    let value = el.attr_w(ns.w_uri, "w").and_then(twips);
    match (el.attr_w(ns.w_uri, "type"), value) {
        (Some("nil"), _) => Width::Nil,
        (Some("pct"), Some(n)) => u32::try_from(n).map_or(Width::Auto, |n| Width::Pct {
            pct: Fiftieths::new(n),
        }),
        (Some("dxa") | None, Some(n)) => Width::Abs { length: length(n) },
        _ => Width::Auto,
    }
}

#[cfg(test)]
mod tests {
    use weavon_archive::zip::ArchiveWriter;
    use weavon_core::{CompatMode, Context, ReaderOptions};
    use weavon_scene::tree::PandocCell;
    use weavon_scene::{Attach, Color, SceneDoc, TableId};

    use super::*;

    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    fn line(side: &str, val: &str, sz: u16, color: &str) -> String {
        format!(r#"<w:{side} w:val="{val}" w:sz="{sz}" w:color="{color}"/>"#)
    }

    fn cell(text: &str, tc_pr: &str) -> String {
        format!(r#"<w:tc><w:tcPr>{tc_pr}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#)
    }

    /// A table of three grid columns on the table style `Grid`, which is
    /// based on the default table style. The table sets its own top border.
    /// Row 1 is a header row with `A` over two columns and `B` over two
    /// rows. Row 2 has `C` with no start border, `D` with an automatic fill,
    /// and the continuation of `B`.
    fn table_docx() -> Vec<u8> {
        let grid_borders: String = ["top", "left", "bottom", "right", "insideH", "insideV"]
            .iter()
            .map(|side| line(side, "single", 4, "000000"))
            .collect();
        let styles = format!(
            r#"<w:styles xmlns:w="{W}"><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:tblPr><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="table" w:styleId="Grid"><w:basedOn w:val="TableNormal"/><w:tblPr><w:tblBorders>{grid_borders}</w:tblBorders></w:tblPr></w:style></w:styles>"#
        );
        let rows = [
            cell(
                "A",
                r#"<w:gridSpan w:val="2"/><w:shd w:val="clear" w:color="auto" w:fill="00FF00"/>"#,
            ) + &cell("B", r#"<w:vMerge w:val="restart"/>"#),
            cell(
                "C",
                &format!(
                    "<w:tcBorders>{}</w:tcBorders>",
                    line("left", "nil", 0, "auto")
                ),
            ) + &cell(
                "D",
                r#"<w:tcW w:w="3600" w:type="dxa"/><w:shd w:val="clear" w:fill="auto"/>"#,
            ) + &cell("", "<w:vMerge/>"),
        ];
        let body = format!(
            r#"<w:p><w:r><w:t>Before</w:t></w:r></w:p><w:tbl><w:tblPr><w:tblStyle w:val="Grid"/><w:tblW w:w="7200" w:type="dxa"/><w:tblBorders>{top}</w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="1800"/><w:gridCol w:w="3600"/><w:gridCol w:w="1800"/></w:tblGrid><w:tr><w:trPr><w:tblHeader/></w:trPr>{head}</w:tr><w:tr>{body}</w:tr></w:tbl>"#,
            top = line("top", "double", 12, "FF0000"),
            head = rows[0],
            body = rows[1],
        );
        package(&body, &styles)
    }

    fn package(body: &str, styles: &str) -> Vec<u8> {
        let document =
            format!(r#"<w:document xmlns:w="{W}"><w:body>{body}<w:sectPr/></w:body></w:document>"#);
        let mut zip = ArchiveWriter::new();
        for (name, data) in [
            (
                "_rels/.rels",
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
                ),
            ),
            (
                "word/_rels/document.xml.rels",
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#
                ),
            ),
            ("word/document.xml", document),
            ("word/styles.xml", styles.to_owned()),
        ] {
            zip.write_deflated(name, data.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    fn scene_table(scene: &SceneDoc, block: usize) -> (TableId, &Table) {
        let node = scene.node(scene.node_ix(block).unwrap());
        match node.attach {
            Some(Attach::Table { table }) => (table, scene.table(table)),
            ref other => panic!("block {block} has {other:?}"),
        }
    }

    fn rule(style: BorderStyle, eighths: u32, color: ColorRef) -> Option<Border> {
        let mut border = Border::default();
        border.style = style;
        border.width = Length::eighth_points(eighths);
        border.color = color;
        Some(border)
    }

    fn read_scene(docx: &[u8]) -> (weavon_ast::Pandoc, std::sync::Arc<SceneDoc>) {
        let mut context = Context::pure();
        context.set_compat_mode(CompatMode::Native);
        context.set_capture_scene(true);
        let doc = crate::convert::read_docx(docx, &ReaderOptions::default(), &mut context).unwrap();
        (doc, context.scene.take().unwrap())
    }

    #[test]
    fn a_word_table_gives_the_scene_its_grid_borders_and_fills() {
        let (doc, scene) = read_scene(&table_docx());
        assert!(matches!(doc.blocks[1], weavon_ast::Block::Table(_)));
        let (_, table) = scene_table(&scene, 1);
        assert_eq!(
            table.grid(),
            [1800, 3600, 1800].map(Length::twips),
            "the grid columns keep their widths"
        );
        assert!(table.rows()[0].header && !table.rows()[1].header);
        let format = table.format();
        assert_eq!(
            format.width,
            Width::Abs {
                length: Length::twips(7200)
            }
        );
        assert_eq!(format.cell_margins.start, Length::twips(108));
        assert_eq!(format.style.as_deref(), Some("Grid"));

        let black = rule(
            BorderStyle::Single,
            4,
            ColorRef::Rgb {
                color: Color::rgb(0, 0, 0),
            },
        );
        let red = rule(
            BorderStyle::Double,
            12,
            ColorRef::Rgb {
                color: Color::rgb(255, 0, 0),
            },
        );
        assert_eq!(
            format.borders.top, red,
            "the table border replaces the style border"
        );
        assert_eq!(format.borders.inside_v, black);

        let at = |row: u32, col: u32| {
            table
                .cells()
                .iter()
                .find(|c| (c.row, c.col) == (row, col))
                .unwrap()
        };
        let (a, b, c, d) = (at(0, 0), at(0, 2), at(1, 0), at(1, 1));
        assert_eq!(table.cells().len(), 4, "the continuation joins B");
        assert_eq!((a.cols.get(), b.rows.get()), (2, 2));
        let sides = |cell: &Cell| {
            let b = cell.format.borders;
            [b.top, b.end, b.bottom, b.start]
        };
        assert_eq!(
            sides(a),
            [red, black, black, black],
            "A: outer top, inner end and bottom"
        );
        assert_eq!(
            sides(b),
            [red, black, black, black],
            "B: outer top, end and bottom"
        );
        assert_eq!(sides(c), [black, black, black, None], "C: nil start");
        assert_eq!(sides(d), [black, black, black, black]);
        let green = ColorRef::Rgb {
            color: Color::rgb(0, 255, 0),
        };
        assert_eq!(a.format.shading.map(|s| s.fill), Some(green));
        assert_eq!(d.format.shading, None, "an automatic fill is no fill");
        assert_eq!(
            d.format.width,
            Width::Abs {
                length: Length::twips(3600)
            }
        );

        let node = scene.node_ix(1).unwrap();
        let word = |row, col| scene.cell_source(node, PandocCell::new(row, col));
        let index = |cell: &Cell| {
            table
                .cells()
                .iter()
                .position(|c| c == cell)
                .map(|i| i as u32)
        };
        assert_eq!(word(0, 0), index(a));
        assert_eq!(word(0, 1), index(b));
        assert_eq!(word(1, 0), index(c));
        assert_eq!(word(1, 1), index(d));
        assert_eq!(word(1, 2), None, "the continuation of B is no Pandoc cell");
    }

    #[test]
    fn a_cell_after_the_last_grid_column_is_left_out() {
        let body = format!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="1800"/></w:tblGrid><w:tr><w:trPr><w:gridBefore w:val="2"/></w:trPr>{}</w:tr><w:tr>{}</w:tr></w:tbl>"#,
            cell("A", ""),
            cell("B", ""),
        );
        let (_, scene) = read_scene(&package(&body, &format!(r#"<w:styles xmlns:w="{W}"/>"#)));
        let (_, table) = scene_table(&scene, 0);
        let starts: Vec<(u32, u32)> = table.cells().iter().map(|c| (c.row, c.col)).collect();
        assert_eq!(starts, [(1, 0)], "only B is inside the grid");
    }

    #[test]
    fn a_table_with_no_cell_margins_gets_the_margins_of_word() {
        let body = format!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="1800"/></w:tblGrid><w:tr>{}</w:tr></w:tbl>"#,
            cell("A", ""),
        );
        let (_, scene) = read_scene(&package(&body, &format!(r#"<w:styles xmlns:w="{W}"/>"#)));
        let margins = scene_table(&scene, 0).1.format().cell_margins;
        let sides = [margins.top, margins.start, margins.bottom, margins.end];
        assert_eq!(sides, [0, 108, 0, 108].map(Length::twips));
    }

    #[test]
    fn a_table_with_no_grid_gets_no_scene_table() {
        let body = format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", cell("A", ""));
        let (doc, scene) = read_scene(&package(&body, &format!(r#"<w:styles xmlns:w="{W}"/>"#)));
        assert!(matches!(doc.blocks[0], weavon_ast::Block::Table(_)));
        let node = scene.node(scene.node_ix(0).unwrap());
        assert!(node.attach.is_none(), "w:tblGrid is required");
    }
}
