use std::collections::BTreeMap;
use std::fmt;

use weavon_archive::xml::Splice;
use weavon_core::locator::{Cell, CellRange, ColNo, Part, RowNo, SheetName};

use crate::edit::markup;
use crate::edit::tree::{Tree, Vocab};
use crate::edit::types::{CellValue, EditResult, invalid_value, parse_error, unsupported};

/// Excel stores at most 32,767 characters in a cell.
pub(super) const MAX_TEXT_CHARS: usize = 32_767;
/// Excel accepts a formula of at most 8,192 characters.
const MAX_FORMULA_CHARS: usize = 8_192;

/// The attributes of a cell that describe its value: the type, and the
/// cell and value metadata.
const VALUE_ATTRS: [&str; 3] = ["t", "cm", "vm"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Area {
    from: Cell,
    to: Cell,
}

impl Area {
    pub(super) fn new(from: Cell, to: Cell) -> Option<Area> {
        (from.col <= to.col && from.row <= to.row).then_some(Area { from, to })
    }

    pub(super) fn cell(cell: Cell) -> Area {
        Area {
            from: cell,
            to: cell,
        }
    }

    pub(super) fn of(range: &CellRange) -> Area {
        Area {
            from: range.from(),
            to: range.to(),
        }
    }

    pub(super) fn parse(text: &str) -> Option<Area> {
        let (from, to) = text.split_once(':').unwrap_or((text, text));
        Area::new(parse_cell(from)?, parse_cell(to)?)
    }

    pub(super) fn from(&self) -> Cell {
        self.from
    }

    pub(super) fn to(&self) -> Cell {
        self.to
    }

    pub(super) fn contains(&self, cell: Cell) -> bool {
        (self.from.col..=self.to.col).contains(&cell.col)
            && (self.from.row..=self.to.row).contains(&cell.row)
    }

    pub(super) fn rows(&self) -> u32 {
        self.to.row.get() - self.from.row.get() + 1
    }

    pub(super) fn cols(&self) -> u16 {
        self.to.col.get() - self.from.col.get() + 1
    }

    pub(super) fn part(self, sheet: &str) -> EditResult<Part> {
        let sheet = SheetName::new(sheet).map_err(|error| parse_error(error.to_string()))?;
        let range = CellRange::new(sheet, self.from, self.to)
            .map_err(|error| parse_error(error.to_string()))?;
        Ok(Part::Range { range })
    }

    fn with(self, cell: Cell) -> Area {
        Area {
            from: Cell {
                col: self.from.col.min(cell.col),
                row: self.from.row.min(cell.row),
            },
            to: Cell {
                col: self.to.col.max(cell.col),
                row: self.to.row.max(cell.row),
            },
        }
    }
}

impl fmt::Display for Area {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.from == self.to {
            write!(f, "{}", self.from)
        } else {
            write!(f, "{}:{}", self.from, self.to)
        }
    }
}

pub(super) fn parse_cell(text: &str) -> Option<Cell> {
    let text = text.trim();
    let text = text.strip_prefix('$').unwrap_or(text);
    let split = text.find(|ch: char| !ch.is_ascii_alphabetic())?;
    let (letters, digits) = text.split_at(split);
    let digits = digits.strip_prefix('$').unwrap_or(digits);
    if letters.is_empty() || letters.len() > 3 || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let col = letters.bytes().fold(0_u32, |col, letter| {
        col * 26 + u32::from(letter.to_ascii_uppercase() - b'A' + 1)
    });
    Some(Cell {
        col: ColNo::new(u16::try_from(col).ok()?)?,
        row: RowNo::new(digits.parse().ok()?)?,
    })
}

pub(super) fn cell_at(col: u16, row: u32) -> Option<Cell> {
    Some(Cell {
        col: ColNo::new(col)?,
        row: RowNo::new(row)?,
    })
}

pub(super) struct Grid {
    pub(super) data: usize,
    pub(super) rows: Vec<RowAt>,
}

pub(super) struct RowAt {
    pub(super) node: usize,
    pub(super) number: u32,
    pub(super) explicit: bool,
    pub(super) cells: Vec<CellAt>,
}

pub(super) struct CellAt {
    pub(super) node: usize,
    pub(super) col: u16,
    pub(super) explicit: bool,
}

impl Grid {
    pub(super) fn read(tree: &Tree<'_>) -> EditResult<Grid> {
        if !tree.is(0, Vocab::Spreadsheet, "worksheet") {
            return Err(parse_error("The part is not a SpreadsheetML worksheet"));
        }
        let data = tree
            .child(0, Vocab::Spreadsheet, "sheetData")
            .ok_or_else(|| parse_error("The worksheet has no sheetData"))?;
        let mut rows = Vec::new();
        let mut last = 0_u32;
        for node in tree.children(data) {
            if !tree.is(node, Vocab::Spreadsheet, "row") {
                continue;
            }
            let explicit = tree.attr(node, "r");
            let number = match explicit {
                Some(r) => r.trim().parse::<u32>().ok().filter(|&number| number > last),
                None => last.checked_add(1),
            }
            .filter(|&number| RowNo::new(number).is_some())
            .ok_or_else(|| {
                parse_error(format!(
                    "The worksheet has a row out of order after row {last}"
                ))
            })?;
            last = number;
            let cells = Self::cells(tree, node, number)?;
            rows.push(RowAt {
                node,
                number,
                explicit: explicit.is_some(),
                cells,
            });
        }
        Ok(Grid { data, rows })
    }

    fn cells(tree: &Tree<'_>, row: usize, number: u32) -> EditResult<Vec<CellAt>> {
        let mut cells = Vec::new();
        let mut last = 0_u16;
        for node in tree.children(row) {
            if !tree.is(node, Vocab::Spreadsheet, "c") {
                continue;
            }
            let explicit = tree.attr(node, "r");
            let col = match explicit {
                Some(r) => parse_cell(r)
                    .filter(|cell| cell.row.get() == number && cell.col.get() > last)
                    .map(|cell| cell.col.get()),
                None => last.checked_add(1).filter(|&col| ColNo::new(col).is_some()),
            }
            .ok_or_else(|| parse_error(format!("Row {number} has a cell out of order")))?;
            last = col;
            cells.push(CellAt {
                node,
                col,
                explicit: explicit.is_some(),
            });
        }
        Ok(cells)
    }

    pub(super) fn row(&self, number: u32) -> Option<&RowAt> {
        self.rows
            .binary_search_by_key(&number, |row| row.number)
            .ok()
            .and_then(|at| self.rows.get(at))
    }

    pub(super) fn cell(&self, cell: Cell) -> Option<usize> {
        let row = self.row(cell.row.get())?;
        let at = row
            .cells
            .binary_search_by_key(&cell.col.get(), |found| found.col)
            .ok()?;
        row.cells.get(at).map(|found| found.node)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Shown {
    Empty,
    Text(String),
    Number(String),
    Bool(bool),
    Formula(String),
    Error(String),
}

impl Shown {
    pub(super) fn text(&self) -> String {
        match self {
            Shown::Empty => String::new(),
            Shown::Text(text) | Shown::Number(text) | Shown::Error(text) => text.clone(),
            Shown::Bool(true) => "TRUE".to_owned(),
            Shown::Bool(false) => "FALSE".to_owned(),
            Shown::Formula(formula) => format!("={formula}"),
        }
    }

    pub(super) fn of(value: &CellValue) -> EditResult<Shown> {
        Ok(match value {
            CellValue::Empty => Shown::Empty,
            CellValue::Text(text) => Shown::Text(text.clone()),
            CellValue::Number(number) => Shown::Number(number_text(*number)?),
            CellValue::Bool(value) => Shown::Bool(*value),
            CellValue::Formula(formula) => Shown::Formula(formula_text(formula)?.to_owned()),
        })
    }
}

/// A phonetic run `rPh` holds a reading guide, not cell text, so the text
/// of an `si` or `is` item skips it.
pub(super) fn item_text(tree: &Tree<'_>, idx: usize) -> String {
    let mut out = String::new();
    for child in tree.children(idx) {
        let text = if tree.is(child, Vocab::Spreadsheet, "t") {
            Some(child)
        } else if tree.is(child, Vocab::Spreadsheet, "r") {
            tree.child(child, Vocab::Spreadsheet, "t")
        } else {
            None
        };
        if let Some(el) = text.and_then(|text| tree.el(text)) {
            out.push_str(&el.text());
        }
    }
    out
}

pub(super) fn show(tree: &Tree<'_>, node: Option<usize>, strings: &[String]) -> EditResult<Shown> {
    if let Some(formula) = node.and_then(|node| tree.child(node, Vocab::Spreadsheet, "f")) {
        let text = tree.el(formula).map(|el| el.text().to_string());
        return Ok(Shown::Formula(text.unwrap_or_default()));
    }
    cached_value(tree, node, strings)
}

pub(super) fn cached_value(
    tree: &Tree<'_>,
    node: Option<usize>,
    strings: &[String],
) -> EditResult<Shown> {
    let Some(node) = node else {
        return Ok(Shown::Empty);
    };
    let value = tree
        .child(node, Vocab::Spreadsheet, "v")
        .and_then(|value| tree.el(value))
        .map(|el| el.text().to_string());
    Ok(match (tree.attr(node, "t").unwrap_or("n"), value) {
        ("inlineStr", _) => Shown::Text(
            tree.child(node, Vocab::Spreadsheet, "is")
                .map(|item| item_text(tree, item))
                .unwrap_or_default(),
        ),
        (_, None) => Shown::Empty,
        ("s", Some(index)) => Shown::Text(
            index
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|index| strings.get(index))
                .cloned()
                .ok_or_else(|| {
                    parse_error(format!("A cell names the missing shared string {index}"))
                })?,
        ),
        ("b", Some(value)) => Shown::Bool(matches!(value.trim(), "1" | "true")),
        ("e", Some(value)) => Shown::Error(value),
        ("str" | "d", Some(value)) => Shown::Text(value),
        (_, Some(value)) => Shown::Number(value.trim().to_owned()),
    })
}

pub(super) fn number_text(number: f64) -> EditResult<String> {
    if !number.is_finite() {
        return Err(invalid_value(format!("The number {number} is not finite")));
    }
    Ok(markup::number(number))
}

pub(super) fn formula_text(formula: &str) -> EditResult<&str> {
    let formula = formula.strip_prefix('=').unwrap_or(formula);
    if formula.trim().is_empty() {
        return Err(invalid_value("The formula is empty"));
    }
    if formula.chars().count() > MAX_FORMULA_CHARS {
        return Err(invalid_value(format!(
            "The formula has more than {MAX_FORMULA_CHARS} characters"
        )));
    }
    markup::check_text(formula)?;
    Ok(formula)
}

pub(super) fn needs_preserve(text: &str) -> bool {
    let edge = |ch: char| matches!(ch, ' ' | '\t' | '\n' | '\r');
    text.starts_with(edge) || text.ends_with(edge) || text.contains('\n')
}

pub(super) fn check_cell_text(text: &str) -> EditResult<()> {
    markup::check_text(text)?;
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(invalid_value(format!(
            "The text has more than {MAX_TEXT_CHARS} characters"
        )));
    }
    Ok(())
}

fn content(
    tree: &Tree<'_>,
    like: usize,
    value: &CellValue,
) -> EditResult<(Option<&'static str>, String)> {
    let name = |local: &str| tree.sibling_name(like, local);
    Ok(match value {
        CellValue::Empty => (None, String::new()),
        CellValue::Text(text) => {
            check_cell_text(text)?;
            let space = if needs_preserve(text) {
                r#" xml:space="preserve""#
            } else {
                ""
            };
            let (item, t) = (name("is"), name("t"));
            (
                Some("inlineStr"),
                format!("<{item}><{t}{space}>{}</{t}></{item}>", markup::text(text)),
            )
        }
        CellValue::Number(number) => {
            let v = name("v");
            (None, format!("<{v}>{}</{v}>", number_text(*number)?))
        }
        CellValue::Bool(value) => {
            let v = name("v");
            (Some("b"), format!("<{v}>{}</{v}>", u8::from(*value)))
        }
        CellValue::Formula(formula) => {
            let f = name("f");
            (
                None,
                format!("<{f}>{}</{f}>", markup::text(formula_text(formula)?)),
            )
        }
    })
}

fn cell_bytes(
    tree: &Tree<'_>,
    like: usize,
    old: Option<usize>,
    cell: Cell,
    style: Option<&str>,
    value: &CellValue,
) -> EditResult<Vec<u8>> {
    let mut out = match old {
        Some(old) => markup::open_tag_without(tree, old, &VALUE_ATTRS),
        None => {
            let mut tag = format!(r#"<{} r="{cell}""#, tree.sibling_name(like, "c"));
            if let Some(style) = style {
                tag.push_str(&format!(r#" s="{}""#, markup::attr(style)));
            }
            tag.into_bytes()
        }
    };
    let (kind, content) = content(tree, old.unwrap_or(like), value)?;
    if let Some(kind) = kind {
        out.extend_from_slice(format!(r#" t="{kind}""#).as_bytes());
    }
    if content.is_empty() {
        out.extend_from_slice(b"/>");
    } else {
        let name = old.map_or_else(
            || tree.sibling_name(like, "c"),
            |old| tree.sibling_name(old, "c"),
        );
        out.push(b'>');
        out.extend_from_slice(content.as_bytes());
        out.extend_from_slice(format!("</{name}>").as_bytes());
    }
    Ok(out)
}

struct ColStyles(Vec<(u16, u16, String)>);

impl ColStyles {
    fn read(tree: &Tree<'_>) -> Self {
        let mut styles = Vec::new();
        for cols in tree
            .children(0)
            .filter(|&idx| tree.is(idx, Vocab::Spreadsheet, "cols"))
        {
            for col in tree.children(cols) {
                let number = |name| {
                    tree.attr(col, name)
                        .and_then(|value| value.trim().parse().ok())
                };
                if let (Some(min), Some(max), Some(style)) =
                    (number("min"), number("max"), tree.attr(col, "style"))
                    && style.trim() != "0"
                {
                    styles.push((min, max, style.trim().to_owned()));
                }
            }
        }
        ColStyles(styles)
    }

    fn of<'t>(&'t self, tree: &Tree<'t>, row: Option<usize>, col: u16) -> Option<&'t str> {
        let custom =
            row.filter(|&row| matches!(tree.attr(row, "customFormat"), Some("1" | "true")));
        custom.and_then(|row| tree.attr(row, "s")).or_else(|| {
            self.0
                .iter()
                .find(|(min, max, _)| (*min..=*max).contains(&col))
                .map(|(_, _, style)| style.as_str())
        })
    }
}

pub(super) fn plan(
    tree: &Tree<'_>,
    grid: &Grid,
    writes: &[(Cell, &CellValue)],
) -> EditResult<Vec<Splice>> {
    let styles = ColStyles::read(tree);
    let mut by_row: BTreeMap<u32, Vec<(Cell, &CellValue)>> = BTreeMap::new();
    for &(cell, value) in writes {
        by_row
            .entry(cell.row.get())
            .or_default()
            .push((cell, value));
    }
    for cells in by_row.values_mut() {
        cells.sort_by_key(|(cell, _)| cell.col);
    }
    let mut splices = Vec::new();
    let mut appended = Vec::new();
    let mut added: Vec<Cell> = Vec::new();
    for (number, cells) in by_row {
        let at = grid.rows.partition_point(|row| row.number < number);
        match grid.rows.get(at).filter(|row| row.number == number) {
            Some(row) => {
                splices.extend(plan_row(tree, row, &cells, &styles, &mut added)?);
            }
            None => {
                let mut content = Vec::new();
                for &(cell, value) in cells
                    .iter()
                    .filter(|(_, value)| **value != CellValue::Empty)
                {
                    let style = styles.of(tree, None, cell.col.get());
                    content.extend(cell_bytes(tree, grid.data, None, cell, style, value)?);
                    added.push(cell);
                }
                if content.is_empty() {
                    continue;
                }
                let later = grid.rows.get(at..).unwrap_or_default();
                if later.iter().any(|row| !row.explicit) {
                    return Err(unsupported(format!(
                        "A row after row {number} has no reference, so a new row cannot go before it"
                    )));
                }
                let name = tree.sibling_name(grid.data, "row");
                let mut bytes = format!(r#"<{name} r="{number}">"#).into_bytes();
                bytes.extend(content);
                bytes.extend(format!("</{name}>").into_bytes());
                match later.first() {
                    Some(next) => {
                        let at = tree.outer(next.node).start;
                        splices.push(Splice {
                            range: at..at,
                            bytes,
                        });
                    }
                    None => appended.extend(bytes),
                }
            }
        }
    }
    if !appended.is_empty() {
        splices.push(markup::append_child(tree, grid.data, &appended));
    }
    splices.extend(widen_dimension(tree, &added));
    Ok(splices)
}

fn plan_row(
    tree: &Tree<'_>,
    row: &RowAt,
    cells: &[(Cell, &CellValue)],
    styles: &ColStyles,
    added: &mut Vec<Cell>,
) -> EditResult<Vec<Splice>> {
    let mut splices = Vec::new();
    let mut appended = Vec::new();
    let mut new_cols = Vec::new();
    for &(cell, value) in cells {
        let col = cell.col.get();
        let next = row
            .cells
            .get(row.cells.partition_point(|found| found.col < col));
        match next {
            Some(old) if old.col == col => {
                splices.push(Splice {
                    range: tree.outer(old.node),
                    bytes: cell_bytes(tree, old.node, Some(old.node), cell, None, value)?,
                });
            }
            _ if *value == CellValue::Empty => {}
            _ => {
                if row.cells.iter().any(|found| !found.explicit) {
                    return Err(unsupported(format!(
                        "Row {} has a cell with no reference, so a new cell cannot go into it",
                        row.number
                    )));
                }
                let style = styles.of(tree, Some(row.node), cell.col.get());
                let bytes = cell_bytes(tree, row.node, None, cell, style, value)?;
                match next {
                    Some(next) => {
                        let at = tree.outer(next.node).start;
                        splices.push(Splice {
                            range: at..at,
                            bytes,
                        });
                    }
                    None => appended.extend(bytes),
                }
                new_cols.push(cell.col.get());
                added.push(cell);
            }
        }
    }
    let spans = tree.attr(row.node, "spans").and_then(|spans| {
        let (min, max) = spans.trim().split_once(':')?;
        let (min, max) = (min.parse::<u16>().ok()?, max.parse::<u16>().ok()?);
        let low = new_cols.iter().copied().chain([min]).min()?;
        let high = new_cols.iter().copied().chain([max]).max()?;
        ((low, high) != (min, max)).then(|| ("spans", format!("{low}:{high}")))
    });
    if let Some(ext) = tree.child(row.node, Vocab::Spreadsheet, "extLst")
        && !appended.is_empty()
    {
        let at = tree.outer(ext).start;
        splices.push(Splice {
            range: at..at,
            bytes: std::mem::take(&mut appended),
        });
    }
    if !appended.is_empty() || spans.is_some() {
        splices.extend(markup::extend(tree, row.node, spans.as_slice(), &appended)?);
    }
    Ok(splices)
}

fn widen_dimension(tree: &Tree<'_>, added: &[Cell]) -> Option<Splice> {
    let dimension = tree.child(0, Vocab::Spreadsheet, "dimension")?;
    let old = Area::parse(tree.attr(dimension, "ref")?)?;
    let new = added.iter().fold(old, |area, &cell| area.with(cell));
    (new != old).then(|| markup::set_attr(tree, dimension, "ref", &new.to_string()))
}

pub(super) struct Locks(Vec<(Area, &'static str)>);

impl Locks {
    pub(super) fn read(tree: &Tree<'_>, grid: &Grid, headers: Vec<Area>) -> Locks {
        let mut locks: Vec<(Area, &'static str)> = headers
            .into_iter()
            .map(|area| (area, "a table header"))
            .collect();
        for row in &grid.rows {
            for cell in &row.cells {
                let Some(formula) = tree.child(cell.node, Vocab::Spreadsheet, "f") else {
                    continue;
                };
                let area = tree.attr(formula, "ref").and_then(Area::parse);
                let lock = match (tree.attr(formula, "t"), area) {
                    (Some("array"), Some(area)) => (area, "an array formula"),
                    (Some("dataTable"), Some(area)) => (area, "a data table"),
                    (Some("shared"), Some(_)) => match cell_at(cell.col, row.number) {
                        Some(at) => (Area::cell(at), "the master cell of a shared formula"),
                        None => continue,
                    },
                    _ => continue,
                };
                locks.push(lock);
            }
        }
        Locks(locks)
    }

    pub(super) fn check(&self, cell: Cell) -> EditResult<()> {
        match self.0.iter().find(|(area, _)| area.contains(cell)) {
            Some((area, what)) => Err(unsupported(format!(
                "The cell {cell} is in {what} at {area}, which an edit of one cell would break"
            ))),
            None => Ok(()),
        }
    }
}
