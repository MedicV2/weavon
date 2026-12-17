//! Cold HTML table grid builder: span clipping, column widths, row-head
//! detection, and Pandoc `Table` normalization.

use weavon_ast::walk::query_inlines;
use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody,
    TableFoot, TableHead, Text,
};

use crate::special::{is_haskell_space, read_decimal, read_integer};

/// Error returned when building a normalized HTML [`Table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableBuildError {
    /// The table had no rows.
    Empty,
    /// Building the table exceeded the generated-cell budget.
    TooLarge,
}

/// A column width from a `col` element.
#[derive(Clone, Copy)]
pub enum Width {
    /// No recognized width attribute.
    Unknown,
    /// Percentage width (`0.0..=1.0`).
    Fraction(f64),
    /// Relative `N*` width factor.
    Relative(f64),
}

/// Parses a `<col>` element's width from its cleaned `(width, style)` attributes.
pub fn parse_col_width(width_attr: Option<&str>, style_attr: Option<&str>) -> Width {
    let (text, relative_allowed) = match width_attr {
        Some(width) => (Some(width.to_owned()), true),
        None => (
            style_attr
                .and_then(|style| style.strip_prefix("width:"))
                .map(|value| {
                    value
                        .trim_end_matches(|c| c == ';' || is_haskell_space(c))
                        .to_owned()
                }),
            false,
        ),
    };
    match text.as_deref() {
        Some(text) if text.ends_with('%') => read_decimal(&text[..text.len() - 1])
            .map_or(Width::Unknown, |value| Width::Fraction(value / 100.0)),
        Some(text) if relative_allowed && text.ends_with('*') => {
            let factor = read_integer(&text[..text.len() - 1]).unwrap_or(1);
            Width::Relative(factor as f64)
        }
        _ => Width::Unknown,
    }
}

/// Builds a Pandoc [`Cell`] from cleaned HTML attributes and cell blocks.
pub fn build_cell(clean: &[(&str, &str)], attr: Attr, content: Vec<Block>) -> Cell {
    let find = |name: &str| clean.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
    let span = |name: &str| find(name).and_then(read_integer).unwrap_or(1);
    let (row_span, col_span) = (span("rowspan"), span("colspan"));
    let alignment = |name: &str| match name {
        "left" => Some(Alignment::AlignLeft),
        "right" => Some(Alignment::AlignRight),
        "center" => Some(Alignment::AlignCenter),
        _ => None,
    };
    let mut align = find("align").and_then(alignment);
    let mut style_out: Option<Text> = None;
    if let Some(style) = find("style") {
        let mut kept = Text::default();
        for declaration in style.split(';') {
            let Some((name, value)) = declaration.split_once(':') else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            if name == "text-align" {
                align = align.or_else(|| alignment(value));
                if alignment(value).is_some() {
                    continue;
                }
            }
            if !kept.is_empty() {
                kept.push_str("; ");
            }
            kept.push_str(name);
            kept.push_str(": ");
            kept.push_str(value);
        }
        style_out = Some(kept);
    }
    let mut attr = attr;
    match style_out {
        Some(style) if style.is_empty() => attr.attributes.retain(|(key, _)| key != "style"),
        Some(style) => {
            if let Some(entry) = attr.attributes.iter_mut().find(|(key, _)| key == "style") {
                entry.1 = style;
            }
        }
        None => {}
    }
    Cell {
        attr,
        align: align.unwrap_or(Alignment::AlignDefault),
        row_span,
        col_span,
        content,
    }
}

/// The cost of a table for the budget of the document: one for each column
/// specification, and one for each grid slot that no cell of the input
/// starts in its row (a slot of a span or of padding). A cell that the
/// input writes costs nothing, so the memory of an ordinary table stays
/// linear in the input. `row_cells` gives the number of cells of each row.
fn generated_cells(columns: usize, row_cells: impl Iterator<Item = usize>) -> usize {
    row_cells.fold(columns, |sum, cells| {
        sum.saturating_add(columns.saturating_sub(cells))
    })
}

/// The cells that the tables of the document made without input text for
/// them; see `generated_cells`. Pandoc has no limit; one short `colspan`
/// value can make it allocate gigabytes.
#[derive(Debug, Clone, Copy)]
pub struct CellBudget {
    /// The cells that the tables made so far.
    pub used: usize,
    /// The largest sum (`Limits::max_table_cells`).
    pub max: usize,
}

impl CellBudget {
    /// Adds `cost` to the used cells. Returns false, and changes nothing,
    /// when the sum is above the maximum.
    pub fn take(&mut self, cost: usize) -> bool {
        match self.used.checked_add(cost) {
            Some(total) if total <= self.max => {
                self.used = total;
                true
            }
            _ => false,
        }
    }
}

/// A cell and the kind of its tag.
pub struct ReadCell {
    /// Whether the cell came from `<th>`.
    pub is_header: bool,
    /// Whether the cell had an explicit closing `</td>`/`</th>` tag.
    pub explicitly_closed: bool,
    /// Native HTML `rowspan="0"` reaches the end of its group.
    pub spans_to_group_end: bool,
    /// Parsed Pandoc cell.
    pub cell: Cell,
}

/// A parsed table row: row attributes plus its cells.
pub type ReadRow = (Attr, Vec<ReadCell>);

/// The sum of the column spans of a row. Pandoc adds with 64-bit wrapping.
fn row_width(row: &ReadRow) -> i64 {
    row.1
        .iter()
        .fold(0i64, |sum, cell| sum.wrapping_add(cell.cell.col_span))
}

/// A simple cell has at most one paragraph, and no line break.
fn is_simple_cell(cell: &ReadCell) -> bool {
    match cell.cell.content.as_slice() {
        [] => true,
        [block @ (Block::Plain(_) | Block::Para(_))] => {
            let mut has_break = false;
            query_inlines(block, |inline| has_break |= *inline == Inline::LineBreak);
            !has_break
        }
        _ => false,
    }
}

/// Builds and normalizes a Pandoc [`Table`] from parsed HTML table parts.
pub fn build(
    attr: Attr,
    caption: Vec<Block>,
    widths: &[Width],
    head: (Attr, Vec<ReadRow>),
    bodies: Vec<(Attr, Vec<ReadRow>)>,
    foot: (Attr, Vec<ReadRow>),
    budget: &mut CellBudget,
) -> Result<Table, TableBuildError> {
    let all_rows = || {
        head.1
            .iter()
            .chain(bodies.iter().flat_map(|(_, rows)| rows.iter()))
            .chain(foot.1.iter())
    };
    if all_rows().next().is_none() {
        return Err(TableBuildError::Empty);
    }
    let cell_columns = all_rows().map(row_width).max().unwrap_or(0);
    let column_count = usize::try_from(cell_columns).unwrap_or(0);
    // The check comes before each allocation whose size depends on a span.
    let cost = generated_cells(column_count, all_rows().map(|row| row.1.len()));
    if !budget.take(cost) {
        return Err(TableBuildError::TooLarge);
    }
    let simple = all_rows().all(|row| row.1.iter().all(is_simple_cell));
    let sum = |pick: fn(&Width) -> f64| widths.iter().map(pick).sum::<f64>();
    let relative_total = sum(|width| match width {
        Width::Relative(value) => *value,
        _ => 0.0,
    });
    // The relative columns share the width that the percentages leave.
    let remaining = 1.0
        - sum(|width| match width {
            Width::Fraction(value) => *value,
            _ => 0.0,
        });
    // A `col` element turns off the even split, even when its width is unknown.
    let default_width = if !widths.is_empty() || simple {
        ColWidth::ColWidthDefault
    } else {
        ColWidth::ColWidth(1.0 / column_count as f64)
    };
    // The alignment of a column is the alignment of its cell in the first body row.
    let mut aligns: Vec<Alignment> = Vec::new();
    if let Some(first) = bodies.iter().flat_map(|(_, rows)| rows.iter()).next() {
        for cell in &first.1 {
            let span = usize::try_from(cell.cell.col_span.max(1)).unwrap_or(1);
            let room = column_count.saturating_sub(aligns.len());
            aligns.extend(std::iter::repeat_n(cell.cell.align, span.min(room)));
        }
    }
    let col_specs = (0..column_count)
        .map(|index| ColSpec {
            align: aligns
                .get(index)
                .copied()
                .unwrap_or(Alignment::AlignDefault),
            width: match widths.get(index) {
                Some(Width::Fraction(value)) => ColWidth::ColWidth(*value),
                Some(Width::Relative(value)) => {
                    ColWidth::ColWidth(value * (remaining / relative_total))
                }
                _ => default_width,
            },
        })
        .collect();
    let table_bodies = bodies
        .into_iter()
        .map(|(attr, rows)| body(attr, rows, column_count))
        .collect();
    Ok(Table {
        attr,
        caption: Caption {
            short: None,
            long: caption,
        },
        col_specs,
        head: TableHead {
            attr: head.0,
            rows: header_section(head.1, column_count),
        },
        bodies: table_bodies,
        foot: TableFoot {
            attr: foot.0,
            rows: header_section(foot.1, column_count),
        },
    })
}

/// The row head of the rows of a body: the header columns of each row, when
/// that number is the same for each row, clipped to the columns. A row counts
/// the `colspan` of its leading `th` cells and of each `th` cell of an earlier
/// row whose `rowspan` reaches it. A cell with a `rowspan` below 1 counts
/// nothing. Pandoc adds the raw values with 64-bit wrapping.
fn row_head_columns(rows: &[ReadRow], column_count: usize) -> usize {
    // `ends[i]` is the sum of the spans that stop at row `i`; the sums
    // wrap, so a wrapping subtraction removes them exactly.
    let mut ends = vec![0i64; rows.len()];
    let mut carried = 0i64;
    let mut first = None;
    for (index, (_, cells)) in rows.iter().enumerate() {
        carried = carried.wrapping_sub(ends.get(index).copied().unwrap_or(0));
        let count = cells
            .iter()
            .take_while(|cell| cell.is_header)
            .filter(|cell| cell.spans_to_group_end || cell.cell.row_span >= 1)
            .fold(carried, |sum, cell| sum.wrapping_add(cell.cell.col_span));
        if *first.get_or_insert(count) != count {
            return 0;
        }
        for cell in cells
            .iter()
            .filter(|cell| cell.is_header && (cell.spans_to_group_end || cell.cell.row_span > 1))
        {
            carried = carried.wrapping_add(cell.cell.col_span);
            if cell.spans_to_group_end {
                continue;
            }
            let end = usize::try_from(cell.cell.row_span)
                .map_or(usize::MAX, |span| index.saturating_add(span));
            if let Some(slot) = ends.get_mut(end) {
                *slot = slot.wrapping_add(cell.cell.col_span);
            }
        }
    }
    first.map_or(0, |count| {
        usize::try_from(count).unwrap_or(0).min(column_count)
    })
}

/// Makes one table body. The first rows that have only `th` cells are the
/// head of the body.
fn body(attr: Attr, mut rows: Vec<ReadRow>, column_count: usize) -> TableBody {
    let head_count = rows
        .iter()
        .take_while(|row| {
            row.1
                .iter()
                .all(|cell| cell.is_header && !cell.spans_to_group_end)
        })
        .count();
    let body_rows = rows.split_off(head_count);
    let row_head = row_head_columns(&body_rows, column_count);
    TableBody {
        attr,
        row_head_columns: i64::try_from(row_head).unwrap_or(0),
        head: header_section(rows, column_count),
        body: body_section(body_rows, row_head, column_count),
    }
}

/// Limits each row span to the rows that follow in the section.
fn clip_rows(rows: &mut [ReadRow]) {
    let total = rows.len();
    for (index, row) in rows.iter_mut().enumerate() {
        let high = i64::try_from(total - index).unwrap_or(i64::MAX);
        for cell in &mut row.1 {
            cell.cell.row_span = if cell.spans_to_group_end {
                high
            } else {
                cell.cell.row_span.max(1).min(high)
            };
        }
    }
}

/// Puts cells on one grid row. `hang` holds, for each column, the height of
/// the cell that comes down from the row above, counted from that row.
fn place_row_section(hang: &mut [i64], cells: &mut impl Iterator<Item = Cell>) -> Vec<Cell> {
    let mut placed = Vec::new();
    let mut index = 0;
    while let Some(&over) = hang.get(index) {
        if over > 1 {
            if let Some(slot) = hang.get_mut(index) {
                *slot = over - 1;
            }
            index += 1;
            continue;
        }
        let mut cell = cells.next().unwrap_or_default();
        let wanted = usize::try_from(cell.col_span.max(1)).unwrap_or(1);
        let free = hang
            .get(index..)
            .unwrap_or_default()
            .iter()
            .take(wanted)
            .take_while(|over| **over == 1)
            .count()
            .max(1);
        cell.col_span = i64::try_from(free).unwrap_or(1);
        for slot in hang.iter_mut().skip(index).take(free) {
            *slot = cell.row_span;
        }
        placed.push(cell);
        index += free;
    }
    placed
}

fn header_section(mut rows: Vec<ReadRow>, column_count: usize) -> Vec<Row> {
    if rows.is_empty() {
        return Vec::new();
    }
    clip_rows(&mut rows);
    count_grid_slots(column_count);
    let mut hang = vec![1i64; column_count];
    rows.into_iter()
        .map(|(attr, cells)| {
            let mut cells = cells.into_iter().map(|cell| cell.cell);
            Row {
                attr,
                cells: place_row_section(&mut hang, &mut cells),
            }
        })
        .collect()
}

fn body_section(mut rows: Vec<ReadRow>, row_head: usize, column_count: usize) -> Vec<Row> {
    if rows.is_empty() {
        return Vec::new();
    }
    clip_rows(&mut rows);
    count_grid_slots(column_count);
    let mut head_hang = vec![1i64; row_head];
    let mut body_hang = vec![1i64; column_count - row_head];
    rows.into_iter()
        .map(|(attr, cells)| {
            let mut cells = cells.into_iter().map(|cell| cell.cell);
            let mut placed = place_row_section(&mut head_hang, &mut cells);
            placed.extend(place_row_section(&mut body_hang, &mut cells));
            Row {
                attr,
                cells: placed,
            }
        })
        .collect()
}

#[cfg(test)]
thread_local! {
    /// The grid slots that the sections of the tables on this thread made.
    static GRID_SLOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_grid_slots(slots: usize) {
    #[cfg(test)]
    GRID_SLOTS.with(|count| count.set(count.get() + slots));
    #[cfg(not(test))]
    let _ = slots;
}

#[cfg(test)]
mod tests {
    use super::*;

    // `colspan=N` and N empty bodies: each empty body has no rows and makes
    // no grid. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives an empty `TableBody` for each.
    #[test]
    fn an_empty_body_makes_no_grid() {
        let slots = |count: usize| {
            GRID_SLOTS.with(|slots| slots.set(0));
            for _ in 0..count {
                let empty = body(Attr::default(), Vec::new(), count);
                assert!(empty.head.is_empty() && empty.body.is_empty());
            }
            GRID_SLOTS.with(std::cell::Cell::get)
        };
        let (small, large) = (slots(500), slots(2000));
        assert!(
            large <= small * 5 + 4,
            "{small} slots for 500 bodies, {large} for 2000"
        );
    }

    fn plain_cell(row_span: i64, col_span: i64) -> ReadCell {
        ReadCell {
            is_header: false,
            explicitly_closed: true,
            spans_to_group_end: false,
            cell: Cell {
                row_span,
                col_span,
                ..Cell::default()
            },
        }
    }

    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: `<table><tr><td rowspan="3">a</td><td>b</td></tr><tr></tr>
    // <tr><td>c</td><td>d</td><td>e</td></tr></table>` has three columns, a
    // padded first row, a second row of two empty cells and no cell `e`.
    #[test]
    fn places_cells_on_the_grid() {
        let rows = vec![
            (Attr::default(), vec![plain_cell(3, 1), plain_cell(1, 1)]),
            (Attr::default(), vec![]),
            (
                Attr::default(),
                vec![plain_cell(1, 1), plain_cell(1, 1), plain_cell(1, 1)],
            ),
        ];
        let placed = header_section(rows, 3);
        let shape: Vec<Vec<(i64, i64)>> = placed
            .iter()
            .map(|row| row.cells.iter().map(|c| (c.row_span, c.col_span)).collect())
            .collect();
        assert_eq!(
            shape,
            vec![
                vec![(3, 1), (1, 1), (1, 1)],
                vec![(1, 1), (1, 1)],
                vec![(1, 1), (1, 1)],
            ]
        );
    }

    #[test]
    fn the_budget_counts_spans_and_padding_only() {
        // An ordinary table: 10 columns, 20,001 full rows.
        assert_eq!(generated_cells(10, std::iter::repeat_n(10, 20_001)), 10);
        // `<td colspan="5">a</td><td>b</td>`, then a row of one cell.
        assert_eq!(generated_cells(6, [2, 1].into_iter()), 6 + 4 + 5);
        assert_eq!(generated_cells(usize::MAX, [1].into_iter()), usize::MAX);
        let max = 200_000;
        let mut budget = CellBudget { used: 0, max };
        assert!(budget.take(max - 1));
        assert!(budget.take(1));
        assert!(!budget.take(1));
        assert_eq!(budget.used, max);
        let mut budget = CellBudget { used: 1, max };
        assert!(!budget.take(usize::MAX));
        assert_eq!(budget.used, 1);
    }

    fn header_cell(row_span: i64, col_span: i64) -> ReadCell {
        ReadCell {
            is_header: true,
            ..plain_cell(row_span, col_span)
        }
    }

    fn rows(cells: Vec<Vec<ReadCell>>) -> Vec<ReadRow> {
        cells
            .into_iter()
            .map(|row| (Attr::default(), row))
            .collect()
    }

    // Each expected value is the row head that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives for the
    // same body rows (the matrix `tables rowhead-*`).
    #[test]
    fn the_row_head_counts_carried_and_leading_header_spans() {
        let row_head = |cells, columns| row_head_columns(&rows(cells), columns);
        // A `th` with `rowspan` 2 counts in the next row.
        assert_eq!(
            row_head(
                vec![
                    vec![header_cell(2, 1), plain_cell(1, 1)],
                    vec![plain_cell(1, 1)]
                ],
                2
            ),
            1
        );
        // A carried `th` counts after a carried `td` too.
        let carried = vec![
            vec![header_cell(3, 1), plain_cell(2, 1)],
            vec![header_cell(1, 1)],
            vec![plain_cell(1, 1)],
        ];
        assert_eq!(row_head(carried, 2), 0);
        // A `rowspan` below 1 counts nothing and does not end the leading cells.
        assert_eq!(
            row_head(vec![vec![header_cell(0, 1), plain_cell(1, 1)]], 2),
            0
        );
        assert_eq!(
            row_head(
                vec![
                    vec![header_cell(1, 1), plain_cell(1, 1)],
                    vec![header_cell(0, 0), header_cell(1, 1)]
                ],
                2
            ),
            1
        );
        // Raw values, compared before the clip to the columns.
        assert_eq!(
            row_head(
                vec![
                    vec![header_cell(1, 3), plain_cell(1, -2)],
                    vec![header_cell(1, 4), plain_cell(1, -3)]
                ],
                1
            ),
            0
        );
        assert_eq!(
            row_head(
                vec![
                    vec![header_cell(1, 3), plain_cell(1, -2)],
                    vec![header_cell(1, 3), plain_cell(1, -2)]
                ],
                1
            ),
            1
        );
        // The largest values wrap and allocate nothing.
        assert_eq!(
            row_head(
                vec![vec![
                    header_cell(1, i64::MAX),
                    header_cell(1, 1),
                    plain_cell(1, 1)
                ]],
                0
            ),
            0
        );
        assert_eq!(
            row_head(
                vec![vec![
                    header_cell(1, i64::MAX),
                    header_cell(1, 1),
                    plain_cell(1, 1)
                ]],
                5
            ),
            0
        );
        let tall = vec![
            vec![header_cell(i64::MAX, i64::MAX), plain_cell(1, 1)],
            vec![plain_cell(i64::MIN, 1)],
        ];
        assert_eq!(row_head(tall, 7), 7);
        assert_eq!(row_head(vec![], 3), 0);
    }

    #[test]
    fn clips_spans_to_the_section() {
        let rows = vec![(Attr::default(), vec![plain_cell(9, 5), plain_cell(0, 0)])];
        let placed = body_section(rows, 1, 3);
        let shape: Vec<(i64, i64)> = placed[0]
            .cells
            .iter()
            .map(|c| (c.row_span, c.col_span))
            .collect();
        assert_eq!(shape, vec![(1, 1), (1, 1), (1, 1)]);
    }
}
