//! Live data table includes for `x_include` (`.csv`, `.tsv`, `.xlsx`, `.json`).

mod json;
pub(crate) use json::format_json_cell;
pub(super) use json::parse_json;

use weavon_ast::{
    Attr, Block, Caption, Cell, ColSpec, Inline, Row, Table, TableBody, TableFoot, TableHead,
};
use weavon_core::{Context, Error};

use crate::WeavonResult as Result;

use super::fail;

#[cfg(feature = "format-office")]
use weavon_core::shared::{IntoText, parse_a1_range};

#[cfg(feature = "format-office")]
use crate::util::stringify_blocks;

/// Data formats supported directly as live tables in `x_include`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DataFormat {
    Csv,
    Tsv,
    Xlsx,
    Json,
}

impl DataFormat {
    /// Detects a live data table format from an explicit `format=` attribute
    /// or the file extension.
    pub(super) fn detect(path: &str, explicit: Option<&str>) -> Option<Self> {
        let name = match explicit {
            Some(fmt) => fmt.trim().to_ascii_lowercase(),
            None => path
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase())
                .unwrap_or_default(),
        };
        weavon_ast::match_name! { name.as_str(),
            "csv" => Some(Self::Csv),
            "tsv" => Some(Self::Tsv),
            "xlsx" => Some(Self::Xlsx),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    pub(super) fn is_binary(self) -> bool {
        matches!(self, Self::Xlsx)
    }
}

/// Attributes of an include directive that control table extraction.
pub(super) struct TableSpec<'a> {
    pub(super) id: &'a str,
    pub(super) header: Option<&'a str>,
    pub(super) limit: Option<&'a str>,
    pub(super) columns: Option<&'a str>,
    pub(super) caption: Option<&'a str>,
    pub(super) sheet: Option<&'a str>,
    pub(super) range: Option<&'a str>,
    pub(super) pointer: Option<&'a str>,
}

impl TableSpec<'_> {
    pub(super) fn has_table_attrs(&self) -> bool {
        self.header.is_some()
            || self.limit.is_some()
            || self.columns.is_some()
            || self.caption.is_some()
            || self.sheet.is_some()
            || self.range.is_some()
            || self.pointer.is_some()
    }
}

/// Outcome of loading a `.json` include.
pub(super) enum JsonOutcome {
    /// Converted to zero or one `Block::Table`.
    Blocks(Vec<Block>),
    /// Detected a Pandoc AST JSON document with no table attributes; fall back
    /// to the regular Pandoc JSON reader.
    PandocAst,
}

pub(super) fn decode_delimited(
    bytes: Vec<u8>,
    path: &str,
    context: &mut Context,
) -> Result<String> {
    let text = super::decode_file(bytes, path, context)?;
    if text.contains('\0') {
        return Err(fail(
            context,
            "E_INCLUDE_DIRECTIVE",
            weavon_ast::join_text!(path, ": the CSV/TSV text contains a NUL character"),
            "save the file as UTF-8 text",
        ));
    }
    Ok(text)
}

/// Streams CSV or TSV text into a bounded Pandoc `Block::Table`.
///
/// Stops scanning as soon as `limit` rows (+ optional header) are read,
/// resolves `columns` on the first record so unselected cells are never
/// allocated, widens ragged rows instead of dropping extra columns, and
/// checks `max_table_cells` incrementally before allocating each row.
pub(super) fn parse_delimited(
    text: &str,
    format: DataFormat,
    spec: &TableSpec<'_>,
    path: &str,
    context: &mut Context,
) -> Result<Vec<Block>> {
    #[cfg(feature = "format-office")]
    {
        use std::ops::ControlFlow;

        let (delimiter, quote) = match format {
            DataFormat::Csv => (b',', Some(b'"')),
            DataFormat::Tsv => (b'\t', None),
            _ => return Err(Error::UnknownReader("tabular".into_text()).into()),
        };
        let has_header = parse_bool_attr(spec.header, true, path, "header", context)?;
        let limit = parse_usize_attr(spec.limit, path, "limit", context)?;
        let max_rows = limit.map(|n| if has_header { n.saturating_add(1) } else { n });
        if max_rows == Some(0) {
            return Ok(Vec::new());
        }
        let max_cells = context.limits.max_table_cells;
        let max_fields_per_row = if spec.columns.is_some() {
            max_cells.max(16_384)
        } else {
            max_cells.max(1)
        };
        let options = weavon_tabular::CsvOptions {
            delimiter,
            quote,
            keep_space: false,
        };

        let mut rows: Vec<Row> = Vec::new();
        let mut selected: Option<Vec<usize>> = None;
        let mut max_width = 0usize;
        let mut diag_err: Option<(&'static str, String, &'static str)> = None;

        let scan_res = weavon_tabular::scan_records(text, options, max_fields_per_row, |fields| {
            let next_rows = rows.len() + 1;
            if rows.is_empty() {
                if spec.columns.is_some() {
                    let header_names: Vec<String> = if has_header {
                        fields.iter().map(|f| f.trim().to_owned()).collect()
                    } else {
                        vec![String::new(); fields.len()]
                    };
                    let sel = match select_column_indices_raw(
                        &header_names,
                        has_header,
                        spec.columns,
                        path,
                    ) {
                        Ok(sel) => sel,
                        Err((msg, help)) => {
                            diag_err = Some(("E_INCLUDE_DIRECTIVE", msg, help));
                            return Err(Error::App(String::new().into_text()));
                        }
                    };
                    if let Err(msg) = check_cell_limit_raw(next_rows, sel.len(), max_cells, path) {
                        diag_err = Some((
                            "E_INCLUDE_BUDGET",
                            msg,
                            "use `limit`, `columns`, or `range` to include a smaller slice",
                        ));
                        return Err(Error::App(String::new().into_text()));
                    }
                    let cells = sel
                        .iter()
                        .map(|&idx| {
                            fields
                                .get(idx)
                                .map_or_else(Cell::default, |f| weavon_tabular::parse_cell(f))
                        })
                        .collect();
                    max_width = sel.len();
                    selected = Some(sel);
                    rows.push(Row {
                        cells,
                        ..Row::default()
                    });
                } else {
                    max_width = fields.len();
                    if let Err(msg) = check_cell_limit_raw(next_rows, max_width, max_cells, path) {
                        diag_err = Some((
                            "E_INCLUDE_BUDGET",
                            msg,
                            "use `limit`, `columns`, or `range` to include a smaller slice",
                        ));
                        return Err(Error::App(String::new().into_text()));
                    }
                    let cells = fields
                        .iter()
                        .map(|f| weavon_tabular::parse_cell(f))
                        .collect();
                    rows.push(Row {
                        cells,
                        ..Row::default()
                    });
                }
            } else if let Some(ref sel) = selected {
                if let Err(msg) = check_cell_limit_raw(next_rows, sel.len(), max_cells, path) {
                    diag_err = Some((
                        "E_INCLUDE_BUDGET",
                        msg,
                        "use `limit`, `columns`, or `range` to include a smaller slice",
                    ));
                    return Err(Error::App(String::new().into_text()));
                }
                let cells = sel
                    .iter()
                    .map(|&idx| {
                        fields
                            .get(idx)
                            .map_or_else(Cell::default, |f| weavon_tabular::parse_cell(f))
                    })
                    .collect();
                rows.push(Row {
                    cells,
                    ..Row::default()
                });
            } else {
                // Widen ragged rows instead of silently dropping extra columns.
                max_width = max_width.max(fields.len());
                if let Err(msg) = check_cell_limit_raw(next_rows, max_width, max_cells, path) {
                    diag_err = Some((
                        "E_INCLUDE_BUDGET",
                        msg,
                        "use `limit`, `columns`, or `range` to include a smaller slice",
                    ));
                    return Err(Error::App(String::new().into_text()));
                }
                let cells = fields
                    .iter()
                    .map(|f| weavon_tabular::parse_cell(f))
                    .collect();
                rows.push(Row {
                    cells,
                    ..Row::default()
                });
            }

            if max_rows.is_some_and(|cap| rows.len() >= cap) {
                Ok(ControlFlow::Break(()))
            } else {
                Ok(ControlFlow::Continue(()))
            }
        });

        if let Some((code, msg, help)) = diag_err {
            return Err(fail(context, code, msg, help));
        }
        if let Err(err) = scan_res {
            let code = if err.to_string().contains("limit") {
                "E_INCLUDE_BUDGET"
            } else {
                "E_INCLUDE_DIRECTIVE"
            };
            return Err(fail(
                context,
                code,
                weavon_ast::join_text!(path, ": ", err),
                "check the CSV/TSV syntax or reduce the table size",
            ));
        }

        if rows.is_empty() || max_width == 0 {
            return Ok(Vec::new());
        }
        if selected.is_none() {
            for row in &mut rows {
                if row.cells.len() < max_width {
                    row.cells.resize_with(max_width, Cell::default);
                }
            }
        }
        Ok(vec![build_table(rows, max_width, has_header, spec)])
    }
    #[cfg(not(feature = "format-office"))]
    {
        let _ = (text, spec, path, context);
        let name = if format == DataFormat::Csv {
            "csv"
        } else {
            "tsv"
        };
        Err(Error::UnknownReader(name.into()).into())
    }
}

/// Parses an `.xlsx` workbook into a bounded Pandoc `Block::Table` using exact
/// 1-based worksheet coordinates.
pub(super) fn parse_xlsx(
    bytes: &[u8],
    spec: &TableSpec<'_>,
    path: &str,
    context: &mut Context,
) -> Result<Vec<Block>> {
    #[cfg(feature = "format-office")]
    {
        let has_header = parse_bool_attr(spec.header, true, path, "header", context)?;
        let limit = parse_usize_attr(spec.limit, path, "limit", context)?;
        let max_rows = limit.map(|n| if has_header { n.saturating_add(1) } else { n });
        let range = match spec.range {
            Some(range_str) => Some(parse_a1_range(range_str).ok_or_else(|| {
                fail(
                    context,
                    "E_INCLUDE_DIRECTIVE",
                    weavon_ast::join_text!(path, ": invalid Excel range `", range_str, "`"),
                    "use A1 notation such as `A1:D20` or `B2`",
                )
            })?),
            None => None,
        };

        let mut col_err: Option<(String, &'static str)> = None;
        let result = weavon_office::extract_sheet_rows(
            bytes,
            spec.sheet,
            range,
            max_rows,
            context,
            |first_row| {
                let header_names: Vec<String> = if has_header {
                    first_row
                        .iter()
                        .map(|c| stringify_blocks(&c.content).trim().to_owned())
                        .collect()
                } else {
                    vec![String::new(); first_row.len()]
                };
                match select_column_indices_raw(&header_names, has_header, spec.columns, path) {
                    Ok(selected) => Ok(selected),
                    Err((msg, help)) => {
                        col_err = Some((msg, help));
                        Err(Error::App(String::new().into_text()))
                    }
                }
            },
        );
        if let Some((msg, help)) = col_err {
            return Err(fail(context, "E_INCLUDE_DIRECTIVE", msg, help));
        }
        let rows = result.map_err(|err| {
            let msg = err.to_string();
            let code = if msg.contains("limit") {
                "E_INCLUDE_BUDGET"
            } else {
                "E_INCLUDE_DIRECTIVE"
            };
            let help = if msg.contains("sheet `") {
                "specify a valid sheet name or 1-based sheet index"
            } else {
                "check that the file is a valid .xlsx workbook within table limits"
            };
            fail(context, code, weavon_ast::join_text!(path, ": ", msg), help)
        })?;
        let Some(first) = rows.first() else {
            return Ok(Vec::new());
        };
        let width = first.cells.len();
        if width == 0 {
            return Ok(Vec::new());
        }
        Ok(vec![build_table(rows, width, has_header, spec)])
    }
    #[cfg(not(feature = "format-office"))]
    {
        let _ = (bytes, spec, path, context);
        Err(Error::UnknownReader("xlsx".into()).into())
    }
}

fn select_column_indices_raw(
    headers: &[String],
    allow_names: bool,
    columns: Option<&str>,
    path: &str,
) -> std::result::Result<Vec<usize>, (String, &'static str)> {
    let width = headers.len();
    let Some(raw) = columns else {
        return Ok((0..width).collect());
    };
    let mut selected = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            return Err((
                weavon_ast::join_text!(path, ": empty entry in `columns` attribute `", raw, "`"),
                "list comma-separated column names or 1-based column numbers",
            ));
        }
        let found = if allow_names && let Some(idx) = headers.iter().position(|h| h == token) {
            Some(idx)
        } else if let Ok(one_based) = token.parse::<usize>()
            && one_based >= 1
            && one_based <= width
        {
            Some(one_based - 1)
        } else {
            None
        };
        match found {
            Some(idx) => selected.push(idx),
            None => {
                return Err((
                    weavon_ast::join_text!(path, ": unknown column `", token, "` in `columns`"),
                    "use a column header name or a 1-based column index",
                ));
            }
        }
    }
    if selected.is_empty() {
        return Err((
            weavon_ast::join_text!(path, ": `columns` must select at least one column"),
            "specify one or more column names or 1-based indices",
        ));
    }
    Ok(selected)
}

fn select_column_indices(
    headers: &[String],
    allow_names: bool,
    columns: Option<&str>,
    path: &str,
    context: &mut Context,
) -> Result<Vec<usize>> {
    select_column_indices_raw(headers, allow_names, columns, path)
        .map_err(|(msg, help)| fail(context, "E_INCLUDE_DIRECTIVE", msg, help))
}

fn check_cell_limit_raw(
    rows: usize,
    cols: usize,
    max_cells: usize,
    path: &str,
) -> std::result::Result<(), String> {
    let total = rows.checked_mul(cols);
    if total.is_none_or(|n| n > max_cells) {
        return Err(format!(
            "{path}: table ({rows}x{cols}) exceeds max_table_cells limit of {max_cells}"
        ));
    }
    Ok(())
}

fn check_cell_limit(
    rows: usize,
    cols: usize,
    max_cells: usize,
    path: &str,
    context: &mut Context,
) -> Result<()> {
    check_cell_limit_raw(rows, cols, max_cells, path).map_err(|msg| {
        fail(
            context,
            "E_INCLUDE_BUDGET",
            msg,
            "use `limit`, `columns`, or `range` to include a smaller slice",
        )
    })
}

fn build_table(rows: Vec<Row>, width: usize, has_header: bool, spec: &TableSpec<'_>) -> Block {
    let mut rows_iter = rows.into_iter();
    let head_rows = if has_header {
        rows_iter.next().into_iter().collect()
    } else {
        Vec::new()
    };
    let rows: Vec<Row> = rows_iter.collect();
    let caption = match spec.caption.map(str::trim).filter(|c| !c.is_empty()) {
        Some(text) => Caption {
            short: None,
            long: vec![Block::Plain(text_inlines(text))],
        },
        None => Caption::default(),
    };
    Block::Table(Box::new(Table {
        attr: Attr::new(spec.id, Vec::new(), Vec::new()),
        caption,
        col_specs: vec![ColSpec::default(); width],
        head: TableHead {
            rows: head_rows,
            ..TableHead::default()
        },
        bodies: vec![TableBody {
            body: rows,
            ..TableBody::default()
        }],
        foot: TableFoot::default(),
    }))
}

fn parse_bool_attr(
    value: Option<&str>,
    default: bool,
    path: &str,
    name: &str,
    context: &mut Context,
) -> Result<bool> {
    let Some(raw) = value else {
        return Ok(default);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(fail(
            context,
            "E_INCLUDE_DIRECTIVE",
            format!("{path}: `{name}` must be `true` or `false`, not `{raw}`"),
            "use `true` or `false`",
        )),
    }
}

fn parse_usize_attr(
    value: Option<&str>,
    path: &str,
    name: &str,
    context: &mut Context,
) -> Result<Option<usize>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    raw.trim().parse::<usize>().map(Some).map_err(|_| {
        fail(
            context,
            "E_INCLUDE_DIRECTIVE",
            format!("{path}: `{name}` must be a non-negative integer, not `{raw}`"),
            "use a whole number such as `limit=20`",
        )
    })
}

fn text_cell(text: &str) -> Cell {
    let inlines = text_inlines(text);
    Cell {
        content: if inlines.is_empty() {
            Vec::new()
        } else {
            vec![Block::Plain(inlines)]
        },
        ..Cell::default()
    }
}

fn text_inlines(text: &str) -> Vec<Inline> {
    let mut parts = Vec::new();
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        let mut in_space = false;
        let mut start = 0;
        for (pos, ch) in line.char_indices() {
            let space = matches!(ch, ' ' | '\t');
            if space != in_space {
                if in_space {
                    parts.push(Inline::Space);
                } else if pos > start
                    && let Some(seg) = line.get(start..pos)
                {
                    parts.push(Inline::Str(weavon_core::shared::text_from(seg)));
                }
                start = pos;
                in_space = space;
            }
        }
        if in_space {
            parts.push(Inline::Space);
        } else if start < line.len()
            && let Some(seg) = line.get(start..)
        {
            parts.push(Inline::Str(weavon_core::shared::text_from(seg)));
        }
        if lines.peek().is_some() {
            parts.push(Inline::LineBreak);
        }
    }
    parts
}
