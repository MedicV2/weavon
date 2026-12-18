//! Data-source loaders for `weavon merge` (CSV, TSV, JSON, YAML, XLSX).
//!
//! All loaders reuse existing workspace parsers (`weavon-tabular`,
//! `weavon::ast::json`, `weavon-yaml`, `weavon-office`) and enforce strict
//! row, cell, nesting, and file-size budgets.

use crate::CliResult;
use std::collections::HashSet;
use std::ops::ControlFlow;
use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;

use weavon::ast::json::{JsonKind, JsonTape, JsonValue};
use weavon::{Context, Error};
use weavon_office::SheetValue;
use weavon_yaml::{
    Entrance, Limits as YamlLimits, Node as YamlNode, ResolveOptions, Value as YamlValue,
};

use crate::node::NodeExt;
use weavon::shared::parse_a1_range;

/// Maximum number of merge records accepted from a single dataset.
pub(super) const MAX_MERGE_ROWS: usize = 50_000;
/// Maximum number of cells / value nodes materialized across a dataset.
pub(super) const MAX_MERGE_CELLS: usize = 1_000_000;
/// Maximum number of columns in a single CSV/TSV/XLSX record.
const MAX_FIELDS_PER_ROW: usize = 4_096;
/// Maximum nesting depth for JSON and YAML values.
const MAX_VALUE_DEPTH: usize = 64;
/// Maximum number of JSON tape values accepted before failing cleanly.
const MAX_JSON_VALUES: usize = 2_000_000;
/// Maximum byte length of a single data file (64 MiB).
pub(super) const MAX_DATA_FILE_BYTES: usize = 64 << 20;

/// Supported dataset formats for `weavon merge --data`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DataFormat {
    /// Comma-separated values (`.csv`).
    Csv,
    /// Tab-separated values (`.tsv`).
    Tsv,
    /// JSON array of objects or wrapper object (`.json`).
    Json,
    /// YAML sequence of mappings or wrapper mapping (`.yaml`, `.yml`).
    Yaml,
    /// Excel workbook (`.xlsx`).
    Xlsx,
}

impl DataFormat {
    /// Parses an explicit `--data-format` value.
    pub(super) fn parse(name: &str) -> CliResult<Self> {
        weavon::ast::match_name! { name.trim().to_ascii_lowercase().as_str(),
            "csv" => Ok(Self::Csv),
            "tsv" => Ok(Self::Tsv),
            "json" => Ok(Self::Json),
            "yaml" | "yml" => Ok(Self::Yaml),
            "xlsx" => Ok(Self::Xlsx),
            other => Err(crate::opt_err_fmt(format_args!(
                "weavon merge: unsupported data format '{other}'. Use csv, tsv, json, yaml or xlsx."
            ))
            .into()),
        }
    }

    /// Detects the dataset format from an explicit option or file extension.
    pub(super) fn detect(path: &str, explicit: Option<&str>) -> CliResult<Self> {
        if let Some(name) = explicit {
            return Self::parse(name);
        }
        let filename = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let ext = filename
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        weavon::ast::match_name! { ext.as_str(),
            "csv" => Ok(Self::Csv),
            "tsv" => Ok(Self::Tsv),
            "json" => Ok(Self::Json),
            "yaml" | "yml" => Ok(Self::Yaml),
            "xlsx" => Ok(Self::Xlsx),
            "" => Err(crate::opt_err_fmt(format_args!(
                "weavon merge: cannot infer data format from '{path}'. Specify --data-format csv|tsv|json|yaml|xlsx."
            )).into()),
            other => Err(crate::opt_err_fmt(format_args!(
                "weavon merge: unsupported data file extension '.{other}' for '{path}'. Use .csv, .tsv, .json, .yaml, .yml or .xlsx (or pass --data-format)."
            )).into()),
        }
    }
}

/// Options controlling dataset loading.
#[derive(Debug, Clone, Default)]
pub(super) struct DataLoadOptions<'a> {
    /// Explicit `--data-format` override.
    pub(super) format: Option<&'a str>,
    /// Optional XLSX worksheet name or 1-based sheet index (`--sheet`).
    pub(super) sheet: Option<&'a str>,
    /// Optional XLSX A1 cell range (`--range`).
    pub(super) range: Option<&'a str>,
}

/// A dynamically typed field value inside a merge record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MergeValue {
    /// Explicit null or missing value.
    Null,
    /// Boolean scalar.
    Bool(bool),
    /// Exact numeric lexeme preserved as text.
    Number(String),
    /// String scalar.
    String(String),
    /// Ordered sequence of nested values.
    List(Vec<MergeValue>),
    /// Keyed mapping of nested fields.
    Map(MergeMap),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct MergeMap(Vec<(String, MergeValue)>);

impl MergeMap {
    pub(super) fn new() -> Self {
        Self(Vec::new())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn insert(&mut self, key: String, value: MergeValue) {
        match self
            .0
            .binary_search_by(|(k, _)| k.as_str().cmp(key.as_str()))
        {
            Ok(idx) => self.0[idx].1 = value,
            Err(idx) => self.0.insert(idx, (key, value)),
        }
    }

    pub(super) fn get(&self, key: &str) -> Option<&MergeValue> {
        let idx = self.0.binary_search_by(|(k, _)| k.as_str().cmp(key)).ok()?;
        Some(&self.0[idx].1)
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.0
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .is_ok()
    }

    pub(super) fn iter(&self) -> std::slice::Iter<'_, (String, MergeValue)> {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a MergeMap {
    type Item = &'a (String, MergeValue);
    type IntoIter = std::slice::Iter<'a, (String, MergeValue)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl MergeValue {
    /// Returns whether this value is considered truthy in `{{#if ...}}` and
    /// `{{#unless ...}}` conditionals.
    pub(super) fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(b) => *b,
            Self::Number(raw) => {
                let trimmed = raw.trim();
                !trimmed.is_empty() && trimmed.parse::<f64>().ok() != Some(0.0)
            }
            Self::String(s) => !s.is_empty(),
            Self::List(items) => !items.is_empty(),
            Self::Map(entries) => !entries.is_empty(),
        }
    }

    /// Formats a scalar value as plain text for interpolation.
    pub(super) fn to_display_string(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Bool(true) => "true".to_owned(),
            Self::Bool(false) => "false".to_owned(),
            Self::Number(n) | Self::String(n) => n.clone(),
            Self::List(items) => items
                .iter()
                .map(Self::to_display_string)
                .collect::<Vec<_>>()
                .join(", "),
            Self::Map(_) => String::new(),
        }
    }

    /// Returns a scalar string representation if this value is a scalar
    /// (`String`, `Number`, or `Bool`).
    pub(super) fn as_scalar_text(&self) -> Option<String> {
        match self {
            Self::Bool(true) => Some("true".to_owned()),
            Self::Bool(false) => Some("false".to_owned()),
            Self::Number(n) | Self::String(n) => Some(n.clone()),
            Self::Null | Self::List(_) | Self::Map(_) => None,
        }
    }

    /// Looks up a child segment in a map or list (numeric index).
    pub(super) fn get(&self, segment: &str) -> Option<&Self> {
        match self {
            Self::Map(entries) => entries.get(segment),
            Self::List(items) => segment.parse::<usize>().ok().and_then(|idx| items.get(idx)),
            _ => None,
        }
    }
}

/// One record of the dataset.
pub(super) type MergeRow = MergeMap;

/// Loaded dataset rows plus optional shared wrapper defaults (from top-level
/// sibling fields of a JSON/YAML wrapper object) stored once instead of cloned
/// into every row.
#[derive(Debug, Clone, Default)]
pub(super) struct MergeDataset {
    pub(super) rows: Vec<MergeRow>,
    pub(super) defaults: Option<MergeRow>,
}

/// Looks up `key` in `row`, falling back to shared wrapper `defaults`.
pub(super) fn lookup_field<'a>(
    row: &'a MergeRow,
    defaults: Option<&'a MergeRow>,
    key: &str,
) -> Option<&'a MergeValue> {
    row.get(key).or_else(|| defaults.and_then(|d| d.get(key)))
}

/// Loads dataset rows and optional shared defaults from raw bytes according to
/// `path` and `options`.
///
/// # Errors
///
/// Returns an error if the format is unknown, the file is malformed or empty,
/// or any row/cell/depth budget is exceeded.
pub(super) fn load_dataset(
    bytes: &[u8],
    path: &str,
    options: &DataLoadOptions<'_>,
    context: &mut Context,
) -> CliResult<MergeDataset> {
    let format = DataFormat::detect(path, options.format)?;
    if format != DataFormat::Xlsx && (options.sheet.is_some() || options.range.is_some()) {
        return Err(crate::opt_err(
            "weavon merge: --sheet and --range can only be used with XLSX data files.",
        )
        .into());
    }
    if bytes.is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: data file '{path}' is empty."
        ))
        .into());
    }
    let dataset = match format {
        DataFormat::Csv => MergeDataset {
            rows: load_delimited(bytes, b',', Some(b'"'), path)?,
            defaults: None,
        },
        DataFormat::Tsv => MergeDataset {
            rows: load_delimited(bytes, b'\t', None, path)?,
            defaults: None,
        },
        DataFormat::Json => load_json(bytes, path)?,
        DataFormat::Yaml => load_yaml(bytes, path)?,
        DataFormat::Xlsx => MergeDataset {
            rows: load_xlsx(bytes, path, options.sheet, options.range, context)?,
            defaults: None,
        },
    };
    if dataset.rows.is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: data file '{path}' contains no data rows."
        ))
        .into());
    }
    Ok(dataset)
}

/// Decodes text bytes for CSV/TSV/YAML, stripping a UTF-8 BOM and rejecting
/// embedded NUL bytes or non-UTF-8 binary data cleanly.
fn decode_utf8_text<'a>(bytes: &'a [u8], path: &str) -> CliResult<&'a str> {
    let rest = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if rest.contains(&0) {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: data file '{path}' contains NUL bytes and is not valid text."
        ))
        .into());
    }
    std::str::from_utf8(rest)
        .map_err(|err| {
            crate::parse_err_fmt(format_args!(
                "weavon merge: data file '{path}' is not valid UTF-8: {err}"
            ))
        })
        .map_err(Into::into)
}

/// Converts a plain spreadsheet / CSV cell string into a `MergeValue`.
fn cell_to_value(text: &str) -> MergeValue {
    match text {
        "true" => MergeValue::Bool(true),
        "false" => MergeValue::Bool(false),
        other => MergeValue::String(other.to_owned()),
    }
}

/// Allocates the next `col_N` fallback header name starting at `start` that is
/// not already present in `used`, inserting the chosen name into `used`.
fn next_fallback_col_name(start: usize, used: &mut HashSet<String>) -> String {
    let mut n = start.max(1);
    loop {
        let candidate = weavon::ast::join_text!("col_", n);
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

/// Normalizes header column names from a tabular dataset without allowing
/// generated `col_N` placeholders to collide with explicit named headers.
fn normalize_headers(raw_headers: &[String], path: &str) -> CliResult<Vec<String>> {
    if raw_headers.is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: data file '{path}' has an empty header row."
        ))
        .into());
    }
    let mut used: HashSet<String> = raw_headers
        .iter()
        .map(|raw| raw.trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if used.is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: data file '{path}' has no non-empty column headers."
        ))
        .into());
    }
    let mut headers = Vec::with_capacity(raw_headers.len());
    for (idx, raw) in raw_headers.iter().enumerate() {
        let name = raw.trim();
        if name.is_empty() {
            headers.push(next_fallback_col_name(idx + 1, &mut used));
        } else {
            headers.push(name.to_owned());
        }
    }
    Ok(headers)
}

/// Loads CSV or TSV records with incremental row and cell budgets.
fn load_delimited(
    bytes: &[u8],
    delimiter: u8,
    quote: Option<u8>,
    path: &str,
) -> CliResult<Vec<MergeRow>> {
    let text = decode_utf8_text(bytes, path)?;
    if text.trim().is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: data file '{path}' is empty."
        ))
        .into());
    }
    let options = weavon_tabular::CsvOptions {
        delimiter,
        quote,
        keep_space: false,
    };
    let mut headers: Option<(Vec<String>, HashSet<String>)> = None;
    let mut rows: Vec<MergeRow> = Vec::new();
    let mut total_cells: usize = 0;

    weavon_tabular::scan_records(text, options, MAX_FIELDS_PER_ROW, |fields| {
        if headers.is_none() {
            let raw: Vec<String> = fields.iter().map(|f| f.as_ref().to_owned()).collect();
            let normalized = normalize_headers(&raw, path)?;
            let header_set: HashSet<String> = normalized.iter().cloned().collect();
            headers = Some((normalized, header_set));
            return Ok(ControlFlow::Continue(()));
        }
        let Some((cols, header_set)) = headers.as_ref() else {
            return Ok(ControlFlow::Break(()));
        };
        if rows.len() >= MAX_MERGE_ROWS {
            return Err(crate::app_err_fmt(format_args!(
                "weavon merge: data file '{path}' exceeds the maximum of {MAX_MERGE_ROWS} rows."
            )));
        }
        let width = cols.len().max(fields.len());
        total_cells = total_cells.saturating_add(width);
        if total_cells > MAX_MERGE_CELLS {
            return Err(crate::app_err_fmt(format_args!(
                "weavon merge: data file '{path}' exceeds the maximum of {MAX_MERGE_CELLS} cells."
            )));
        }
        let mut row = MergeRow::new();
        for (idx, key) in cols.iter().enumerate() {
            let cell = fields.get(idx).map_or("", |c| c.as_ref());
            row.insert(key.clone(), cell_to_value(cell));
        }
        if fields.len() > cols.len() {
            let mut next_col = cols.len() + 1;
            for cell in fields.iter().skip(cols.len()) {
                let key = loop {
                    let candidate = weavon::ast::join_text!("col_", next_col);
                    next_col += 1;
                    if !header_set.contains(&candidate) && !row.contains_key(&candidate) {
                        break candidate;
                    }
                };
                row.insert(key, cell_to_value(cell.as_ref()));
            }
        }
        rows.push(row);
        Ok(ControlFlow::Continue(()))
    })
    .map_err(|err| {
        crate::parse_err_fmt(format_args!(
            "weavon merge: failed to parse '{path}': {err}"
        ))
    })?;

    Ok(rows)
}

/// Well-known wrapper keys inspected when a JSON or YAML root is a mapping.
const WRAPPER_KEYS: &[&str] = &["rows", "records", "items", "data"];

/// Loads records from a JSON array of objects or a wrapper JSON object.
fn load_json(bytes: &[u8], path: &str) -> CliResult<MergeDataset> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let tape = JsonTape::parse_with_max_values(bytes, MAX_JSON_VALUES).map_err(|err| {
        crate::parse_err_fmt(format_args!(
            "weavon merge: invalid JSON in '{path}': {err}"
        ))
    })?;
    let root = tape.root();
    let mut node_budget = MAX_MERGE_CELLS;

    match root.kind() {
        JsonKind::Array => {
            let mut rows = Vec::new();
            for (idx, item) in root.items().enumerate() {
                if rows.len() >= MAX_MERGE_ROWS {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon merge: data file '{path}' exceeds the maximum of {MAX_MERGE_ROWS} rows."
                    )).into());
                }
                rows.push(json_object_to_row(item, path, idx, &mut node_budget)?);
            }
            Ok(MergeDataset {
                rows,
                defaults: None,
            })
        }
        JsonKind::Object => {
            let wrapper_key = select_json_wrapper_key(root, path)?;
            let mut defaults = MergeRow::new();
            for (k, v) in root.entries() {
                if k != wrapper_key {
                    defaults.insert(k.to_owned(), json_to_value(v, path, 0, &mut node_budget)?);
                }
            }
            let Some(array) = root.lookup(wrapper_key) else {
                return Ok(MergeDataset::default());
            };
            let mut rows = Vec::new();
            for (idx, item) in array.items().enumerate() {
                if rows.len() >= MAX_MERGE_ROWS {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon merge: data file '{path}' exceeds the maximum of {MAX_MERGE_ROWS} rows."
                    )).into());
                }
                rows.push(json_object_to_row(item, path, idx, &mut node_budget)?);
            }
            Ok(MergeDataset {
                rows,
                defaults: (!defaults.is_empty()).then_some(defaults),
            })
        }
        _ => Err(crate::parse_err_fmt(format_args!(
            "weavon merge: '{path}' must be a JSON array of objects or an object containing a record array, found {}.",
            root.type_name()
        )).into()),
    }
}

fn select_json_wrapper_key<'t>(root: JsonValue<'t>, path: &str) -> CliResult<&'t str> {
    for &key in WRAPPER_KEYS {
        if let Some(val) = root.lookup(key) {
            if val.is_array() {
                return Ok(key);
            }
            return Err(crate::parse_err_fmt(format_args!(
                "weavon merge: '{path}': field '{key}' must be an array of objects, found {}.",
                val.type_name()
            ))
            .into());
        }
    }
    let mut array_keys = Vec::new();
    for (k, v) in root.entries() {
        if v.is_array() {
            array_keys.push(k);
        }
    }
    if array_keys.len() == 1 {
        return Ok(array_keys.copy_at(0));
    }
    Err(crate::parse_err_fmt(format_args!(
        "weavon merge: '{path}': expected a JSON array of objects or a top-level object with a 'rows' / 'records' array."
    )).into())
}

fn json_object_to_row(
    val: JsonValue<'_>,
    path: &str,
    row_index: usize,
    budget: &mut usize,
) -> CliResult<MergeRow> {
    if !val.is_object() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: '{path}': row {} must be a JSON object, found {}.",
            row_index + 1,
            val.type_name()
        ))
        .into());
    }
    let mut row = MergeRow::new();
    for (k, v) in val.entries() {
        row.insert(k.to_owned(), json_to_value(v, path, 1, budget)?);
    }
    Ok(row)
}

fn json_to_value(
    val: JsonValue<'_>,
    path: &str,
    depth: usize,
    budget: &mut usize,
) -> CliResult<MergeValue> {
    if depth > MAX_VALUE_DEPTH {
        return Err(crate::app_err_fmt(format_args!(
            "weavon merge: '{path}' exceeds maximum nesting depth of {MAX_VALUE_DEPTH}."
        ))
        .into());
    }
    *budget = budget.checked_sub(1).ok_or_else(|| {
        crate::app_err_fmt(format_args!(
            "weavon merge: '{path}' exceeds the maximum of {MAX_MERGE_CELLS} data values."
        ))
    })?;
    Ok(match val.kind() {
        JsonKind::Null => MergeValue::Null,
        JsonKind::Bool(b) => MergeValue::Bool(b),
        JsonKind::Number(n) => MergeValue::Number(n.to_owned()),
        JsonKind::String(s) => MergeValue::String(s.to_owned()),
        JsonKind::Array => {
            let mut items = Vec::with_capacity(val.len());
            for item in val.items() {
                items.push(json_to_value(item, path, depth + 1, budget)?);
            }
            MergeValue::List(items)
        }
        JsonKind::Object => {
            let mut map = MergeMap::new();
            for (k, v) in val.entries() {
                map.insert(k.to_owned(), json_to_value(v, path, depth + 1, budget)?);
            }
            MergeValue::Map(map)
        }
    })
}

/// Loads records from a YAML sequence of mappings or wrapper mapping.
fn load_yaml(bytes: &[u8], path: &str) -> CliResult<MergeDataset> {
    let text = decode_utf8_text(bytes, path)?;
    if text.trim().is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: data file '{path}' is empty."
        ))
        .into());
    }
    let limits = YamlLimits {
        max_depth: MAX_VALUE_DEPTH,
        alias_budget: 100_000,
    };
    let root = weavon_yaml::parse(text, limits).map_err(|err| {
        Error::Parse(
            err.report(Entrance::MetadataFile { name: path })
                .into_text(),
        )
    })?;
    let mut node_budget = MAX_MERGE_CELLS;

    match root.resolve() {
        YamlValue::Sequence(items) => {
            let mut rows = Vec::with_capacity(items.len().min(MAX_MERGE_ROWS));
            for (idx, item) in items.iter().enumerate() {
                if rows.len() >= MAX_MERGE_ROWS {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon merge: data file '{path}' exceeds the maximum of {MAX_MERGE_ROWS} rows."
                    )).into());
                }
                rows.push(yaml_mapping_to_row(item, path, idx, &mut node_budget)?);
            }
            Ok(MergeDataset {
                rows,
                defaults: None,
            })
        }
        YamlValue::Mapping(entries) => {
            let (wrapper_key, items) = select_yaml_wrapper_sequence(entries, path)?;
            let mut defaults = MergeRow::new();
            for (k, v) in entries {
                let key = yaml_key_name(k);
                if key != wrapper_key {
                    defaults.insert(key, yaml_to_value(v, path, 0, &mut node_budget)?);
                }
            }
            let mut rows = Vec::with_capacity(items.len().min(MAX_MERGE_ROWS));
            for (idx, item) in items.iter().enumerate() {
                if rows.len() >= MAX_MERGE_ROWS {
                    return Err(crate::app_err_fmt(format_args!(
                        "weavon merge: data file '{path}' exceeds the maximum of {MAX_MERGE_ROWS} rows."
                    )).into());
                }
                rows.push(yaml_mapping_to_row(item, path, idx, &mut node_budget)?);
            }
            Ok(MergeDataset {
                rows,
                defaults: (!defaults.is_empty()).then_some(defaults),
            })
        }
        _ => Err(crate::parse_err_fmt(format_args!(
            "weavon merge: '{path}' must be a YAML sequence of mappings or a mapping containing a record sequence."
        )).into()),
    }
}

fn yaml_key_name(node: &YamlNode) -> String {
    node.as_str()
        .map(str::to_owned)
        .or_else(|| node.text_form())
        .unwrap_or_default()
}

fn select_yaml_wrapper_sequence<'a>(
    entries: &'a [(YamlNode, YamlNode)],
    path: &str,
) -> CliResult<(String, &'a [YamlNode])> {
    for &wanted in WRAPPER_KEYS {
        for (k, v) in entries {
            let key = yaml_key_name(k);
            if key == wanted {
                return match v.resolve() {
                    YamlValue::Sequence(items) => Ok((key, items)),
                    _ => Err(crate::parse_err_fmt(format_args!(
                        "weavon merge: '{path}': field '{wanted}' must be a YAML sequence of mappings."
                    )).into()),
                };
            }
        }
    }
    let mut seqs: Vec<(String, &[YamlNode])> = Vec::new();
    for (k, v) in entries {
        if let YamlValue::Sequence(items) = v.resolve() {
            seqs.push((yaml_key_name(k), items));
        }
    }
    if seqs.len() == 1
        && let Some(only) = seqs.pop()
    {
        return Ok(only);
    }
    Err(crate::parse_err_fmt(format_args!(
        "weavon merge: '{path}': expected a YAML sequence of mappings or a mapping with a 'rows' / 'records' sequence."
    )).into())
}

fn yaml_mapping_to_row(
    node: &YamlNode,
    path: &str,
    row_index: usize,
    budget: &mut usize,
) -> CliResult<MergeRow> {
    let YamlValue::Mapping(entries) = node.resolve() else {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: '{path}': row {} must be a YAML mapping.",
            row_index + 1
        ))
        .into());
    };
    let mut row = MergeRow::new();
    for (k, v) in entries {
        row.insert(yaml_key_name(k), yaml_to_value(v, path, 1, budget)?);
    }
    Ok(row)
}

fn yaml_to_value(
    node: &YamlNode,
    path: &str,
    depth: usize,
    budget: &mut usize,
) -> CliResult<MergeValue> {
    if depth > MAX_VALUE_DEPTH {
        return Err(crate::app_err_fmt(format_args!(
            "weavon merge: '{path}' exceeds maximum nesting depth of {MAX_VALUE_DEPTH}."
        ))
        .into());
    }
    *budget = budget.checked_sub(1).ok_or_else(|| {
        crate::app_err_fmt(format_args!(
            "weavon merge: '{path}' exceeds the maximum of {MAX_MERGE_CELLS} data values."
        ))
    })?;
    let preserve = ResolveOptions {
        preserve_scalar_lexemes: true,
    };
    let resolved = node.value_with(preserve).unwrap_or_else(|_| node.resolve());
    Ok(match resolved {
        YamlValue::Null => MergeValue::Null,
        YamlValue::Bool(b) => MergeValue::Bool(b),
        YamlValue::Integer(i) => MergeValue::Number(i.to_string()),
        YamlValue::Float(text) => MergeValue::Number(text),
        YamlValue::String(s) => MergeValue::String(s.to_owned()),
        YamlValue::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(yaml_to_value(item, path, depth + 1, budget)?);
            }
            MergeValue::List(out)
        }
        YamlValue::Mapping(entries) => {
            let mut map = MergeMap::new();
            for (k, v) in entries {
                map.insert(yaml_key_name(k), yaml_to_value(v, path, depth + 1, budget)?);
            }
            MergeValue::Map(map)
        }
    })
}

/// Loads records from an `.xlsx` worksheet using `weavon-office`.
fn load_xlsx(
    bytes: &[u8],
    path: &str,
    sheet: Option<&str>,
    range: Option<&str>,
    context: &mut Context,
) -> CliResult<Vec<MergeRow>> {
    load_xlsx_with_max_rows(bytes, path, sheet, range, MAX_MERGE_ROWS, context)
}

fn sheet_value_to_header(cell: &SheetValue) -> String {
    match cell {
        SheetValue::Empty => String::new(),
        SheetValue::Bool(true) => "true".to_owned(),
        SheetValue::Bool(false) => "false".to_owned(),
        SheetValue::Number(s) | SheetValue::String(s) => s.clone(),
    }
}

fn sheet_value_to_merge(cell: &SheetValue) -> MergeValue {
    match cell {
        SheetValue::Empty => MergeValue::String(String::new()),
        SheetValue::Bool(b) => MergeValue::Bool(*b),
        SheetValue::Number(n) => MergeValue::Number(n.clone()),
        SheetValue::String(s) => cell_to_value(s),
    }
}

fn load_xlsx_with_max_rows(
    bytes: &[u8],
    path: &str,
    sheet: Option<&str>,
    range: Option<&str>,
    max_rows: usize,
    context: &mut Context,
) -> CliResult<Vec<MergeRow>> {
    let parsed_range = match range {
        Some(raw) => Some(parse_a1_range(raw).ok_or_else(|| {
            crate::opt_err_fmt(format_args!(
                    "weavon merge: invalid Excel range '{raw}'. Use A1 notation such as 'A1:D20' or 'B2'."
                ))
        })?),
        None => None,
    };

    let prev_cells = context.limits.max_table_cells;
    context.limits.max_table_cells = context.limits.max_table_cells.min(MAX_MERGE_CELLS);
    // Allow 1 header row + max_rows data rows; any non-empty row beyond that
    // sets `table.truncated = true` instead of silently dropping records.
    let extracted = weavon_office::extract_sheet_values(
        bytes,
        sheet,
        parsed_range,
        Some(max_rows.saturating_add(1)),
        Some(MAX_FIELDS_PER_ROW),
        context,
    );
    context.limits.max_table_cells = prev_cells;

    let table = extracted.map_err(|err| {
        crate::parse_err_fmt(format_args!("weavon merge: failed to read '{path}': {err}"))
    })?;
    if table.truncated {
        return Err(crate::app_err_fmt(format_args!(
            "weavon merge: data file '{path}' exceeds the maximum of {max_rows} rows."
        ))
        .into());
    }
    let Some((header_row, data_rows)) = table.rows.split_first() else {
        return Ok(Vec::new());
    };
    if data_rows.len() > max_rows {
        return Err(crate::app_err_fmt(format_args!(
            "weavon merge: data file '{path}' exceeds the maximum of {max_rows} rows."
        ))
        .into());
    }
    let raw_headers: Vec<String> = header_row.iter().map(sheet_value_to_header).collect();
    let headers = normalize_headers(&raw_headers, path)?;

    let mut rows = Vec::with_capacity(data_rows.len());
    for sheet_row in data_rows {
        let mut row = MergeRow::new();
        for (idx, key) in headers.iter().enumerate() {
            let value = sheet_row
                .get(idx)
                .map_or_else(|| MergeValue::String(String::new()), sheet_value_to_merge);
            row.insert(key.clone(), value);
        }
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xffff_ffffu32;
            for &byte in data {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xedb8_8320 & mask);
                }
            }
            !crc
        }

        let mut out = Vec::new();
        let mut central = Vec::new();
        for &(name, data) in entries {
            let offset = u32::try_from(out.len()).unwrap_or(0);
            let crc = crc32(data);
            let len = u32::try_from(data.len()).unwrap_or(0);
            let name_bytes = name.as_bytes();
            let name_len = u16::try_from(name_bytes.len()).unwrap_or(0);

            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&name_len.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }

        let cd_offset = u32::try_from(out.len()).unwrap_or(0);
        let cd_size = u32::try_from(central.len()).unwrap_or(0);
        let count = u16::try_from(entries.len()).unwrap_or(0);
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn synthetic_xlsx(sheet_xml: &str) -> Vec<u8> {
        let content_types = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;
        let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
        let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
        let wb_rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;
        build_stored_zip(&[
            ("[Content_Types].xml", content_types.as_bytes()),
            ("_rels/.rels", root_rels.as_bytes()),
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet_xml.as_bytes()),
        ])
    }

    #[test]
    fn parses_csv_and_tsv_with_bom_and_booleans() {
        let mut ctx = Context::pure();
        let csv = b"\xEF\xBB\xBFid,name,vip\r\n1,\"Alice, Jr.\",true\r\n2,Bob,false\r\n";
        let dataset = load_dataset(csv, "people.csv", &DataLoadOptions::default(), &mut ctx)
            .unwrap_or_default();
        assert_eq!(dataset.rows.len(), 2);
        assert_eq!(
            dataset.rows[0].get("name"),
            Some(&MergeValue::String("Alice, Jr.".into()))
        );
        assert_eq!(dataset.rows[0].get("vip"), Some(&MergeValue::Bool(true)));
        assert_eq!(dataset.rows[1].get("vip"), Some(&MergeValue::Bool(false)));

        let tsv = b"id\tname\n10\tCarol\n";
        let dataset = load_dataset(tsv, "people.tsv", &DataLoadOptions::default(), &mut ctx)
            .unwrap_or_default();
        assert_eq!(dataset.rows.len(), 1);
        assert_eq!(
            dataset.rows[0].get("name"),
            Some(&MergeValue::String("Carol".into()))
        );
    }

    #[test]
    fn csv_fallback_col_names_do_not_overwrite_named_headers() {
        let mut ctx = Context::pure();
        // Named header `col_3` must NOT be overwritten by a 3rd extra unnamed cell;
        // unnamed header at position 2 must also skip existing `col_2`.
        let csv = b"col_3,name\nkeep-me,Alice,extra1,extra2\n";
        let dataset = load_dataset(csv, "extra.csv", &DataLoadOptions::default(), &mut ctx)
            .unwrap_or_default();
        assert_eq!(dataset.rows.len(), 1);
        assert_eq!(
            dataset.rows[0].get("col_3"),
            Some(&MergeValue::String("keep-me".into()))
        );
        assert_eq!(
            dataset.rows[0].get("col_4"),
            Some(&MergeValue::String("extra1".into()))
        );
        assert_eq!(
            dataset.rows[0].get("col_5"),
            Some(&MergeValue::String("extra2".into()))
        );

        let csv_blank_hdr = b"col_2,,name\nexplicit,blank-col,Bob\n";
        let dataset = load_dataset(
            csv_blank_hdr,
            "blank_hdr.csv",
            &DataLoadOptions::default(),
            &mut ctx,
        )
        .unwrap_or_default();
        assert_eq!(
            dataset.rows[0].get("col_2"),
            Some(&MergeValue::String("explicit".into()))
        );
        assert_eq!(
            dataset.rows[0].get("col_3"),
            Some(&MergeValue::String("blank-col".into()))
        );
    }

    #[test]
    fn parses_json_and_yaml_wrapper_defaults_without_cloning_into_rows() {
        let mut ctx = Context::pure();
        let raw = br#"{"company":"Acme","rows":[{"id":1,"customer":{"name":"Ada"}},{"id":2,"company":"Beta","customer":{"name":"Linus"}}]}"#;
        let dataset = load_dataset(raw, "orders.json", &DataLoadOptions::default(), &mut ctx)
            .unwrap_or_default();
        assert_eq!(dataset.rows.len(), 2);
        // Defaults are stored once on the dataset, NOT duplicated into row 0.
        assert!(!dataset.rows[0].contains_key("company"));
        assert_eq!(
            dataset.defaults.as_ref().and_then(|d| d.get("company")),
            Some(&MergeValue::String("Acme".into()))
        );
        assert_eq!(
            lookup_field(&dataset.rows[0], dataset.defaults.as_ref(), "company"),
            Some(&MergeValue::String("Acme".into()))
        );
        assert_eq!(
            lookup_field(&dataset.rows[1], dataset.defaults.as_ref(), "company"),
            Some(&MergeValue::String("Beta".into()))
        );
        assert_eq!(
            dataset.rows[0].get("customer").and_then(|v| v.get("name")),
            Some(&MergeValue::String("Ada".into()))
        );

        let yaml_raw = b"company: Acme\nrows:\n  - id: 1\n  - id: 2\n    company: Beta\n";
        let yaml_ds = load_dataset(
            yaml_raw,
            "orders.yaml",
            &DataLoadOptions::default(),
            &mut ctx,
        )
        .unwrap_or_default();
        assert!(!yaml_ds.rows[0].contains_key("company"));
        assert_eq!(
            lookup_field(&yaml_ds.rows[0], yaml_ds.defaults.as_ref(), "company"),
            Some(&MergeValue::String("Acme".into()))
        );
        assert_eq!(
            lookup_field(&yaml_ds.rows[1], yaml_ds.defaults.as_ref(), "company"),
            Some(&MergeValue::String("Beta".into()))
        );
    }

    #[test]
    fn parses_yaml_sequence_and_preserves_lexemes() {
        let mut ctx = Context::pure();
        let raw = b"- id: 001\n  version: 3.10\n  vip: true\n- id: 002\n  vip: false\n";
        let dataset = load_dataset(raw, "records.yaml", &DataLoadOptions::default(), &mut ctx)
            .unwrap_or_default();
        assert_eq!(dataset.rows.len(), 2);
        assert_eq!(
            dataset.rows[0].get("id"),
            Some(&MergeValue::String("001".into()))
        );
        assert_eq!(
            dataset.rows[0].get("version"),
            Some(&MergeValue::String("3.10".into()))
        );
        assert_eq!(dataset.rows[0].get("vip"), Some(&MergeValue::Bool(true)));
        assert_eq!(dataset.rows[1].get("vip"), Some(&MergeValue::Bool(false)));
    }

    #[test]
    fn xlsx_maps_booleans_and_rejects_silent_row_truncation() {
        let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>name</t></is></c>
      <c r="B1" t="inlineStr"><is><t>active</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Alice</t></is></c>
      <c r="B2" t="b"><v>1</v></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>Bob</t></is></c>
      <c r="B3" t="b"><v>0</v></c>
    </row>
    <row r="5">
      <c r="A5" t="inlineStr"><is><t>Carol</t></is></c>
      <c r="B5" t="b"><v>0</v></c>
    </row>
  </sheetData>
</worksheet>"#;
        let bytes = synthetic_xlsx(sheet);
        let mut ctx = Context::pure();

        let dataset = load_dataset(&bytes, "bools.xlsx", &DataLoadOptions::default(), &mut ctx)
            .unwrap_or_default();
        assert_eq!(dataset.rows[0].get("active"), Some(&MergeValue::Bool(true)));
        assert_eq!(
            dataset.rows[1].get("active"),
            Some(&MergeValue::Bool(false))
        );
        assert!(
            !dataset.rows[1]
                .get("active")
                .is_some_and(MergeValue::is_truthy)
        );

        // Row 4 is blank and row 5 has data: capping at max_rows=3 (header + 3 rows = row 4)
        // must fail cleanly instead of silently dropping row 5!
        let err = load_xlsx_with_max_rows(&bytes, "bools.xlsx", None, None, 3, &mut ctx);
        assert!(err.is_err());
        if let Err(e) = err {
            assert!(e.to_string().contains("exceeds the maximum"), "{e}");
        }
    }

    #[test]
    fn rejects_empty_and_malformed_datasets() {
        let mut ctx = Context::pure();
        assert!(load_dataset(b"", "empty.csv", &DataLoadOptions::default(), &mut ctx).is_err());
        assert!(
            load_dataset(
                b"id,name\n",
                "header_only.csv",
                &DataLoadOptions::default(),
                &mut ctx
            )
            .is_err()
        );
        assert!(load_dataset(b"[]", "empty.json", &DataLoadOptions::default(), &mut ctx).is_err());
        assert!(
            load_dataset(b"[1, 2]", "bad.json", &DataLoadOptions::default(), &mut ctx).is_err()
        );
        assert!(
            load_dataset(
                b"{not valid",
                "bad.json",
                &DataLoadOptions::default(),
                &mut ctx
            )
            .is_err()
        );
        assert!(parse_a1_range("A1:D20") == Some((1, 1, 20, 4)));
        assert!(parse_a1_range("B2") == Some((2, 2, 2, 2)));
        assert!(parse_a1_range("D5:A1").is_none());
        assert!(parse_a1_range("0A:B2").is_none());
    }
}
