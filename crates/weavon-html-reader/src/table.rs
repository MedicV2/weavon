//! Tables. The grammar was found with <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> as a black box.
//! Cold grid construction and normalization live in `weavon-html-reader-cold::table`.

use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody,
    TableFoot, TableHead,
};
pub(crate) use weavon_html_reader_cold::table::CellBudget;
use weavon_html_reader_cold::table::{
    ReadCell, ReadRow, TableBuildError, Width, build, build_cell, parse_col_width,
};

use crate::parse::{Parse, Parser, Stop};
use crate::text::{CleanAttrs, attribute, is_blank, to_attr, to_attr_excluding};
use weavon_tagsoup::CompactTokenView;

fn at_open(parser: &Parser<'_>, tag: &str) -> bool {
    matches!(parser.peek(), Some(CompactTokenView::Open(name, _)) if name == tag)
}

#[inline(always)]
fn open_attr(parser: &Parser<'_>) -> Attr {
    match parser.peek() {
        Some(CompactTokenView::Open(_, attr_range)) if !attr_range.is_empty() => {
            to_attr(&parser.clean_attrs(attr_range))
        }
        _ => Attr::default(),
    }
}

/// Moves over white space and comments between the parts of a table and returns
/// the first non-blank token view.
#[inline(always)]
fn skip_blank_peek<'a>(parser: &mut Parser<'a>) -> Option<CompactTokenView<'a>> {
    loop {
        let kind = parser.peek()?;
        match kind {
            CompactTokenView::Text(text) if is_blank(text) => parser.advance(),
            CompactTokenView::Comment(_) => parser.advance(),
            other => return Some(other),
        }
    }
}

/// Moves over white space and comments between the parts of a table.
#[inline(always)]
fn skip_blank(parser: &mut Parser<'_>) {
    let _ = skip_blank_peek(parser);
}

/// Cap on per-row `Vec::with_capacity` hints so ragged tables cannot reserve
/// quadratic memory before the cell budget fires.
const MAX_ROW_COL_HINT: usize = 32;

/// Reads the `table` element at the current token.
pub(crate) fn table(parser: &mut Parser<'_>, out: &mut Vec<Block>) -> Parse<()> {
    let attr = open_attr(parser);
    let table = parser.nested(|parser| {
        parser.advance();
        skip_blank(parser);
        let caption = if at_open(parser, "caption") {
            parser.blocks_in("caption")?
        } else {
            Vec::new()
        };
        skip_blank(parser);
        let widths = columns(parser)?;
        skip_blank(parser);
        let mut head = (Attr::default(), Vec::new());
        let mut pending: Option<ReadRow> = None;
        if at_open(parser, "thead") {
            head = section(parser, "thead")?;
        } else {
            while at_open(parser, "tr") {
                let first = row(parser, 4)?;
                skip_blank(parser);
                if first.1.is_empty() {
                    continue;
                }
                if first
                    .1
                    .iter()
                    .all(|cell| cell.is_header && !cell.spans_to_group_end)
                {
                    head.1.push(first);
                } else {
                    pending = Some(first);
                }
                break;
            }
        }
        skip_blank(parser);
        let mut foot: Option<(Attr, Vec<ReadRow>)> = None;
        if pending.is_none() && at_open(parser, "tfoot") {
            foot = Some(section(parser, "tfoot")?);
            skip_blank(parser);
        }
        let mut bodies: Vec<(Attr, Vec<ReadRow>)> = Vec::with_capacity(1);
        loop {
            parser.step()?;
            if pending.is_none() && at_open(parser, "tbody") {
                bodies.push(section(parser, "tbody")?);
            } else if pending.is_some() || at_open(parser, "tr") {
                let mut rows: Vec<ReadRow> = Vec::with_capacity(4);
                let mut col_hint = 4usize;
                if let Some(first) = pending.take() {
                    col_hint = first.1.len().min(MAX_ROW_COL_HINT);
                    rows.push(first);
                }
                skip_blank(parser);
                while at_open(parser, "tr") {
                    let r = row(parser, col_hint)?;
                    col_hint = r.1.len().min(MAX_ROW_COL_HINT);
                    rows.push(r);
                    skip_blank(parser);
                }
                bodies.push((Attr::default(), rows));
                // Rows without an open `tbody` tag can end with its close tag.
                if matches!(parser.peek(), Some(CompactTokenView::Close("tbody"))) {
                    parser.advance();
                }
            } else {
                break;
            }
            skip_blank(parser);
        }
        if foot.is_none() && at_open(parser, "tfoot") {
            foot = Some(section(parser, "tfoot")?);
            skip_blank(parser);
        }
        // A table needs its close tag.
        match parser.peek() {
            Some(CompactTokenView::Close("table")) => parser.advance(),
            _ => return Err(Stop::Fail),
        }
        if let Some(cols) = fast_simple_table_cols(&widths, &head, &bodies, &foot) {
            if !parser.cell_budget.take(cols) {
                return Err(Stop::TooLarge);
            }
            return Ok(build_simple_table(attr, caption, cols, head, bodies));
        }
        build(
            attr,
            caption,
            &widths,
            head,
            bodies,
            foot.unwrap_or_default(),
            &mut parser.cell_budget,
        )
        .map_err(|err| match err {
            TableBuildError::Empty => Stop::Fail,
            TableBuildError::TooLarge => Stop::TooLarge,
        })
    })?;
    out.push(Block::Table(Box::new(table)));
    Ok(())
}

#[inline]
fn is_fast_simple_cell(cell: &Cell) -> bool {
    match cell.content.as_slice() {
        [] => true,
        [Block::Plain(inlines) | Block::Para(inlines)] => inlines
            .iter()
            .all(|inline| matches!(inline, Inline::Str(_) | Inline::Space | Inline::SoftBreak)),
        _ => false,
    }
}

/// Returns `Some(column_count)` when the parsed table is a regular grid with no
/// explicit widths, no foot, at most one body, unit spans, no body header cells,
/// and simple single-block cells without `LineBreak`.
fn fast_simple_table_cols(
    widths: &[Width],
    head: &(Attr, Vec<ReadRow>),
    bodies: &[(Attr, Vec<ReadRow>)],
    foot: &Option<(Attr, Vec<ReadRow>)>,
) -> Option<usize> {
    if !widths.is_empty() || foot.is_some() || bodies.len() > 1 {
        return None;
    }
    let body_rows = bodies.first().map_or(&[][..], |(_, rows)| rows.as_slice());
    let first = head.1.first().or_else(|| body_rows.first())?;
    let cols = first.1.len();
    if cols == 0 {
        return None;
    }
    for row in &head.1 {
        if row.1.len() != cols {
            return None;
        }
        for c in &row.1 {
            if c.cell.row_span != 1 || c.cell.col_span != 1 || !is_fast_simple_cell(&c.cell) {
                return None;
            }
        }
    }
    for row in body_rows {
        if row.1.len() != cols {
            return None;
        }
        for c in &row.1 {
            if c.is_header
                || c.cell.row_span != 1
                || c.cell.col_span != 1
                || !is_fast_simple_cell(&c.cell)
            {
                return None;
            }
        }
    }
    Some(cols)
}

fn build_simple_table(
    attr: Attr,
    caption: Vec<Block>,
    cols: usize,
    head: (Attr, Vec<ReadRow>),
    bodies: Vec<(Attr, Vec<ReadRow>)>,
) -> Table {
    let mut col_specs = Vec::with_capacity(cols);
    if let Some(first_body_row) = bodies.first().and_then(|(_, rows)| rows.first()) {
        for c in &first_body_row.1 {
            col_specs.push(ColSpec {
                align: c.cell.align,
                width: ColWidth::ColWidthDefault,
            });
        }
    } else {
        col_specs.resize_with(cols, || ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        });
    }
    let to_rows = |rows: Vec<ReadRow>| -> Vec<Row> {
        let mut out = Vec::with_capacity(rows.len());
        for (row_attr, cells) in rows {
            let mut plain_cells = Vec::with_capacity(cells.len());
            for c in cells {
                plain_cells.push(c.cell);
            }
            out.push(Row {
                attr: row_attr,
                cells: plain_cells,
            });
        }
        out
    };
    let head_rows = to_rows(head.1);
    let mut table_bodies = Vec::with_capacity(bodies.len());
    for (body_attr, rows) in bodies {
        table_bodies.push(TableBody {
            attr: body_attr,
            row_head_columns: 0,
            head: Vec::new(),
            body: to_rows(rows),
        });
    }
    Table {
        attr,
        caption: Caption {
            short: None,
            long: caption,
        },
        col_specs,
        head: TableHead {
            attr: head.0,
            rows: head_rows,
        },
        bodies: table_bodies,
        foot: TableFoot::default(),
    }
}

fn columns(parser: &mut Parser<'_>) -> Parse<Vec<Width>> {
    let mut widths = Vec::new();
    if at_open(parser, "colgroup") {
        while at_open(parser, "colgroup") {
            parser.step()?;
            parser.advance();
            loop {
                skip_blank(parser);
                if parser.ends("colgroup") {
                    break;
                }
                if !at_open(parser, "col") {
                    return Err(Stop::Fail);
                }
                column(parser, &mut widths);
            }
            skip_blank(parser);
        }
    } else {
        while at_open(parser, "col") {
            parser.step()?;
            column(parser, &mut widths);
            skip_blank(parser);
        }
    }
    Ok(widths)
}

fn column(parser: &mut Parser<'_>, widths: &mut Vec<Width>) {
    let clean = match parser.peek() {
        Some(CompactTokenView::Open(_, attr_range)) => parser.clean_attrs(attr_range),
        _ => CleanAttrs::new(),
    };
    parser.advance();
    if matches!(parser.peek(), Some(CompactTokenView::Close("col"))) {
        parser.advance();
    }
    widths.push(parse_col_width(
        attribute(&clean, "width"),
        attribute(&clean, "style"),
    ));
}

/// Reads `thead`, `tbody` or `tfoot`: the attributes and the rows.
fn section(parser: &mut Parser<'_>, tag: &str) -> Parse<(Attr, Vec<ReadRow>)> {
    let attr = open_attr(parser);
    let mut rows = section_rows(parser, tag)?;
    let last_cell_is_implicit = rows
        .last()
        .and_then(|(_, cells)| cells.last())
        .is_some_and(|cell| !cell.explicitly_closed);
    if last_cell_is_implicit
        && rows.iter().enumerate().any(|(index, (_, cells))| {
            cells.iter().any(|cell| {
                u64::try_from(cell.cell.row_span).unwrap_or(0) > (rows.len() - index) as u64
            })
        })
    {
        // If the last cell has no close tag, a span past the section
        // makes Pandoc keep all later rows in the same section.
        loop {
            parser.step()?;
            skip_blank(parser);
            match parser.peek() {
                Some(CompactTokenView::Open(name @ ("tbody" | "tfoot"), _)) => {
                    rows.extend(section_rows(parser, name)?);
                }
                Some(CompactTokenView::Open("tr", _)) => {
                    rows.push(row(parser, 4)?);
                }
                _ => break,
            }
        }
    }
    Ok((attr, rows))
}

fn section_rows(parser: &mut Parser<'_>, tag: &str) -> Parse<Vec<ReadRow>> {
    parser.nested(|parser| {
        parser.advance();
        let mut rows = Vec::with_capacity(if tag == "thead" { 1 } else { 4 });
        let mut col_hint = 4usize;
        loop {
            parser.step()?;
            match skip_blank_peek(parser) {
                Some(CompactTokenView::Open("tr", _)) => {
                    let r = row(parser, col_hint)?;
                    col_hint = r.1.len().min(MAX_ROW_COL_HINT);
                    rows.push(r);
                }
                _ => {
                    if parser.ends(tag) {
                        break;
                    }
                    return Err(Stop::Fail);
                }
            }
        }
        Ok(rows)
    })
}

fn row(parser: &mut Parser<'_>, col_hint: usize) -> Parse<ReadRow> {
    let attr = open_attr(parser);
    let cells = parser.nested(|parser| {
        parser.advance();
        let mut cells = Vec::with_capacity(col_hint.min(MAX_ROW_COL_HINT));
        loop {
            parser.step()?;
            match skip_blank_peek(parser) {
                Some(CompactTokenView::Open(name @ ("td" | "th"), attr_range)) => {
                    let is_header = name == "th";
                    if let Some(align) = parser.simple_cell_alignment(attr_range) {
                        if let Some(content) = parser.try_plain_cell_content()? {
                            cells.push(ReadCell {
                                is_header,
                                explicitly_closed: true,
                                spans_to_group_end: false,
                                cell: Cell {
                                    attr: Attr::default(),
                                    align,
                                    row_span: 1,
                                    col_span: 1,
                                    content,
                                },
                            });
                            continue;
                        }
                        let content = parser.blocks_in(name)?;
                        cells.push(ReadCell {
                            is_header,
                            explicitly_closed: parser.previous_is_close("td")
                                || parser.previous_is_close("th"),
                            spans_to_group_end: false,
                            cell: Cell {
                                attr: Attr::default(),
                                align,
                                row_span: 1,
                                col_span: 1,
                                content,
                            },
                        });
                        continue;
                    }
                    let clean = parser.clean_attrs(attr_range);
                    let content = parser.blocks_in(name)?;
                    let attr = to_attr_excluding(&clean, &["align", "rowspan", "colspan"]);
                    let cell = build_cell(&clean, attr, content);
                    cells.push(ReadCell {
                        is_header,
                        explicitly_closed: parser.previous_is_close("td")
                            || parser.previous_is_close("th"),
                        spans_to_group_end: parser.native && cell.row_span == 0,
                        cell,
                    });
                }
                _ => {
                    if parser.ends("tr") {
                        break;
                    }
                    return Err(Stop::Fail);
                }
            }
        }
        Ok(cells)
    })?;
    Ok((attr, cells))
}
