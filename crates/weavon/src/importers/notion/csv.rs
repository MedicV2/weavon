//! Reads a Notion database that a Notion export holds as CSV.

use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Inline, Meta, Pandoc, Row, Table,
    TableBody, TableFoot, TableHead,
};
use weavon_core::shared::IntoText;
use weavon_core::{Context, Error, Result};

use crate::importers::{meta_inlines, slugify, words_to_inlines};

pub(super) fn parse_notion_csv(text: &str, title: &str, context: &Context) -> Result<Pandoc> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let max_cells = context.limits.max_table_cells;
    let rows = parse_csv_rows(text, max_cells)?;

    let mut meta = Meta::default();
    let mut blocks = Vec::new();
    if !title.is_empty() {
        meta.insert("title", meta_inlines(title));
        blocks.push(Block::header(
            1,
            Attr::new(slugify(title), Vec::new(), Vec::new()),
            words_to_inlines(title),
        ));
    }

    let num_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() || num_cols == 0 {
        return Ok(Pandoc { meta, blocks });
    }
    if rows
        .len()
        .checked_mul(num_cols)
        .is_none_or(|total| total > max_cells)
    {
        return Err(Error::Parse(
            weavon_ast::join_text!(
                "Notion CSV table exceeds maximum cell limit (",
                max_cells,
                ")"
            )
            .into_text(),
        ));
    }

    let make_row = |fields: Vec<String>| -> Row {
        let mut cells = Vec::with_capacity(num_cols);
        for i in 0..num_cols {
            let value = fields.get(i).map_or("", String::as_str);
            let content = csv_cell_blocks(value);
            cells.push(Cell {
                attr: Attr::default(),
                align: Alignment::AlignDefault,
                row_span: 1,
                col_span: 1,
                content,
            });
        }
        Row {
            attr: Attr::default(),
            cells,
        }
    };

    let mut iter = rows.into_iter();
    let head_rows = iter.next().map(|r| vec![make_row(r)]).unwrap_or_default();
    let body_rows: Vec<Row> = iter.map(make_row).collect();

    let col_specs = vec![
        ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        };
        num_cols
    ];

    blocks.push(Block::Table(Box::new(Table {
        attr: Attr::new(
            "",
            vec![weavon_core::shared::text_from("notion-database")],
            Vec::new(),
        ),
        caption: Caption::default(),
        col_specs,
        head: TableHead {
            attr: Attr::default(),
            rows: head_rows,
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: body_rows,
        }],
        foot: TableFoot::default(),
    })));

    Ok(Pandoc { meta, blocks })
}

fn parse_csv_rows(input: &str, max_cells: usize) -> Result<Vec<Vec<String>>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut total_cells = 0usize;

    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            '"' if !field_started && field.is_empty() => {
                in_quotes = true;
                field_started = true;
            }
            ',' => {
                total_cells = total_cells.saturating_add(1);
                if total_cells > max_cells {
                    return Err(Error::Parse(
                        weavon_ast::join_text!(
                            "Notion CSV table exceeds maximum cell limit (",
                            max_cells,
                            ")"
                        )
                        .into_text(),
                    ));
                }
                row.push(std::mem::take(&mut field));
                field_started = false;
            }
            '\n' => {
                if field_started || !field.is_empty() || !row.is_empty() {
                    total_cells = total_cells.saturating_add(1);
                    if total_cells > max_cells {
                        return Err(Error::Parse(
                            weavon_ast::join_text!(
                                "Notion CSV table exceeds maximum cell limit (",
                                max_cells,
                                ")"
                            )
                            .into_text(),
                        ));
                    }
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                field_started = false;
            }
            other => {
                field.push(other);
                field_started = true;
            }
        }
    }
    if field_started || !field.is_empty() || !row.is_empty() {
        total_cells = total_cells.saturating_add(1);
        if total_cells > max_cells {
            return Err(Error::Parse(
                weavon_ast::join_text!(
                    "Notion CSV table exceeds maximum cell limit (",
                    max_cells,
                    ")"
                )
                .into_text(),
            ));
        }
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn csv_cell_blocks(value: &str) -> Vec<Block> {
    if value.trim().is_empty() {
        return Vec::new();
    }
    let mut inlines = Vec::new();
    for (idx, line) in value.split('\n').enumerate() {
        let line_inlines = words_to_inlines(line);
        if idx > 0 && !inlines.is_empty() && !line_inlines.is_empty() {
            inlines.push(Inline::LineBreak);
        }
        inlines.extend(line_inlines);
    }
    if inlines.is_empty() {
        Vec::new()
    } else {
        vec![Block::Plain(inlines)]
    }
}
