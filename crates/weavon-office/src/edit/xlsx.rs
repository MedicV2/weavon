use std::collections::BTreeMap;
use std::num::NonZeroU32;

use weavon_core::locator::{Cell, FormatFamily, Locator, Part, RowNo};
use weavon_core::revision::EditChange;

use super::fill::Tally;
use super::session::{Parts, Session, text_digest};
use super::types::{
    CellValue, EditError, EditErrorKind, EditOptions, EditOutcome, EditResult, FillMode,
    invalid_value, parse_error, verify_failed,
};
use crate::xlsx::read_without_tables;

mod book;
mod cell_text;
pub(crate) mod chart;
mod rows;
mod sheet;
mod template;

use book::{Book, SheetRef};
use rows::RowEdit;
use sheet::{Area, Grid, Locks, Shown, cell_at, show};

/// The cells that [`XlsxEdit::SetCells`] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CellTarget {
    /// A locator part `SHEET/CELL:CELL`. The sheet is the sheet with that
    /// exact name, or else the one sheet whose name differs only in case.
    Part(Part),
    /// A defined name of the workbook, such as a name for
    /// `'Q1 Sales'!$B$2:$D$9`. The name must name one cell range of one
    /// sheet. Case of ASCII letters does not count.
    Name(String),
}

/// One edit of an XLSX file.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum XlsxEdit {
    /// Writes `values` into the cells of `target`, one inner vector for
    /// each row. The values must have the shape of the range. A cell keeps
    /// its style. A text goes into the cell as an inline string, so the
    /// shared strings of the workbook do not change.
    SetCells {
        /// The cells.
        target: CellTarget,
        /// The values, row by row.
        values: Vec<Vec<CellValue>>,
    },
    /// Replaces `find` with `replace` in the text cells of `target`. A
    /// match can cross the runs of a rich text, and the new text takes the
    /// properties of the run where the match starts. With `all` false,
    /// `find` must occur exactly once in the range. A changed shared string
    /// becomes a new shared string of the cell, so other cells that show the
    /// string keep their text. A formula cell keeps its formula.
    ReplaceText {
        /// The cells.
        target: CellTarget,
        /// The text to find.
        find: String,
        /// The new text.
        replace: String,
        /// Replaces each match.
        all: bool,
    },
    /// Inserts `count` empty rows before row `at` of the sheet `sheet`.
    InsertRows {
        /// The sheet name.
        sheet: String,
        /// The first new row.
        at: RowNo,
        /// The number of rows.
        count: NonZeroU32,
    },
    /// Deletes `count` rows from row `at` of the sheet `sheet`.
    DeleteRows {
        /// The sheet name.
        sheet: String,
        /// The first deleted row.
        at: RowNo,
        /// The number of rows.
        count: NonZeroU32,
    },
}

/// Applies `edit` to the XLSX file `bytes`.
///
/// The edit changes only the parts that it must change, and copies each
/// other archive entry byte for byte. A cell edit in a workbook with
/// formulas makes a spreadsheet program compute the formulas when it opens
/// the file. A formula that the edit writes or removes also removes the
/// calculation chain. A row insert moves each reference of a cell formula
/// to a moved row, and makes a spreadsheet program compute the formulas when
/// it opens the file. A row edit refuses other content that names cells by
/// row, such as a shared formula, a defined name, a table or a chart, and a
/// row delete refuses each formula.
///
/// # Errors
///
/// Returns an [`EditError`] with a stable code, for example
/// `E_NOT_FOUND` for a sheet that does not exist, or `E_UNSUPPORTED_EDIT`
/// for a cell of an array formula.
pub fn edit_xlsx(
    bytes: &[u8],
    edit: &XlsxEdit,
    options: &EditOptions,
) -> Result<EditOutcome, EditError> {
    apply(bytes, edit, options).map_err(|error| error.in_source(options.source_id()))
}

/// Replaces each `{{key}}` placeholder in the text cells of each worksheet
/// of the XLSX file `bytes` with the value of `key`. A cell whose whole
/// text is one placeholder gets the value with its type, so a number stays a
/// number. Other placeholders get the value as text. A filled cell keeps its
/// style, and a sheet with no placeholder keeps its bytes.
///
/// # Errors
///
/// Returns an [`EditError`]. In [`FillMode::Strict`], a placeholder with no
/// value gives `E_UNFILLED_PLACEHOLDER`. A formula value for a placeholder
/// in a longer text gives `E_INVALID_VALUE`.
pub fn fill_xlsx(
    bytes: &[u8],
    values: &BTreeMap<String, CellValue>,
    mode: FillMode,
    options: &EditOptions,
) -> Result<EditOutcome, EditError> {
    fill(bytes, values, mode, options).map_err(|error| error.in_source(options.source_id()))
}

fn apply(bytes: &[u8], edit: &XlsxEdit, options: &EditOptions) -> EditResult<EditOutcome> {
    let target = match edit {
        XlsxEdit::SetCells {
            target: CellTarget::Part(part),
            ..
        } => Some(part),
        _ => None,
    };
    let mut session = Session::open(bytes, options, target)?;
    let book = Book::open(&mut session.parts)?;
    let (sheet, row_edit) = match edit {
        XlsxEdit::SetCells { target, values } => {
            let located = match target {
                CellTarget::Part(part) => session.locator(part.clone()).ok(),
                CellTarget::Name(_) => None,
            };
            let at = |error: EditError, located: &Option<Locator>| match located {
                Some(locator) => error.at(locator.clone()),
                None => error,
            };
            let (sheet, area) =
                resolve(&session, &book, target).map_err(|error| at(error, &located))?;
            let sheet = sheet.clone();
            let located = located.or_else(|| session.locator(area.part(&sheet.name).ok()?).ok());
            let written = set_cells(&mut session, &book, &sheet, area, values)
                .map_err(|error| at(error, &located))?;
            return session.finish(read_without_tables, bytes, |output, limits| {
                check_cells(output, limits, &[written])
            });
        }
        XlsxEdit::ReplaceText {
            target,
            find,
            replace,
            all,
        } => {
            let (sheet, area) = resolve(&session, &book, target)?;
            let sheet = sheet.clone();
            let located = session.locator(area.part(&sheet.name)?)?;
            let written = cell_text::apply(&mut session, &book, &sheet, area, find, replace, *all)
                .map_err(|error| error.at(located))?;
            book::recalculate(&mut session, &book, false)?;
            return session.finish(read_without_tables, bytes, |output, limits| {
                check_cells(output, limits, &[written])
            });
        }
        XlsxEdit::InsertRows { sheet, at, count } => (
            sheet,
            RowEdit::Insert {
                at: at.get(),
                count: count.get(),
            },
        ),
        XlsxEdit::DeleteRows { sheet, at, count } => (
            sheet,
            RowEdit::Delete {
                at: at.get(),
                count: count.get(),
            },
        ),
    };
    let sheet = book.sheet(&session, sheet, None)?.clone();
    let rows = rows::apply(&mut session, &book, &sheet, row_edit)?;
    session.finish(read_without_tables, bytes, |output, limits| {
        rows::check(output, limits, &rows)
    })
}

fn fill(
    bytes: &[u8],
    values: &BTreeMap<String, CellValue>,
    mode: FillMode,
    options: &EditOptions,
) -> EditResult<EditOutcome> {
    let mut session = Session::open(bytes, options, None)?;
    let book = Book::open(&mut session.parts)?;
    let mut tally = Tally::new(values);
    let plans = template::plan(&mut session.parts, &book, &mut tally, options.limits())?;
    session.fill = Some(tally.finish(mode)?);
    let mut written = Vec::new();
    for (sheet, writes) in plans {
        let refs: Vec<(Cell, &CellValue)> =
            writes.iter().map(|(cell, value)| (*cell, value)).collect();
        let cells = write_cells(&mut session, &book, &sheet, &refs)?;
        for change in &cells.cells {
            let locator = session.locator(Area::cell(change.cell).part(&sheet.name)?)?;
            session.changes.push(EditChange::Replaced {
                locator,
                before: text_digest(&change.before.text()),
                after: text_digest(&change.after.text()),
            });
        }
        written.push(cells);
    }
    if !written.is_empty() {
        let formulas = written.iter().any(|cells| cells.formulas);
        book::recalculate(&mut session, &book, formulas)?;
    }
    session.finish(read_without_tables, bytes, |output, limits| {
        check_cells(output, limits, &written)
    })
}

fn resolve<'b>(
    session: &Session<'_>,
    book: &'b Book,
    target: &CellTarget,
) -> EditResult<(&'b SheetRef, Area)> {
    match target {
        CellTarget::Part(part) => {
            part.check_family(FormatFamily::Spreadsheet)
                .map_err(|error| {
                    EditError::new(EditErrorKind::InvalidLocator, error.to_string())
                })?;
            let Part::Range { range } = part else {
                return Err(EditError::new(
                    EditErrorKind::InvalidLocator,
                    format!("A cell edit takes a range `SHEET/CELL:CELL`, not `{part}`"),
                ));
            };
            let area = Area::of(range);
            Ok((
                book.sheet(session, range.sheet().as_str(), Some(area))?,
                area,
            ))
        }
        CellTarget::Name(name) => book.defined(session, name),
    }
}

fn set_cells(
    session: &mut Session<'_>,
    book: &Book,
    sheet: &SheetRef,
    area: Area,
    values: &[Vec<CellValue>],
) -> EditResult<Written> {
    let (rows, cols) = (area.rows(), usize::from(area.cols()));
    if values.len() != usize::try_from(rows).unwrap_or(usize::MAX)
        || values.iter().any(|row| row.len() != cols)
    {
        return Err(invalid_value(format!(
            "The range {area} has {rows} rows of {cols} cells, and the values do not have that shape"
        )));
    }
    let limit = session.options.limits().max_table_cells;
    if values.len().saturating_mul(cols) > limit {
        return Err(EditError::new(
            EditErrorKind::Limit,
            format!("The edit writes more than {limit} cells"),
        ));
    }
    let mut writes = Vec::new();
    for (row, number) in values.iter().zip(area.from().row.get()..) {
        for (value, col) in row.iter().zip(area.from().col.get()..) {
            let cell =
                cell_at(col, number).ok_or_else(|| parse_error("A cell is off the sheet"))?;
            writes.push((cell, value));
        }
    }
    let written = write_cells(session, book, sheet, &writes)?;
    book::recalculate(session, book, written.formulas)?;
    let grid_text = |pick: fn(&CellChange) -> &Shown| {
        let lines: Vec<String> = written
            .cells
            .chunks(cols)
            .map(|line| {
                line.iter()
                    .map(|change| pick(change).text())
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect();
        lines.join("\n")
    };
    let locator = session.locator(area.part(&sheet.name)?)?;
    session.changes.push(EditChange::Replaced {
        locator,
        before: text_digest(&grid_text(|change| &change.before)),
        after: text_digest(&grid_text(|change| &change.after)),
    });
    Ok(written)
}

struct Written {
    path: String,
    cells: Vec<CellChange>,
    formulas: bool,
}

struct CellChange {
    cell: Cell,
    before: Shown,
    after: Shown,
}

fn write_cells(
    session: &mut Session<'_>,
    book: &Book,
    sheet: &SheetRef,
    writes: &[(Cell, &CellValue)],
) -> EditResult<Written> {
    let part = session.parts.xml(&sheet.path)?;
    let tree = part.tree();
    let grid = Grid::read(&tree)?;
    let locks = Locks::read(
        &tree,
        &grid,
        table_headers(&mut session.parts, &sheet.path)?,
    );
    let shared = writes.iter().any(|(cell, _)| {
        grid.cell(*cell)
            .is_some_and(|node| tree.attr(node, "t") == Some("s"))
    });
    let strings = if shared {
        book.strings(&mut session.parts)?
    } else {
        Vec::new()
    };
    let mut cells = Vec::with_capacity(writes.len());
    let mut formulas = false;
    for &(cell, value) in writes {
        locks.check(cell)?;
        let node = grid.cell(cell);
        let before = show(&tree, node, &strings)?;
        formulas |= matches!(before, Shown::Formula(_)) || matches!(value, CellValue::Formula(_));
        cells.push(CellChange {
            cell,
            before,
            after: Shown::of(value)?,
        });
    }
    let bytes = super::markup::apply(&part.bytes, sheet::plan(&tree, &grid, writes)?)?;
    session.parts.replace(&part, bytes)?;
    Ok(Written {
        path: sheet.path.clone(),
        cells,
        formulas,
    })
}

fn table_headers(parts: &mut Parts<'_>, path: &str) -> EditResult<Vec<Area>> {
    let rels = super::opc::Rels::load(parts, path)?;
    let mut headers = Vec::new();
    for rel in rels.list.iter().filter(|rel| rel.is("table")) {
        let Some(target) = rels.target(rel) else {
            continue;
        };
        let table = parts.xml(&target)?;
        let tree = table.tree();
        let header_rows = tree
            .attr(0, "headerRowCount")
            .map_or(Some(1), |count| count.trim().parse::<u32>().ok());
        if let (Some(area), Some(1..)) = (tree.attr(0, "ref").and_then(Area::parse), header_rows) {
            let top_right = Cell {
                col: area.to().col,
                row: area.from().row,
            };
            headers.extend(Area::new(area.from(), top_right));
        }
    }
    Ok(headers)
}

fn check_cells(output: &[u8], limits: &weavon_core::Limits, written: &[Written]) -> EditResult<()> {
    let mut parts = Parts::open(output, limits)?;
    let mut strings = None;
    for sheet in written {
        let part = parts.xml(&sheet.path)?;
        let tree = part.tree();
        let grid = Grid::read(&tree)?;
        for change in &sheet.cells {
            let node = grid.cell(change.cell);
            if strings.is_none() && node.is_some_and(|node| tree.attr(node, "t") == Some("s")) {
                let book = Book::open(&mut parts)?;
                strings = Some(book.strings(&mut parts)?);
            }
            if show(&tree, node, strings.as_deref().unwrap_or_default())? != change.after {
                return Err(verify_failed(format!(
                    "The cell {} of {} does not show the written value",
                    change.cell, sheet.path
                )));
            }
        }
    }
    Ok(())
}
