use weavon_archive::xml::Splice;
use weavon_core::locator::{Cell, ColNo, Part, RowNo};
use weavon_core::revision::{AddressMove, EditChange, Sha256Digest};

use super::book::{Book, SheetRef};
use super::sheet::{Area, Grid, RowAt, cell_at};
use crate::edit::markup;
use crate::edit::opc::{CONTENT_TYPES, ContentTypes, Rels, is_rels_part};
use crate::edit::session::{Parts, Session, text_digest};
use crate::edit::tree::{Tree, Vocab};
use crate::edit::types::{EditResult, invalid_value, parse_error, unsupported, verify_failed};

mod formula;

const ROW_BOUND: &[&str] = &[
    "hyperlinks",
    "conditionalFormatting",
    "dataValidations",
    "tableParts",
    "autoFilter",
    "sortState",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "ignoredErrors",
    "protectedRanges",
    "scenarios",
    "rowBreaks",
    "oleObjects",
    "controls",
    "cellWatches",
    "dataConsolidate",
    "smartTags",
    "customSheetViews",
    "webPublishItems",
    "extLst",
];

const ROW_FREE_RELS: &[&str] = &["printerSettings", "image"];

const FORMULAS: &[&str] = &["f", "formula", "formula1", "formula2"];

const CHART_RELS: &[&str] = &["chart", "chartEx", "chartsheet"];

const CHART_TYPES: &[&str] = &[
    "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
    "application/vnd.ms-office.chartex+xml",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml",
];

#[derive(Debug, Clone, Copy)]
pub(super) enum RowEdit {
    Insert { at: u32, count: u32 },
    Delete { at: u32, count: u32 },
}

impl RowEdit {
    fn map(self, number: u32) -> Option<u32> {
        match self {
            RowEdit::Insert { at, count } if number >= at => number.checked_add(count),
            RowEdit::Delete { at, count } if number >= at => {
                (number - at >= count).then(|| number - count)
            }
            _ => Some(number),
        }
    }

    fn area(self, area: Area) -> Option<Area> {
        let (top, bottom) = (area.from().row.get(), area.to().row.get());
        let (top, bottom) = match self {
            RowEdit::Insert { .. } => (self.map(top)?, self.map(bottom)?),
            RowEdit::Delete { at, .. } => (
                self.map(top).unwrap_or(at),
                self.map(bottom).unwrap_or(at - 1),
            ),
        };
        if top > bottom {
            return None;
        }
        Area::new(
            cell_at(area.from().col.get(), top)?,
            cell_at(area.to().col.get(), bottom)?,
        )
    }
}

pub(super) struct NewRows {
    pub(super) path: String,
    rows: Vec<RowCells>,
    formulas: Vec<(String, Vec<String>)>,
}

#[derive(PartialEq, Eq)]
struct RowCells {
    number: u32,
    cols: Vec<u16>,
}

impl RowCells {
    fn of(number: u32, row: &RowAt) -> Self {
        RowCells {
            number,
            cols: row.cells.iter().map(|cell| cell.col).collect(),
        }
    }
}

pub(super) fn check(
    output: &[u8],
    limits: &weavon_core::Limits,
    expected: &NewRows,
) -> EditResult<()> {
    let mut parts = Parts::open(output, limits)?;
    let part = parts.xml(&expected.path)?;
    let tree = part.tree();
    let rows: Vec<RowCells> = Grid::read(&tree)?
        .rows
        .iter()
        .map(|row| RowCells::of(row.number, row))
        .collect();
    if rows != expected.rows {
        return Err(verify_failed(
            "The rows of the sheet are not at the expected positions",
        ));
    }
    for (path, texts) in &expected.formulas {
        let part = parts.xml(path)?;
        if formula_texts(&part.tree()) != *texts {
            return Err(verify_failed(format!(
                "The formulas of {path} do not name the moved rows"
            )));
        }
    }
    Ok(())
}

fn formula_texts(tree: &Tree<'_>) -> Vec<String> {
    tree.find(Vocab::Spreadsheet, "f")
        .map(|node| {
            tree.el(node)
                .map(|el| el.text().to_string())
                .unwrap_or_default()
        })
        .collect()
}

pub(super) fn apply(
    session: &mut Session<'_>,
    book: &Book,
    sheet: &SheetRef,
    edit: RowEdit,
) -> EditResult<NewRows> {
    let (RowEdit::Insert { at, count } | RowEdit::Delete { at, count }) = edit;
    let last = at
        .checked_add(count - 1)
        .filter(|&last| last <= RowNo::MAX)
        .ok_or_else(|| {
            invalid_value(format!(
                "{count} rows from row {at} go past the last row, {}",
                RowNo::MAX
            ))
        })?;
    refuse_dependents(&mut session.parts, book, sheet, edit)?;
    let part = session.parts.xml(&sheet.path)?;
    let tree = part.tree();
    let grid = Grid::read(&tree)?;
    if let Some(row) = grid.rows.iter().find(|row| !row.explicit) {
        return Err(unsupported(format!(
            "Row {} has no reference, so the rows cannot move",
            row.number
        )));
    }
    if let (RowEdit::Insert { .. }, Some(row)) = (edit, grid.rows.last())
        && edit
            .map(row.number)
            .is_none_or(|number| number > RowNo::MAX)
    {
        return Err(invalid_value(format!(
            "Row {} would move past the last row, {}",
            row.number,
            RowNo::MAX
        )));
    }
    let mut splices = Vec::new();
    let mut removed = Vec::new();
    let mut moved = Vec::new();
    let mut rows = Vec::new();
    for row in &grid.rows {
        let Some(number) = edit.map(row.number) else {
            removed.extend_from_slice(tree.slice(tree.outer(row.node)));
            splices.push(markup::remove(&tree, row.node));
            continue;
        };
        rows.push(RowCells::of(number, row));
        if number == row.number {
            continue;
        }
        moved.push((row.number, number));
        splices.push(markup::set_attr(&tree, row.node, "r", &number.to_string()));
        for cell in row.cells.iter().filter(|cell| cell.explicit) {
            let reference = cell_at(cell.col, number)
                .ok_or_else(|| parse_error("A cell moved off the sheet"))?;
            splices.push(markup::set_attr(
                &tree,
                cell.node,
                "r",
                &reference.to_string(),
            ));
        }
    }
    splices.extend(area_edits(&tree, edit)?);
    let mut formulas = Vec::new();
    let (moves, texts) = formula_moves(&tree, &sheet.name, true, edit)?;
    splices.extend(moves);
    if !texts.is_empty() {
        formulas.push((sheet.path.clone(), texts));
    }
    let bytes = markup::apply(&part.bytes, splices)?;
    session.parts.replace(&part, bytes)?;
    for other in book.sheets.iter().filter(|other| other.path != sheet.path) {
        if !session.parts.has(&other.path) {
            continue;
        }
        let part = session.parts.xml(&other.path)?;
        let (moves, texts) = formula_moves(&part.tree(), &sheet.name, false, edit)?;
        if !moves.is_empty() {
            let bytes = markup::apply(&part.bytes, moves)?;
            session.parts.replace(&part, bytes)?;
            formulas.push((other.path.clone(), texts));
        }
    }
    if !formulas.is_empty() {
        super::book::recalculate(session, book, true)?;
    }
    record(session, sheet, edit, last, &removed, &moved)?;
    Ok(NewRows {
        path: sheet.path.clone(),
        rows,
        formulas,
    })
}

fn formula_moves(
    tree: &Tree<'_>,
    sheet: &str,
    on_edited_sheet: bool,
    edit: RowEdit,
) -> EditResult<(Vec<Splice>, Vec<String>)> {
    let mut splices = Vec::new();
    let mut texts = Vec::new();
    for node in tree.find(Vocab::Spreadsheet, "f") {
        let kind = tree.attr(node, "t").unwrap_or("normal");
        let text = tree
            .el(node)
            .map(|el| el.text().to_string())
            .unwrap_or_default();
        let moved = formula::shift(&text, sheet, on_edited_sheet, edit)?;
        if matches!(kind, "shared" | "dataTable") && (on_edited_sheet || moved.is_some()) {
            return Err(unsupported(format!(
                "The sheet has a {kind} formula, and a row edit does not rewrite it"
            )));
        }
        if on_edited_sheet
            && kind == "array"
            && let Some(old) = tree.attr(node, "ref").and_then(Area::parse)
        {
            let new = edit.area(old).ok_or_else(|| {
                invalid_value(format!(
                    "The array formula {old} would move past the last row, {}",
                    RowNo::MAX
                ))
            })?;
            if new != old {
                splices.push(markup::set_attr(tree, node, "ref", &new.to_string()));
            }
        }
        if let (Some(moved), Some(inner)) = (&moved, tree.inner(node)) {
            splices.push(Splice {
                range: inner,
                bytes: markup::text(moved).into_bytes(),
            });
        }
        texts.push(moved.unwrap_or(text));
    }
    Ok((splices, texts))
}

fn area_edits(tree: &Tree<'_>, edit: RowEdit) -> EditResult<Vec<Splice>> {
    let mut splices = Vec::new();
    if let Some(dimension) = tree.child(0, Vocab::Spreadsheet, "dimension")
        && let Some(old) = tree.attr(dimension, "ref").and_then(Area::parse)
    {
        let new = match edit {
            RowEdit::Insert { .. } => {
                let moved = |cell: Cell| {
                    let row = edit
                        .map(cell.row.get())
                        .map_or(RowNo::MAX, |row| row.min(RowNo::MAX));
                    cell_at(cell.col.get(), row)
                };
                moved(old.from())
                    .zip(moved(old.to()))
                    .and_then(|(from, to)| Area::new(from, to))
            }
            RowEdit::Delete { .. } => edit.area(old),
        }
        .map_or_else(|| "A1".to_owned(), |area| area.to_string());
        if new != old.to_string() {
            splices.push(markup::set_attr(tree, dimension, "ref", &new));
        }
    }
    let Some(list) = tree.child(0, Vocab::Spreadsheet, "mergeCells") else {
        return Ok(splices);
    };
    let merges: Vec<usize> = tree
        .children(list)
        .filter(|&merge| tree.is(merge, Vocab::Spreadsheet, "mergeCell"))
        .collect();
    let mut kept = 0;
    let mut edits = Vec::new();
    for &merge in &merges {
        let Some(old) = tree.attr(merge, "ref").and_then(Area::parse) else {
            kept += 1;
            continue;
        };
        let new = edit.area(old);
        if let (RowEdit::Insert { .. }, None) = (edit, new) {
            return Err(invalid_value(format!(
                "The merged cells {old} would move past the last row, {}",
                RowNo::MAX
            )));
        }
        match new.filter(|area| area.from() != area.to()) {
            Some(new) => {
                kept += 1;
                if new != old {
                    edits.push(markup::set_attr(tree, merge, "ref", &new.to_string()));
                }
            }
            None => edits.push(markup::remove(tree, merge)),
        }
    }
    if kept == 0 && !merges.is_empty() {
        splices.push(markup::remove(tree, list));
        return Ok(splices);
    }
    splices.extend(edits);
    if kept != merges.len() && tree.attr(list, "count").is_some() {
        splices.push(markup::set_attr(tree, list, "count", &kept.to_string()));
    }
    Ok(splices)
}

fn record(
    session: &mut Session<'_>,
    sheet: &SheetRef,
    edit: RowEdit,
    last: u32,
    removed: &[u8],
    moved: &[(u32, u32)],
) -> EditResult<()> {
    let rows = |from: u32, to: u32| -> EditResult<Part> {
        let first = cell_at(1, from).ok_or_else(|| parse_error("A row is not on the sheet"))?;
        let last =
            cell_at(ColNo::MAX, to).ok_or_else(|| parse_error("A row is not on the sheet"))?;
        Area::new(first, last)
            .ok_or_else(|| parse_error("The rows are in the wrong order"))?
            .part(&sheet.name)
    };
    let change = match edit {
        RowEdit::Insert { at, .. } => EditChange::Inserted {
            locator: session.locator(rows(at, last)?)?,
            after: text_digest(""),
        },
        RowEdit::Delete { at, .. } => EditChange::Removed {
            locator: session.locator(rows(at, last)?)?,
            before: Sha256Digest::of(removed),
        },
    };
    session.changes.push(change);
    for &(old, new) in moved {
        let movement = AddressMove::new(
            session.locator(rows(old, old)?)?,
            session.locator(rows(new, new)?)?,
        );
        session.moves.push(movement);
    }
    Ok(())
}

fn refuse_dependents(
    parts: &mut Parts<'_>,
    book: &Book,
    sheet: &SheetRef,
    edit: RowEdit,
) -> EditResult<()> {
    let tree = book.workbook.tree();
    if tree.child(0, Vocab::Spreadsheet, "pivotCaches").is_some() {
        return Err(unsupported(
            "The workbook has pivot tables, which a row edit would break",
        ));
    }
    let lower = sheet.name.to_lowercase();
    let mentions = [
        format!("{lower}!"),
        format!("'{}'!", lower.replace('\'', "''")),
    ];
    let index = book
        .sheets
        .iter()
        .position(|known| known.path == sheet.path);
    let position = |name: &str| {
        let name = name.to_lowercase();
        book.sheets
            .iter()
            .position(|known| known.name.to_lowercase() == name)
    };
    let covers = |(first, last): &(String, String)| match (position(first), position(last), index) {
        (Some(first), Some(last), Some(index)) => {
            (first.min(last)..=first.max(last)).contains(&index)
        }
        _ => true,
    };
    for name in tree.find(Vocab::Spreadsheet, "definedName") {
        let local = tree
            .attr(name, "localSheetId")
            .and_then(|id| id.trim().parse::<usize>().ok());
        let text = tree
            .el(name)
            .map(|el| el.text().to_string())
            .unwrap_or_default();
        let lower = text.to_lowercase();
        if (local.is_some() && local == index)
            || mentions
                .iter()
                .any(|mention| lower.contains(mention.as_str()))
            || sheet_spans(&text).iter().any(covers)
        {
            return Err(unsupported(format!(
                "The defined name {:?} names the sheet, and a row edit does not rewrite it",
                tree.attr(name, "name").unwrap_or_default()
            )));
        }
    }
    if let Some(chart) = parts.names().iter().find(|name| {
        let name = name.to_ascii_lowercase();
        name.starts_with("charts/") || name.contains("/charts/")
    }) {
        return Err(unsupported(format!(
            "The chart {chart} can name cells, and a row edit does not rewrite it"
        )));
    }
    if parts.has(CONTENT_TYPES) {
        let types = ContentTypes::load(parts)?;
        let declared = types.part.tree();
        if let Some(kind) = declared
            .find(Vocab::ContentTypes, "Override")
            .chain(declared.find(Vocab::ContentTypes, "Default"))
            .filter_map(|node| declared.attr(node, "ContentType"))
            .find(|kind| {
                let kind = kind.split(';').next().unwrap_or_default().trim();
                CHART_TYPES
                    .iter()
                    .any(|chart| kind.eq_ignore_ascii_case(chart))
            })
        {
            return Err(unsupported(format!(
                "The package has a part of the content type {kind}, which can name cells, and a row edit does not rewrite it"
            )));
        }
    }
    let rels_parts: Vec<String> = parts
        .names()
        .iter()
        .filter(|name| is_rels_part(name))
        .cloned()
        .collect();
    for name in rels_parts {
        let rels = Rels::load_part(parts, &name)?;
        if let Some(rel) = rels
            .list
            .iter()
            .find(|rel| CHART_RELS.iter().any(|kind| rel.is(kind)))
        {
            return Err(unsupported(format!(
                "The part {} has a part of the type {}, which can name cells, and a row edit does not rewrite it",
                rels.owner, rel.kind
            )));
        }
    }
    let present: Vec<&SheetRef> = book
        .sheets
        .iter()
        .filter(|known| parts.has(&known.path))
        .collect();
    for other in present {
        let part = parts.xml(&other.path)?;
        let tree = part.tree();
        if let Some(found) = (0..)
            .map_while(|idx| tree.node(idx).map(|_| idx))
            .find(|&idx| {
                let local = tree.local(idx);
                tree.vocab(idx) == Vocab::Spreadsheet
                    && FORMULAS.contains(&local)
                    && !(local == "f" && matches!(edit, RowEdit::Insert { .. }))
            })
        {
            return Err(unsupported(format!(
                "The sheet {:?} has a formula in {}, and a row edit does not rewrite formulas",
                other.name,
                tree.local(found)
            )));
        }
        if other.path != sheet.path {
            continue;
        }
        if let Some(found) = tree.children(0).find(|&child| {
            tree.vocab(child) == Vocab::Spreadsheet && ROW_BOUND.contains(&tree.local(child))
        }) {
            return Err(unsupported(format!(
                "The sheet has {}, which names cells by row",
                tree.local(found)
            )));
        }
    }
    let rels = Rels::load(parts, &sheet.path)?;
    if let Some(rel) = rels
        .list
        .iter()
        .find(|rel| !ROW_FREE_RELS.iter().any(|kind| rel.is(kind)))
    {
        return Err(unsupported(format!(
            "The sheet has a part of the type {}, which a row edit would break",
            rel.kind
        )));
    }
    Ok(())
}

fn sheet_spans(text: &str) -> Vec<(String, String)> {
    let mut spans = Vec::new();
    let mut name = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' | '"' => {
                name.clear();
                while let Some(inner) = chars.next() {
                    if inner != ch {
                        name.push(inner);
                    } else if chars.next_if_eq(&ch).is_some() {
                        name.push(ch);
                    } else {
                        break;
                    }
                }
                if ch == '"' {
                    name.clear();
                }
            }
            '!' => {
                if let Some((first, last)) = name.split_once(':') {
                    spans.push((first.to_owned(), last.to_owned()));
                }
                name.clear();
            }
            _ if ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':') => name.push(ch),
            _ => name.clear(),
        }
    }
    spans
}
