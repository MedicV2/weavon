use std::collections::BTreeMap;
use std::ops::Range;

use weavon_archive::xml::Splice;
use weavon_core::locator::Cell;
use weavon_core::revision::EditChange;

use super::book::{Book, SheetRef};
use super::sheet::{Area, Grid, Locks, Shown, cell_at, check_cell_text, item_text, needs_preserve};
use super::{CellChange, Written, table_headers};
use crate::edit::markup;
use crate::edit::session::{Session, text_digest};
use crate::edit::tree::{Tree, Vocab};
use crate::edit::types::{
    EditError, EditErrorKind, EditResult, invalid_value, not_found, parse_error, unsupported,
};

enum Item {
    Shared { index: usize },
    Inline { node: usize },
}

struct Found {
    cell: Cell,
    node: usize,
    item: Item,
    before: String,
    count: usize,
}

pub(super) fn apply(
    session: &mut Session<'_>,
    book: &Book,
    sheet: &SheetRef,
    area: Area,
    find: &str,
    replace: &str,
    all: bool,
) -> EditResult<Written> {
    if find.is_empty() {
        return Err(invalid_value("The text to find is empty"));
    }
    check_cell_text(replace)?;
    let part = session.parts.xml(&sheet.path)?;
    let tree = part.tree();
    let grid = Grid::read(&tree)?;
    let strings_path = book.strings_path(&session.parts);
    let strings = book.strings(&mut session.parts)?;
    let found = find_cells(&tree, &grid, area, &strings, find)?;
    match found.iter().map(|cell| cell.count).sum::<usize>() {
        0 => return Err(not_found(format!("The text {find:?} does not occur"))),
        1 => {}
        _ if all => {}
        count => {
            let mut error = EditError::new(
                EditErrorKind::AmbiguousLocator,
                format!("The text {find:?} occurs {count} times, not once"),
            );
            for cell in &found {
                error = error.with_secondary(
                    session.locator(Area::cell(cell.cell).part(&sheet.name)?)?,
                    format!("The cell has {} of the matches", cell.count),
                );
            }
            return Err(error);
        }
    }
    let locks = Locks::read(
        &tree,
        &grid,
        table_headers(&mut session.parts, &sheet.path)?,
    );
    let mut splices = Vec::new();
    let mut new_index: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cells = Vec::with_capacity(found.len());
    for cell in &found {
        locks.check(cell.cell)?;
        let after = cell.before.replace(find, replace);
        check_cell_text(&after)?;
        match cell.item {
            Item::Inline { node } => splices.extend(cut(&tree, node, find, replace)?),
            Item::Shared { index } => {
                let next = strings.len() + new_index.len();
                let index = *new_index.entry(index).or_insert(next);
                let value = tree
                    .child(cell.node, Vocab::Spreadsheet, "v")
                    .and_then(|value| tree.inner(value))
                    .ok_or_else(|| parse_error(format!("The cell {} has no value", cell.cell)))?;
                splices.push(Splice {
                    range: value,
                    bytes: index.to_string().into_bytes(),
                });
            }
        }
        let locator = session.locator(Area::cell(cell.cell).part(&sheet.name)?)?;
        session.changes.push(EditChange::Replaced {
            locator,
            before: text_digest(&cell.before),
            after: text_digest(&after),
        });
        cells.push(CellChange {
            cell: cell.cell,
            before: Shown::Text(cell.before.clone()),
            after: Shown::Text(after),
        });
    }
    if let Some(path) = strings_path.filter(|_| !new_index.is_empty()) {
        add_strings(session, &path, &new_index, find, replace)?;
    }
    let bytes = markup::apply(&part.bytes, splices)?;
    session.parts.replace(&part, bytes)?;
    Ok(Written {
        path: sheet.path.clone(),
        cells,
        formulas: false,
    })
}

fn find_cells(
    tree: &Tree<'_>,
    grid: &Grid,
    area: Area,
    strings: &[String],
    find: &str,
) -> EditResult<Vec<Found>> {
    let (from, to) = (area.from(), area.to());
    let mut found = Vec::new();
    for row in grid
        .rows
        .iter()
        .filter(|row| (from.row.get()..=to.row.get()).contains(&row.number))
    {
        for at in row
            .cells
            .iter()
            .filter(|at| (from.col.get()..=to.col.get()).contains(&at.col))
        {
            let node = at.node;
            if tree.child(node, Vocab::Spreadsheet, "f").is_some() {
                continue;
            }
            let (item, before) = match tree.attr(node, "t") {
                Some("inlineStr") => {
                    let Some(item) = tree.child(node, Vocab::Spreadsheet, "is") else {
                        continue;
                    };
                    (Item::Inline { node: item }, item_text(tree, item))
                }
                Some("s") => {
                    let index = tree
                        .child(node, Vocab::Spreadsheet, "v")
                        .and_then(|value| tree.el(value))
                        .and_then(|el| el.text().trim().parse::<usize>().ok());
                    let Some((index, text)) =
                        index.and_then(|index| Some((index, strings.get(index)?)))
                    else {
                        return Err(parse_error(format!(
                            "The cell in row {} names a missing shared string",
                            row.number
                        )));
                    };
                    (Item::Shared { index }, text.clone())
                }
                _ => continue,
            };
            let count = before.matches(find).count();
            if count > 0 {
                found.push(Found {
                    cell: cell_at(at.col, row.number)
                        .ok_or_else(|| parse_error("A cell is off the sheet"))?,
                    node,
                    item,
                    before,
                    count,
                });
            }
        }
    }
    Ok(found)
}

fn add_strings(
    session: &mut Session<'_>,
    path: &str,
    new_index: &BTreeMap<usize, usize>,
    find: &str,
    replace: &str,
) -> EditResult<()> {
    let part = session.parts.xml(path)?;
    let tree = part.tree();
    let items: Vec<usize> = tree
        .children(0)
        .filter(|&item| tree.is(item, Vocab::Spreadsheet, "si"))
        .collect();
    let mut order: Vec<(usize, usize)> = new_index.iter().map(|(&old, &new)| (new, old)).collect();
    order.sort_unstable();
    let mut added = Vec::new();
    for (_, old) in order {
        let item = *items
            .get(old)
            .ok_or_else(|| parse_error(format!("The shared string {old} is missing")))?;
        let edits = cut(&tree, item, find, replace)?;
        added.extend(markup::apply_within(&tree, tree.outer(item), edits)?);
    }
    let insert = match tree.child(0, Vocab::Spreadsheet, "extLst") {
        Some(ext) => {
            let at = tree.outer(ext).start;
            Splice {
                range: at..at,
                bytes: added,
            }
        }
        None => markup::append_child(&tree, 0, &added),
    };
    let mut edits = vec![insert];
    if tree.attr(0, "uniqueCount").is_some() {
        let unique = items.len() + new_index.len();
        edits.push(markup::set_attr(
            &tree,
            0,
            "uniqueCount",
            &unique.to_string(),
        ));
    }
    let bytes = markup::apply(&part.bytes, edits)?;
    session.parts.replace(&part, bytes)
}

fn cut(tree: &Tree<'_>, item: usize, find: &str, replace: &str) -> EditResult<Vec<Splice>> {
    if tree.child(item, Vocab::Spreadsheet, "rPh").is_some() {
        return Err(unsupported(
            "The string has a phonetic reading guide, and a text replace does not rewrite it",
        ));
    }
    let mut pieces: Vec<(usize, Option<usize>, Range<usize>)> = Vec::new();
    let mut logical = String::new();
    for child in tree.children(item) {
        let (text, run) = if tree.is(child, Vocab::Spreadsheet, "t") {
            (Some(child), None)
        } else if tree.is(child, Vocab::Spreadsheet, "r") {
            (tree.child(child, Vocab::Spreadsheet, "t"), Some(child))
        } else {
            (None, None)
        };
        if let Some(text) = text {
            let start = logical.len();
            logical.push_str(&tree.el(text).map(|el| el.text()).unwrap_or_default());
            pieces.push((text, run, start..logical.len()));
        }
    }
    let matches: Vec<Range<usize>> = logical
        .match_indices(find)
        .map(|(start, found)| start..start + found.len())
        .collect();
    let slice = |range: Range<usize>| logical.get(range).unwrap_or_default();
    let mut splices = Vec::new();
    for (text, run, piece) in pieces {
        let mut cuts = matches
            .iter()
            .filter(|found| found.start < piece.end && found.end > piece.start)
            .peekable();
        if cuts.peek().is_none() {
            continue;
        }
        let mut new = String::new();
        let mut at = piece.start;
        for found in cuts {
            new.push_str(slice(at..found.start.max(piece.start)));
            if found.start >= piece.start {
                new.push_str(replace);
            }
            at = found.end.min(piece.end);
        }
        new.push_str(slice(at..piece.end));
        match (run, tree.inner(text)) {
            (Some(run), _) if new.is_empty() => splices.push(markup::remove(tree, run)),
            (_, Some(inner)) => {
                if needs_preserve(&new) {
                    splices.push(markup::set_attr(tree, text, "xml:space", "preserve"));
                }
                splices.push(Splice {
                    range: inner,
                    bytes: markup::text(&new).into_bytes(),
                });
            }
            (_, None) => {}
        }
    }
    Ok(splices)
}
