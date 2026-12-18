//! External tabular data loading for `x_charts` (`.csv`, `.tsv`, `.xlsx`, `.json`).
//!
//! Enforces sandbox restrictions (`context.host().is_sandboxed()`) and root
//! containment (`include::is_within` + `canonical_path`), then reuses the
//! existing tabular parsers (`weavon-tabular`, `weavon-office`, `weavon-ast::json`).

use std::collections::HashMap;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::json::{JsonKind, JsonTape};
use weavon_core::{Context, PathKind};

use super::parse::{MAX_TEXT_CHARS, SourceSpec};
use super::{ChartKind, ChartOptions, Series};
use crate::include::data::format_json_cell;
use crate::include::is_within;
use crate::util::{is_absolute_path, join_path, parent_dir};

/// Maximum external data file size in bytes (4 MiB).
const MAX_DATA_FILE_BYTES: usize = 4 << 20;

/// Loads an external CSV, TSV, XLSX, or JSON file referenced by `spec` and
/// converts it into `(labels, series)`.
pub(crate) fn load_external_source(
    spec: &SourceSpec,
    kind: ChartKind,
    options: &ChartOptions,
    context: &mut Context,
) -> crate::StrResult<(Vec<String>, Vec<Series>)> {
    if context.host().is_sandboxed() {
        return Err(weavon_ast::join_text!(
            "external chart data source '",
            spec.path,
            "' is blocked in sandbox mode"
        )
        .into());
    }

    let base_dir = options.base_dir.clone().unwrap_or_else(|| {
        options
            .source_file
            .as_deref()
            .map(parent_dir)
            .unwrap_or_default()
    });
    let resolved = join_path(&base_dir, &spec.path);

    if !options.allow_outside_root {
        check_within_root(&spec.path, &resolved, &base_dir, options, context)?;
    }

    ensure_regular_file(&spec.path, &resolved, context)?;

    let limit = MAX_DATA_FILE_BYTES
        .min(usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX));
    let bytes = context
        .host()
        .read_regular_file(&resolved, Some(limit))
        .map_err(|err| format!("cannot read chart data source '{}': {err}", spec.path))?;

    let fmt = detect_format(&spec.path, spec.format.as_deref()).ok_or_else(|| {
        weavon_ast::join_text!("unsupported chart data format for '", spec.path, "'")
    })?;

    let max_rows = spec
        .limit
        .map_or(options.max_rows, |n| n.min(options.max_rows));
    let (headers, rows) = match fmt {
        ExternalFormat::Xlsx => parse_xlsx_rows(&bytes, spec, max_rows, context)?,
        ExternalFormat::Csv => {
            let text = decode_source(bytes, spec, context)?;
            parse_delimited_rows(&text, b',', Some(b'"'), spec, max_rows)?
        }
        ExternalFormat::Tsv => {
            let text = decode_source(bytes, spec, context)?;
            parse_delimited_rows(&text, b'\t', None, spec, max_rows)?
        }
        ExternalFormat::Json => {
            let text = decode_source(bytes, spec, context)?;
            parse_json_rows(text.as_bytes(), spec, max_rows, options)?
        }
    };

    if rows.is_empty() {
        return Err(
            weavon_ast::join_text!("chart data source '", spec.path, "' has no data rows").into(),
        );
    }
    build_series_from_table(&headers, &rows, spec, kind, options)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExternalFormat {
    Csv,
    Tsv,
    Xlsx,
    Json,
}

fn detect_format(path: &str, explicit: Option<&str>) -> Option<ExternalFormat> {
    let ext = match explicit {
        Some(f) => f.trim().to_ascii_lowercase(),
        None => path
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default(),
    };
    weavon_ast::match_name! { ext.as_str(),
        "csv" => Some(ExternalFormat::Csv),
        "tsv" => Some(ExternalFormat::Tsv),
        "xlsx" => Some(ExternalFormat::Xlsx),
        "json" => Some(ExternalFormat::Json),
        _ => None,
    }
}

fn check_within_root(
    raw_file: &str,
    resolved: &str,
    base_dir: &str,
    options: &ChartOptions,
    context: &mut Context,
) -> crate::StrResult<()> {
    let root = options.root.clone().unwrap_or_else(|| base_dir.to_owned());
    let cwd = context
        .host()
        .working_directory()
        .ok()
        .map(weavon_ast::Text::into_string);
    let make_abs = |path: &str| match &cwd {
        Some(c) if !is_absolute_path(path) => join_path(c, path),
        _ => join_path("", path),
    };
    let abs_root = make_abs(&root);
    let abs_target = make_abs(resolved);
    if is_absolute_path(raw_file) {
        return Err(weavon_ast::join_text!(
            "chart data source '",
            raw_file,
            "' is outside the allowed root '",
            abs_root,
            "'"
        )
        .into());
    }
    match context.host().canonical_path(&abs_root) {
        Ok(canon_root) => match context.host().canonical_path(&abs_target) {
            Ok(canon_target) => {
                if is_within(&canon_target, &canon_root) {
                    Ok(())
                } else {
                    Err(weavon_ast::join_text!("chart data source '", raw_file, "' is outside the allowed root '", abs_root, "'").into())
                }
            }
            Err(err) => Err(format!(
                "cannot resolve chart data source '{raw_file}' within allowed root '{abs_root}': {err}"
            ).into()),
        },
        Err(err) if err.kind() == std::io::ErrorKind::Unsupported => {
            if is_within(&abs_target, &abs_root) {
                Ok(())
            } else {
                Err(weavon_ast::join_text!("chart data source '", raw_file, "' is outside the allowed root '", abs_root, "'").into())
            }
        }
        Err(err) => Err(format!(
            "cannot resolve allowed root '{abs_root}' for chart data source '{raw_file}': {err}"
        ).into()),
    }
}

fn ensure_regular_file(
    raw_file: &str,
    resolved: &str,
    context: &mut Context,
) -> crate::StrResult<()> {
    match context.host().path_kind(resolved, true) {
        Ok(PathKind::File) => {}
        Ok(PathKind::Directory) => {
            return Err(weavon_ast::join_text!(
                "chart data source '",
                raw_file,
                "' is a directory, not a regular file"
            )
            .into());
        }
        Ok(PathKind::Missing) => {
            return Err(
                weavon_ast::join_text!("chart data source '", raw_file, "' was not found").into(),
            );
        }
        Ok(PathKind::SymbolicLink) => {
            return Err(weavon_ast::join_text!(
                "chart data source '",
                raw_file,
                "' is not a regular file"
            )
            .into());
        }
        Err(err) if err.kind() == std::io::ErrorKind::Unsupported => return Ok(()),
        Err(err) => {
            return Err(weavon_ast::join_text!(
                "cannot inspect chart data source '",
                raw_file,
                "': ",
                err
            )
            .into());
        }
    }
    let check_target = match context.host().path_kind(resolved, false) {
        Ok(PathKind::SymbolicLink) => match context.host().canonical_path(resolved) {
            Ok(target) => target.into_string(),
            Err(err) => {
                return Err(weavon_ast::join_text!(
                    "cannot resolve chart data source '",
                    raw_file,
                    "': ",
                    err
                )
                .into());
            }
        },
        _ => resolved.to_owned(),
    };
    match context.host().is_regular_file(&check_target) {
        Ok(true) => Ok(()),
        Ok(false) => Err(weavon_ast::join_text!("chart data source '", raw_file, "' is not a regular file (special files such as FIFOs, sockets, and devices are not allowed)").into()),
        Err(err) if err.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        Err(err) => Err(weavon_ast::join_text!("cannot inspect chart data source '", raw_file, "': ", err).into()),
    }
}

fn decode_source(
    bytes: Vec<u8>,
    spec: &SourceSpec,
    context: &mut Context,
) -> crate::StrResult<String> {
    let decoded = weavon_core::decode_text(bytes)
        .map_err(|error| format!("cannot read chart data source '{}': {error}", spec.path))?;
    if let Some(warning) = decoded.warning(&spec.path) {
        context.emit_diagnostic(warning);
    }
    Ok(decoded.text)
}

fn parse_delimited_rows(
    text: &str,
    delimiter: u8,
    quote: Option<u8>,
    spec: &SourceSpec,
    max_rows: usize,
) -> crate::StrResult<(Vec<String>, Vec<Vec<String>>)> {
    #[cfg(feature = "format-office")]
    {
        use std::ops::ControlFlow;
        if max_rows == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let csv_opts = weavon_tabular::CsvOptions {
            delimiter,
            quote,
            keep_space: false,
        };
        let row_cap = if spec.header {
            max_rows.saturating_add(1)
        } else {
            max_rows
        };
        let mut all_rows: Vec<Vec<String>> = Vec::new();
        weavon_tabular::scan_records(text, csv_opts, 256, |fields| {
            all_rows.push(fields.iter().map(|f| f.trim().to_owned()).collect());
            if all_rows.len() >= row_cap {
                Ok(ControlFlow::Break(()))
            } else {
                Ok(ControlFlow::Continue(()))
            }
        })
        .map_err(|e| format!("cannot parse '{}': {e}", spec.path))?;
        split_header(all_rows, spec.header)
    }
    #[cfg(not(feature = "format-office"))]
    {
        let _ = (text, delimiter, quote, spec, max_rows);
        Err("CSV/TSV chart sources require the `format-office` feature".into())
    }
}

fn parse_xlsx_rows(
    bytes: &[u8],
    spec: &SourceSpec,
    max_rows: usize,
    context: &mut Context,
) -> crate::StrResult<(Vec<String>, Vec<Vec<String>>)> {
    #[cfg(feature = "format-office")]
    {
        let range = match spec.range.as_deref() {
            Some(r) => Some(
                weavon_core::shared::parse_a1_range(r)
                    .ok_or_else(|| weavon_ast::join_text!("invalid Excel range '", r, "'"))?,
            ),
            None => None,
        };
        if max_rows == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let row_cap = Some(if spec.header {
            max_rows.saturating_add(1)
        } else {
            max_rows
        });
        let raw_rows = weavon_office::extract_sheet_rows(
            bytes,
            spec.sheet.as_deref(),
            range,
            row_cap,
            context,
            |first| Ok((0..first.len()).collect()),
        )
        .map_err(|e| format!("cannot parse Excel file '{}': {e}", spec.path))?;
        let text_rows: Vec<Vec<String>> = raw_rows
            .into_iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|c| crate::util::stringify_blocks(&c.content).trim().to_owned())
                    .collect()
            })
            .collect();
        split_header(text_rows, spec.header)
    }
    #[cfg(not(feature = "format-office"))]
    {
        let _ = (bytes, spec, max_rows, context);
        Err("XLSX chart sources require the `format-office` feature".into())
    }
}

fn parse_json_rows(
    bytes: &[u8],
    spec: &SourceSpec,
    max_rows: usize,
    options: &ChartOptions,
) -> crate::StrResult<(Vec<String>, Vec<Vec<String>>)> {
    let tape = JsonTape::parse_with_max_values(bytes, 500_000)
        .map_err(|e| format!("invalid JSON in '{}': {e}", spec.path))?;
    let root = tape.root();
    let Some(items) = root.as_array() else {
        return Err(weavon_ast::join_text!("'", spec.path, "': expected a JSON array").into());
    };
    if max_rows == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let max_cols = options.max_series.saturating_mul(4).saturating_add(16);
    let row_cap = if spec.header {
        max_rows.saturating_add(1)
    } else {
        max_rows
    };
    let slice: Vec<_> = items.take(row_cap).collect();
    let Some(first) = slice.first() else {
        return Ok((Vec::new(), Vec::new()));
    };
    match first.kind() {
        JsonKind::Object => {
            let mut headers: Vec<String> = Vec::new();
            let mut header_idx: HashMap<&str, usize> = HashMap::new();
            for item in slice.iter().take(max_rows) {
                if item.kind() != JsonKind::Object {
                    return Err(weavon_ast::join_text!(
                        "'",
                        spec.path,
                        "': JSON array items must all be objects"
                    )
                    .into());
                }
                for (k, _) in item.entries() {
                    if !header_idx.contains_key(k) {
                        if headers.len() >= max_cols {
                            return Err(format!(
                                "chart data source '{}' has more than {max_cols} columns (the column limit)",
                                spec.path
                            ).into());
                        }
                        let idx = headers.len();
                        header_idx.insert(k, idx);
                        headers.push(k.to_owned());
                    }
                }
            }
            let mut rows = Vec::with_capacity(slice.len().min(max_rows));
            for item in slice.iter().take(max_rows) {
                let mut row = vec![String::new(); headers.len()];
                for (k, v) in item.entries() {
                    if let Some(&pos) = header_idx.get(k) {
                        *row.at_mut(pos) = format_json_cell(v);
                    }
                }
                rows.push(row);
            }
            Ok((headers, rows))
        }
        JsonKind::Array => {
            let mut text_rows: Vec<Vec<String>> = Vec::with_capacity(slice.len());
            for item in &slice {
                if item.kind() != JsonKind::Array {
                    return Err(weavon_ast::join_text!(
                        "'",
                        spec.path,
                        "': JSON array items must all be arrays"
                    )
                    .into());
                }
                let mut row = Vec::new();
                for cell in item.items() {
                    if row.len() >= max_cols {
                        return Err(format!(
                            "chart data source '{}' has more than {max_cols} columns (the column limit)",
                            spec.path
                        ).into());
                    }
                    row.push(format_json_cell(cell));
                }
                text_rows.push(row);
            }
            split_header(text_rows, spec.header)
        }
        _ => Err(weavon_ast::join_text!(
            "'",
            spec.path,
            "': JSON array items must be objects or arrays"
        )
        .into()),
    }
}

fn split_header(
    mut rows: Vec<Vec<String>>,
    has_header: bool,
) -> crate::StrResult<(Vec<String>, Vec<Vec<String>>)> {
    if rows.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if has_header {
        let mut header = rows.remove_at(0);
        header.resize_with(width, String::new);
        Ok((header, rows))
    } else {
        let header = (1..=width)
            .map(|i| weavon_ast::join_text!("Column ", i))
            .collect();
        Ok((header, rows))
    }
}

fn resolve_col_index(headers: &[String], spec_col: &str) -> Option<usize> {
    if let Some(idx) = headers.iter().position(|h| h == spec_col) {
        return Some(idx);
    }
    if let Ok(one_based) = spec_col.parse::<usize>()
        && one_based >= 1
        && one_based <= headers.len()
    {
        return Some(one_based - 1);
    }
    None
}

fn build_series_from_table(
    headers: &[String],
    rows: &[Vec<String>],
    spec: &SourceSpec,
    kind: ChartKind,
    options: &ChartOptions,
) -> crate::StrResult<(Vec<String>, Vec<Series>)> {
    if headers.len() < 2 {
        return Err(weavon_ast::join_text!(
            "chart data source '",
            spec.path,
            "' needs at least 2 columns"
        )
        .into());
    }
    let x_idx = match spec.x_col.as_deref() {
        Some(col) => resolve_col_index(headers, col)
            .ok_or_else(|| format!("unknown x column '{col}' in '{}'", spec.path))?,
        None => 0,
    };
    let y_indices: Vec<usize> = if spec.y_cols.is_empty() {
        (0..headers.len()).filter(|&i| i != x_idx).collect()
    } else {
        let mut out = Vec::with_capacity(spec.y_cols.len());
        for col in &spec.y_cols {
            let idx = resolve_col_index(headers, col)
                .ok_or_else(|| format!("unknown y column '{col}' in '{}'", spec.path))?;
            out.push(idx);
        }
        out
    };
    if y_indices.len() > options.max_series {
        return Err(weavon_ast::join_text!(
            "chart data source '",
            spec.path,
            "' selects more than ",
            options.max_series,
            " series (the series limit)"
        )
        .into());
    }

    let mut labels = Vec::new();
    let mut series: Vec<Series> = y_indices
        .iter()
        .map(|&idx| {
            let name = headers
                .get(idx)
                .filter(|h| !h.is_empty())
                .cloned()
                .unwrap_or_else(|| weavon_ast::join_text!("Series ", idx + 1));
            Series {
                name,
                color: None,
                points: Vec::with_capacity(rows.len()),
            }
        })
        .collect();

    for (row_idx, row) in rows.iter().enumerate() {
        let x_cell = row.get(x_idx).map_or("", String::as_str).trim();
        let x_val = if kind == ChartKind::Scatter {
            let x = x_cell.parse::<f64>().map_err(|_| {
                format!(
                    "row {} in '{}' has non-numeric scatter x value '{x_cell}'",
                    row_idx + 1,
                    spec.path
                )
            })?;
            if !x.is_finite() {
                continue;
            }
            x
        } else {
            if x_cell.chars().count() > MAX_TEXT_CHARS {
                return Err(format!(
                    "a label in '{}' exceeds {MAX_TEXT_CHARS} characters",
                    spec.path
                )
                .into());
            }
            labels.push(x_cell.to_owned());
            row_idx as f64
        };
        for (s_pos, &col_idx) in y_indices.iter().enumerate() {
            let cell = row.get(col_idx).map_or("", String::as_str).trim();
            if cell.is_empty() {
                continue;
            }
            let y: f64 = cell.parse().map_err(|_| {
                format!(
                    "row {} column '{}' in '{}' has non-numeric value '{cell}'",
                    row_idx + 1,
                    headers.get(col_idx).map_or("", String::as_str),
                    spec.path
                )
            })?;
            if y.is_finite() {
                series[s_pos].points.push((x_val, y));
            }
        }
    }

    if series.iter().all(|s| s.points.is_empty()) {
        return Err(weavon_ast::join_text!(
            "chart data source '",
            spec.path,
            "' produced no numeric data points"
        )
        .into());
    }
    Ok((labels, series))
}
