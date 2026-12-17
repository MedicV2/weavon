use weavon_archive::xml::{Splice, first_invalid_xml_char};
use weavon_core::Limits;
use weavon_core::locator::{Cell, SheetName};

use super::book::SheetRef;
use super::sheet::{Grid, Shown, cached_value, cell_at};
use super::{Area, Book, CellTarget, check_cells, resolve, set_cells};
use crate::charts::xml::{self, Placed};
use crate::charts::{ChartSeries, ChartSpec};
use crate::edit::markup;
use crate::edit::opc::{ContentTypes, Rels, free_number, next_shape_id, refuse_strict};
use crate::edit::session::{Parts, Session, archive_error};
use crate::edit::tree::{Tree, Vocab};
use crate::edit::types::{
    EditError, EditErrorKind, EditOptions, EditOutcome, EditResult, invalid_value, parse_error,
    verify_failed,
};
use crate::xlsx::read_without_tables;

/// The children of `worksheet` that come after `drawing`, in schema order.
const AFTER_DRAWING: &[&str] = &[
    "legacyDrawing",
    "legacyDrawingHF",
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

/// A spreadsheet program refuses a sheet name longer than this.
const MAX_SHEET_NAME_CHARS: usize = 31;

/// Writes the data table of `spec` into the cells of the sheet `sheet` from
/// the cell `data_at`, and adds a chart whose formulas name those cells. The
/// chart sits right of the table, with one empty column between them.
///
/// The first row of the table holds the series names. For a chart with
/// categories, the first column holds the categories. A scatter chart has
/// two columns for each series, the x values and the y values. A cell of
/// the table keeps its style, and a text goes into it as an inline string.
///
/// # Errors
///
/// Returns an [`EditError`] with a stable code, for example `E_NOT_FOUND`
/// for a sheet that does not exist, `E_INVALID_VALUE` for a table that does
/// not fit on the sheet, or `E_UNSUPPORTED_EDIT` for a Strict OOXML file.
pub fn embed_xlsx_chart(
    bytes: &[u8],
    sheet: &str,
    data_at: Cell,
    spec: &ChartSpec,
    options: &EditOptions,
) -> Result<EditOutcome, EditError> {
    embed(bytes, sheet, data_at, spec, options)
        .map_err(|error| error.in_source(options.source_id()))
}

/// Adds a chart of the cells of the range `target` to the sheet of the
/// range. The chart formulas name the cells, and the edit changes no cell.
///
/// The first row of the range holds the series names, and the first column
/// holds the categories. A scatter chart takes the first column as the x
/// values of each series. Each other column holds the values of one series.
/// `spec` gives the kind, the titles, the legend and the grouping, and its
/// categories and series must be empty. The chart sits right of the range,
/// with one empty column between them.
///
/// # Errors
///
/// Returns an [`EditError`] with a stable code, for example `E_NOT_FOUND`
/// for a sheet that does not exist, `E_INVALID_VALUE` for a value cell that
/// holds no number, or `E_UNSUPPORTED_EDIT` for a Strict OOXML file.
pub fn embed_xlsx_range_chart(
    bytes: &[u8],
    target: &CellTarget,
    spec: &ChartSpec,
    options: &EditOptions,
) -> Result<EditOutcome, EditError> {
    embed_range(bytes, target, spec, options).map_err(|error| error.in_source(options.source_id()))
}

/// Returns a new workbook with the one sheet `sheet`, which holds the data
/// table of `spec` from `A1` and the chart.
///
/// # Errors
///
/// Returns an [`EditError`]. A sheet name that a spreadsheet program
/// refuses gives `E_INVALID_VALUE`.
pub fn build_xlsx_with_chart(
    spec: &ChartSpec,
    sheet: &str,
    limits: &Limits,
) -> Result<Vec<u8>, EditError> {
    check_sheet_name(sheet)?;
    let blank = xml::workbook(sheet, &[]).map_err(archive_error)?;
    let at = xml::top_left().ok_or_else(|| parse_error("The sheet has no cell A1"))?;
    let options = EditOptions::new("chart.xlsx").with_limits(*limits);
    Ok(embed_xlsx_chart(&blank, sheet, at, spec, &options)?.into_bytes())
}

fn check_sheet_name(name: &str) -> EditResult<()> {
    SheetName::new(name).map_err(|error| {
        invalid_value(format!("The sheet name {name:?} is not valid ({error})"))
    })?;
    if first_invalid_xml_char(name).is_some() {
        return Err(invalid_value(format!(
            "The sheet name {name:?} has a character that XML does not allow"
        )));
    }
    if name.chars().count() > MAX_SHEET_NAME_CHARS {
        return Err(invalid_value(format!(
            "The sheet name {name:?} has more than {MAX_SHEET_NAME_CHARS} characters"
        )));
    }
    if name.starts_with('\'') || name.ends_with('\'') {
        return Err(invalid_value(format!(
            "The sheet name {name:?} starts or ends with an apostrophe"
        )));
    }
    Ok(())
}

fn embed(
    bytes: &[u8],
    sheet: &str,
    data_at: Cell,
    spec: &ChartSpec,
    options: &EditOptions,
) -> EditResult<EditOutcome> {
    spec.validate(options.limits())?;
    let mut session = Session::open(bytes, options, None)?;
    let book = Book::open(&mut session.parts)?;
    refuse_strict(&book.workbook)?;
    let sheet = book.sheet(&session, sheet, None)?.clone();
    let placed = xml::place(spec, &sheet.name, data_at)?;
    let area = Area::new(placed.from, placed.to)
        .ok_or_else(|| parse_error("The data table has no cells"))?;
    let written = set_cells(&mut session, &book, &sheet, area, &xml::table(spec))?;
    let (drawing, chart) = add_chart(&mut session.parts, &sheet, spec, &placed)?;
    session.finish(read_without_tables, bytes, |output, limits| {
        check_cells(output, limits, &[written])?;
        check_chart(output, limits, &sheet.path, &drawing, &chart)
    })
}

fn embed_range(
    bytes: &[u8],
    target: &CellTarget,
    template: &ChartSpec,
    options: &EditOptions,
) -> EditResult<EditOutcome> {
    if !template.categories.is_empty() || !template.series.is_empty() {
        return Err(invalid_value(
            "A chart of a range takes its data from the cells, so the spec must have no categories and no series",
        ));
    }
    let stale_at = match target {
        CellTarget::Part(part) => Some(part),
        CellTarget::Name(_) => None,
    };
    let mut session = Session::open(bytes, options, stale_at)?;
    let book = Book::open(&mut session.parts)?;
    refuse_strict(&book.workbook)?;
    let (sheet, area) = resolve(&session, &book, target)?;
    let sheet = sheet.clone();
    let limits = options.limits();
    let spec = read_range(&mut session.parts, &book, &sheet, area, template, limits)?;
    spec.validate(limits)?;
    let placed = xml::place_columns(&spec, &sheet.name, area.from(), area.to());
    let (drawing, chart) = add_chart(&mut session.parts, &sheet, &spec, &placed)?;
    session.finish(read_without_tables, bytes, |output, limits| {
        let mut parts = Parts::open(output, limits)?;
        let book = Book::open(&mut parts)?;
        if read_range(&mut parts, &book, &sheet, area, template, limits)? != spec {
            return Err(verify_failed(format!(
                "The cells of {area} do not hold the data of the chart"
            )));
        }
        check_chart(output, limits, &sheet.path, &drawing, &chart)
    })
}

fn read_range(
    parts: &mut Parts<'_>,
    book: &Book,
    sheet: &SheetRef,
    area: Area,
    template: &ChartSpec,
    limits: &Limits,
) -> EditResult<ChartSpec> {
    let (rows, cols) = (area.rows(), area.cols());
    if rows < 2 || cols < 2 {
        return Err(invalid_value(format!(
            "The range {area} must have a row of series names and a first column, and at least one more row and column"
        )));
    }
    let cells = usize::try_from(rows)
        .unwrap_or(usize::MAX)
        .saturating_mul(usize::from(cols));
    if cells > limits.max_table_cells {
        return Err(EditError::new(
            EditErrorKind::Limit,
            format!(
                "The range {area} has more than {} cells",
                limits.max_table_cells
            ),
        ));
    }
    let part = parts.xml(&sheet.path)?;
    let tree = part.tree();
    let grid = Grid::read(&tree)?;
    let strings = book.strings(parts)?;
    let shown = |col: u16, row: u32| -> EditResult<(Cell, Shown)> {
        let at = cell_at(col, row).ok_or_else(|| parse_error("A cell is off the sheet"))?;
        Ok((at, cached_value(&tree, grid.cell(at), &strings)?))
    };
    let number = |col: u16, row: u32| -> EditResult<f64> {
        match shown(col, row)? {
            (at, Shown::Number(text)) => text
                .parse()
                .map_err(|_| parse_error(format!("The cell {at} holds the number {text:?}"))),
            (at, _) => Err(invalid_value(format!("The cell {at} holds no number"))),
        }
    };
    let (first, top) = (area.from().col.get(), area.from().row.get());
    let points = top + 1..=area.to().row.get();
    let mut spec = template.clone();
    let xs = if spec.kind.is_categorical() {
        spec.categories = points
            .clone()
            .map(|row| Ok(shown(first, row)?.1.text()))
            .collect::<EditResult<_>>()?;
        None
    } else {
        Some(
            points
                .clone()
                .map(|row| number(first, row))
                .collect::<EditResult<Vec<f64>>>()?,
        )
    };
    for col in first + 1..=area.to().col.get() {
        let values = points
            .clone()
            .map(|row| number(col, row))
            .collect::<EditResult<_>>()?;
        let mut series = ChartSeries::new(shown(col, top)?.1.text(), values);
        series.x_values.clone_from(&xs);
        spec.series.push(series);
    }
    Ok(spec)
}

fn add_chart(
    parts: &mut Parts<'_>,
    sheet: &SheetRef,
    spec: &ChartSpec,
    placed: &Placed,
) -> EditResult<(String, String)> {
    let types = ContentTypes::load(parts)?;
    let number = free_number(parts, &types, |n| vec![format!("xl/charts/chart{n}.xml")])?;
    let chart = format!("xl/charts/chart{number}.xml");
    parts.add(&chart, xml::chart_space(spec, placed, None).into_bytes())?;
    let (drawing, new_drawing) = attach(parts, &types, &sheet.path, &chart, placed.anchor())?;
    let mut new_parts = vec![(chart.as_str(), xml::CHART_TYPE)];
    if new_drawing {
        new_parts.push((drawing.as_str(), xml::DRAWING_TYPE));
    }
    let types_bytes = markup::apply(&types.part.bytes, vec![types.add(&new_parts)])?;
    parts.replace(&types.part, types_bytes)?;
    Ok((drawing, chart))
}

fn attach(
    parts: &mut Parts<'_>,
    types: &ContentTypes,
    sheet: &str,
    chart: &str,
    at: (u32, u32),
) -> EditResult<(String, bool)> {
    let part = parts.xml(sheet)?;
    let tree = part.tree();
    let sheet_rels = Rels::load(parts, sheet)?;
    if let Some(node) = sheet_drawing(&tree) {
        let path = tree
            .rel_id(node)
            .and_then(|id| sheet_rels.get(id))
            .and_then(|rel| sheet_rels.target(rel))
            .ok_or_else(|| parse_error(format!("The drawing of {sheet} has no relationship")))?;
        let drawing = parts.xml(&path)?;
        let drawing_tree = drawing.tree();
        let is_drawing = drawing_tree.el(0).is_some_and(|root| {
            root.name.local.as_str() == "wsDr"
                && root.name.ns.as_deref() == Some(xml::SHEET_DRAWING_NS)
        });
        if !is_drawing {
            return Err(parse_error(format!(
                "The part {path} is not a worksheet drawing"
            )));
        }
        let rels = Rels::load(parts, &path)?;
        let rel_id = rels.fresh_id()?;
        let prefix = drawing_tree.sibling_name(0, "");
        let anchor = xml::anchor(&prefix, at, next_shape_id(&drawing_tree)?, &rel_id);
        let splice = markup::append_child(&drawing_tree, 0, anchor.as_bytes());
        let bytes = markup::apply(&drawing.bytes, vec![splice])?;
        parts.replace(&drawing, bytes)?;
        rels.append(parts, &rel_id, &xml::rel_type("chart"), chart)?;
        return Ok((path, false));
    }
    let number = free_number(parts, types, |n| {
        vec![format!("xl/drawings/drawing{n}.xml")]
    })?;
    let path = format!("xl/drawings/drawing{number}.xml");
    parts.add(&path, xml::drawing(at, 2, "rId1").into_bytes())?;
    Rels::load(parts, &path)?.append(parts, "rId1", &xml::rel_type("chart"), chart)?;
    let rel_id = sheet_rels.fresh_id()?;
    sheet_rels.append(parts, &rel_id, &xml::rel_type("drawing"), &path)?;
    let element = format!(
        r#"<{} xmlns:r="{}" r:id="{}"/>"#,
        tree.sibling_name(0, "drawing"),
        xml::REL_NS,
        markup::attr(&rel_id)
    )
    .into_bytes();
    let later = tree.children(0).find(|&child| {
        held_elements(&tree, child).into_iter().any(|held| {
            tree.vocab(held) == Vocab::Spreadsheet && AFTER_DRAWING.contains(&tree.local(held))
        })
    });
    let splice = match later {
        Some(next) => {
            let at = tree.outer(next).start;
            Splice {
                range: at..at,
                bytes: element,
            }
        }
        None => markup::append_child(&tree, 0, &element),
    };
    let bytes = markup::apply(&part.bytes, vec![splice])?;
    parts.replace(&part, bytes)?;
    Ok((path, true))
}

fn held_elements(tree: &Tree<'_>, child: usize) -> Vec<usize> {
    let mut held = Vec::new();
    let mut pending = vec![child];
    while let Some(node) = pending.pop() {
        if tree.is(node, Vocab::Compatibility, "AlternateContent") {
            let inner: Vec<usize> = tree
                .children(node)
                .filter(|&branch| {
                    tree.is(branch, Vocab::Compatibility, "Choice")
                        || tree.is(branch, Vocab::Compatibility, "Fallback")
                })
                .flat_map(|branch| tree.children(branch))
                .collect();
            pending.extend(inner.into_iter().rev());
        } else {
            held.push(node);
        }
    }
    held
}

fn sheet_drawing(tree: &Tree<'_>) -> Option<usize> {
    tree.children(0)
        .flat_map(|child| held_elements(tree, child))
        .find(|&held| tree.is(held, Vocab::Spreadsheet, "drawing"))
}

fn check_chart(
    output: &[u8],
    limits: &Limits,
    sheet: &str,
    drawing: &str,
    chart: &str,
) -> EditResult<()> {
    let mut parts = Parts::open(output, limits)?;
    if parts.xml(chart)?.tree().local(0) != "chartSpace" {
        return Err(verify_failed(format!("The part {chart} is not a chart")));
    }
    let part = parts.xml(sheet)?;
    let tree = part.tree();
    let rels = Rels::load(&mut parts, sheet)?;
    let named = sheet_drawing(&tree)
        .and_then(|node| tree.rel_id(node))
        .and_then(|id| rels.get(id))
        .and_then(|rel| rels.target(rel));
    if named.as_deref() != Some(drawing) {
        return Err(verify_failed(format!(
            "The sheet {sheet} does not name the drawing {drawing}"
        )));
    }
    let drawing_rels = Rels::load(&mut parts, drawing)?;
    if !drawing_rels
        .list
        .iter()
        .any(|rel| rel.is("chart") && drawing_rels.target(rel).as_deref() == Some(chart))
    {
        return Err(verify_failed(format!(
            "The drawing {drawing} does not name the chart {chart}"
        )));
    }
    Ok(())
}
