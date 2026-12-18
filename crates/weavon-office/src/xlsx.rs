use std::collections::HashMap;

use crate::CrateResult as Result;
use weavon_archive::opc::Relationship;
use weavon_archive::xml::XmlElement;
use weavon_ast::{
    Attr, Block, Cell, Inline, Pandoc, Row, SortCold as _, Target, json::show_double,
};
use weavon_core::{BinaryReader, Context, ReaderOptions};

use crate::package::{Package, internal_target, rel_attr, rel_index, rel_kind, table};

mod format;
mod rich_text;
mod worksheet;

use format::{Font, NumFmtKind, font_styles, format_excel_date_time, format_excel_general};
use worksheet::{
    extract_sheet_rows_inner, extract_sheet_values_inner, finalize_occupied, lookup_shared_string,
    parse_excel_bool,
};

pub(crate) struct XlsxReader;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tables {
    Dense,
    Skip,
}

/// A typed cell value extracted from an `.xlsx` worksheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SheetValue {
    /// Blank or missing cell.
    Empty,
    /// Excel boolean cell (`t="b"`).
    Bool(bool),
    /// Numeric cell lexeme (`t="n"` or default numeric cell).
    Number(String),
    /// Text cell (`t="s"`, `t="inlineStr"`, `t="str"`, `t="e"`, or non-numeric fallback).
    String(String),
}

/// Extracted typed rows from a single `.xlsx` worksheet window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetTable {
    /// Materialized rows within the requested range and `max_rows` limit.
    pub rows: Vec<Vec<SheetValue>>,
    /// `true` when at least one non-empty cell in the requested sheet/range was
    /// omitted because it fell beyond `max_rows`.
    pub truncated: bool,
}

/// Extracts rows from a single `.xlsx` worksheet using exact 1-based worksheet
/// coordinates, parsing only cells within `range` and `max_rows`, resolving
/// column selection before allocating body rows, and enforcing
/// `context.limits.max_table_cells`.
///
/// - `sheet`: sheet name or 1-based sheet index; `None` selects the first sheet.
/// - `range`: optional inclusive 1-based `(start_row, start_col, end_row, end_col)`.
/// - `max_rows`: optional maximum number of rows to materialize.
/// - `select_columns`: called once with the decoded cells of the first row in the
///   selected window; returns the 0-based column offsets to materialize.
///
/// # Errors
///
/// Returns an error for invalid XLSX archives, unknown sheet names/indices,
/// or tables exceeding `max_table_cells` or XML/text limits.
pub fn extract_sheet_rows<F>(
    bytes: &[u8],
    sheet: Option<&str>,
    range: Option<(usize, usize, usize, usize)>,
    max_rows: Option<usize>,
    context: &mut Context,
    select_columns: F,
) -> weavon_core::Result<Vec<Row>>
where
    F: FnOnce(&[Cell]) -> weavon_core::Result<Vec<usize>>,
{
    extract_sheet_rows_inner(bytes, sheet, range, max_rows, context, select_columns)
        .map_err(Into::into)
}

/// Extracts typed cell values from a single `.xlsx` worksheet window while
/// preserving Excel boolean cells (`t="b"`) and reporting whether non-empty
/// rows in the requested sheet/range were truncated by `max_rows`.
///
/// # Errors
///
/// Returns an error for invalid XLSX archives, unknown sheet names/indices,
/// or tables exceeding `max_columns`, `max_table_cells`, or XML/text limits.
pub fn extract_sheet_values(
    bytes: &[u8],
    sheet: Option<&str>,
    range: Option<(usize, usize, usize, usize)>,
    max_rows: Option<usize>,
    max_columns: Option<usize>,
    context: &mut Context,
) -> weavon_core::Result<SheetTable> {
    extract_sheet_values_inner(bytes, sheet, range, max_rows, max_columns, context)
        .map_err(Into::into)
}

impl BinaryReader for XlsxReader {
    fn read(
        &self,
        bytes: &[u8],
        _options: &ReaderOptions,
        context: &mut Context,
    ) -> weavon_core::Result<Pandoc> {
        read_xlsx_inner(bytes, context, Tables::Dense).map_err(Into::into)
    }
}

pub(crate) fn read_without_tables(bytes: &[u8], context: &mut Context) -> weavon_core::Result<()> {
    read_xlsx_inner(bytes, context, Tables::Skip)
        .map(drop)
        .map_err(Into::into)
}

fn read_xlsx_inner(bytes: &[u8], context: &mut Context, tables: Tables) -> Result<Pandoc> {
    let mut package = Package::open(bytes, context, "XLSX")?;
    let root = package.relationships("")?;
    let workbook = match root.iter().find(|rel| rel_kind(rel, "officeDocument")) {
        Some(rel) => target(&package, "", rel)?,
        None => "xl/workbook.xml".into(),
    };
    let doc = package.xml(&workbook)?;
    let ns = doc.root.name.ns.as_deref().unwrap_or_default();
    let date1904 = doc
        .root
        .child(ns, "workbookPr")
        .and_then(|pr| pr.attr_unqualified("date1904"))
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let rels = package.relationships(&workbook)?;
    let mut strings = Vec::new();
    let mut styles = Vec::new();
    for rel in &rels {
        if rel_kind(rel, "sharedStrings") {
            let path = target(&package, &workbook, rel)?;
            let xml = package.xml(&path)?;
            strings = xml
                .root
                .children_ns(ns, "si")
                .map(|element| {
                    SharedText::from_item(element, ns, context.compat_mode().is_native())
                })
                .collect();
        } else if rel_kind(rel, "styles") {
            let path = target(&package, &workbook, rel)?;
            styles = font_styles(&package.xml(&path)?.root, ns);
        }
    }
    let rels = rel_index(rels);
    let mut remaining_cells = context.limits.max_table_cells;
    let mut remaining_text = context
        .limits
        .max_input_size
        .min(package.xml_budget.limits.max_dom_bytes as u64)
        .min((bytes.len() as u64).saturating_mul(256));
    let mut blocks = Vec::new();
    for (index, sheet) in doc
        .root
        .child(ns, "sheets")
        .into_iter()
        .flat_map(|sheets| sheets.children_ns(ns, "sheet"))
        .enumerate()
    {
        let rel = rel_attr(sheet, "id")
            .and_then(|id| rels.get(id))
            .ok_or_else(|| package.error("Missing sheet relationship"))?;
        let path = target(&package, &workbook, rel)?;
        let xml = package.xml(&path)?;
        blocks.push(Block::header(
            2,
            Attr::new(
                weavon_data::prefix_u64("sheet-", (index + 1) as u64),
                vec![],
                vec![],
            ),
            text_inlines(sheet.attr_unqualified("name").unwrap_or_default()),
        ));
        if tables == Tables::Dense
            && let Some(data) = xml.root.child(ns, "sheetData")
        {
            let mut links = HashMap::new();
            let sheet_rels;
            if context.compat_mode().is_native()
                && let Some(hyperlinks) = xml.root.child(ns, "hyperlinks")
            {
                sheet_rels = rel_index(package.relationships(&path)?);
                for link in hyperlinks.children_ns(ns, "hyperlink") {
                    let position = link.attr_unqualified("ref").and_then(coordinate);
                    let relationship = rel_attr(link, "id").and_then(|id| sheet_rels.get(id));
                    if let (Some(position), Some(rel)) = (position, relationship)
                        && rel.external
                        && rel_kind(rel, "hyperlink")
                        && link.attr_unqualified("location").is_none_or(str::is_empty)
                        && rel.target.split_once("://").is_some_and(|(scheme, rest)| {
                            !rest.is_empty()
                                && (scheme.eq_ignore_ascii_case("https")
                                    || scheme.eq_ignore_ascii_case("http"))
                        })
                    {
                        let title = link.attr_unqualified("tooltip").unwrap_or_default();
                        links.insert(position, (rel.target.as_str(), title));
                    }
                }
            }
            if let Some(table) = sheet_table(
                &package,
                &xml.root,
                data,
                ns,
                &strings,
                &styles,
                &links,
                date1904,
                context.compat_mode().is_native(),
                &mut remaining_cells,
                &mut remaining_text,
            )? {
                blocks.push(table);
            }
        }
    }
    Ok(Pandoc {
        blocks,
        ..Pandoc::default()
    })
}

/// Resolves the target of `rel` from the part `owner`.
///
/// Writers such as `openpyxl` (used by `pandas`) write absolute targets like
/// `/xl/worksheets/sheet1.xml`. The function resolves them from the package
/// root.
fn target(package: &Package<'_>, owner: &str, rel: &Relationship) -> Result<String> {
    (internal_target(owner, rel)
        .ok_or_else(|| package.error(format_args!("Invalid target: {}", rel.target))))
    .map_err(Into::into)
}

/// Returns the text of a string item: `si` in the shared strings, or `is` in
/// an inline string cell.
///
/// The function joins the `t` of each rich-text run `r` with no separator, so
/// that `Hel` and `lo` give `Hello`, and ignores the phonetic runs `rPh`.
fn shared_text(element: &XmlElement, ns: &str) -> String {
    if let Some(text) = element.child(ns, "t") {
        return (text.text()).into_string();
    }
    element
        .children_ns(ns, "r")
        .filter_map(|run| run.child(ns, "t"))
        .map(XmlElement::text)
        .collect()
}

type CellPos = (usize, usize);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct MergeRect {
    row_start: usize,
    col_start: usize,
    row_end: usize,
    col_end: usize,
    has_anchor_at_start: bool,
}

struct ClippedMerges {
    spans: Vec<(CellPos, (usize, usize))>,
    rects: Vec<MergeRect>,
}

fn parse_clipped_merges(
    root: &XmlElement,
    ns: &str,
    first_row: usize,
    last_row: usize,
    first_col: usize,
    last_col: usize,
) -> ClippedMerges {
    let mut spans: Vec<(CellPos, (usize, usize))> = Vec::new();
    let mut rects = Vec::new();
    if let Some(mc) = root.child(ns, "mergeCells") {
        for merge in mc.children_ns(ns, "mergeCell") {
            let Some(range) = merge.attr_unqualified("ref") else {
                continue;
            };
            let Some((start, end)) = range.split_once(':') else {
                continue;
            };
            let (Some((r1, c1)), Some((r2, c2))) = (coordinate(start), coordinate(end)) else {
                continue;
            };
            if r2 < r1 || c2 < c1 {
                continue;
            }
            if r2 < first_row || r1 > last_row || c2 < first_col || c1 > last_col {
                continue;
            }
            let row_start = r1.max(first_row);
            let row_end = r2.min(last_row);
            let col_start = c1.max(first_col);
            let col_end = c2.min(last_col);
            let has_anchor_at_start = r1 == row_start && c1 == col_start;
            if has_anchor_at_start {
                let val = (row_end - row_start + 1, col_end - col_start + 1);
                if let Some((_, slot)) = spans.iter_mut().find(|(k, _)| *k == (r1, c1)) {
                    *slot = val;
                } else {
                    spans.push(((r1, c1), val));
                }
            }
            if !has_anchor_at_start || row_start < row_end || col_start < col_end {
                rects.push(MergeRect {
                    row_start,
                    col_start,
                    row_end,
                    col_end,
                    has_anchor_at_start,
                });
            }
        }
    }
    spans.sort_cold_by_key(|&(pos, _)| pos);
    rects.sort_cold();
    rects.dedup();
    ClippedMerges { spans, rects }
}

fn index(element: &XmlElement, name: &str) -> Option<usize> {
    weavon_data::parse_usize(element.attr_unqualified(name)?)
}

fn coordinate(value: &str) -> Option<(usize, usize)> {
    let split = value.bytes().position(|byte| !byte.is_ascii_alphabetic())?;
    let (column, row) = value.split_at(split);
    if column.is_empty() || row.is_empty() || !row.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let col = column.bytes().try_fold(0usize, |total, byte| {
        total
            .checked_mul(26)?
            .checked_add(usize::from(byte.to_ascii_uppercase() - b'A' + 1))
    })?;
    let row = row.parse().ok()?;
    (row > 0).then_some((row, col))
}

#[allow(
    clippy::too_many_arguments,
    reason = "a sheet needs the package, the sheet XML, the shared strings and styles, the date base and the two input limits"
)]
fn sheet_table(
    package: &Package<'_>,
    root: &XmlElement,
    data: &XmlElement,
    ns: &str,
    strings: &[SharedText],
    styles: &[Font],
    links: &HashMap<(usize, usize), (&str, &str)>,
    date1904: bool,
    native: bool,
    remaining_cells: &mut usize,
    remaining_text: &mut u64,
) -> Result<Option<Block>> {
    let mut raw_occupied = Vec::new();
    let (mut first_row, mut first_col, mut last_row, mut last_col) = (usize::MAX, usize::MAX, 0, 0);
    for row in data.children_ns(ns, "row") {
        for cell in row.children_ns(ns, "c") {
            let Some((r, c)) = cell.attr_unqualified("r").and_then(coordinate) else {
                continue;
            };
            first_row = first_row.min(r);
            first_col = first_col.min(c);
            last_row = last_row.max(r);
            last_col = last_col.max(c);
            let seq = raw_occupied.len();
            raw_occupied.push(((r, c), seq, cell));
        }
    }
    let occupied = finalize_occupied(raw_occupied);
    if occupied.is_empty() {
        return Ok(None);
    }
    let width = last_col
        .checked_sub(first_col)
        .and_then(|span| span.checked_add(1))
        .ok_or_else(|| package.error("Table exceeds the cell limit"))?;
    let height = last_row
        .checked_sub(first_row)
        .and_then(|span| span.checked_add(1))
        .ok_or_else(|| package.error("Table exceeds the cell limit"))?;
    let padding = height
        .checked_mul(width)
        .and_then(|area| area.checked_sub(occupied.len()))
        .ok_or_else(|| package.error("Table exceeds the cell limit"))?;
    *remaining_cells = remaining_cells
        .checked_sub(padding)
        .ok_or_else(|| package.error("Table exceeds the cell limit"))?;
    let mut last_nonempty = first_row;
    let mut contents: Vec<((usize, usize), Vec<Inline>)> = Vec::new();
    for ((row, col), cell) in occupied {
        let value = cell
            .child(ns, "v")
            .map(XmlElement::text)
            .unwrap_or_default();
        let style = index(cell, "s").and_then(|id| styles.get(id)).copied();
        let num_fmt = style.map_or(NumFmtKind::General, |s| s.num_fmt);
        let mut inlines = match cell.attr_unqualified("t") {
            Some("inlineStr") => inline_string(package, cell, ns, remaining_text, native)?,
            Some("b") => bool_inlines(&value),
            None | Some("n") => {
                if let Some(number) = read_double(&value) {
                    if let Some(dt) = format_excel_date_time(number, num_fmt, date1904, native) {
                        text_inlines(&dt)
                    } else {
                        vec![Inline::Str(weavon_core::shared::text_owned(
                            format_excel_general(number),
                        ))]
                    }
                } else {
                    text_inlines(&value)
                }
            }
            _ => read_value(package, cell, &value, strings, remaining_text, true)?,
        };
        let has_text = inlines.iter().any(|inline| match inline {
            Inline::Str(_) => true,
            Inline::Strikeout(items) => items.iter().any(|item| matches!(item, Inline::Str(_))),
            _ => false,
        });
        if has_text {
            last_nonempty = last_nonempty.max(row);
        }
        if let Some(style) = style {
            if style.bold {
                inlines = vec![Inline::Strong(inlines)];
            }
            if style.italic {
                inlines = vec![Inline::Emph(inlines)];
            }
        }
        if !inlines.is_empty() {
            if has_text && let Some(&(url, title)) = links.get(&(row, col)) {
                *remaining_text = remaining_text
                    .checked_sub(url.len().saturating_add(title.len()) as u64)
                    .ok_or_else(|| package.error("Cell link exceeds the output limit"))?;
                inlines = vec![Inline::link(
                    Attr::default(),
                    inlines,
                    Target::new(url, title),
                )];
            }
            contents.push(((row, col), inlines));
        }
    }
    let merges = parse_clipped_merges(root, ns, first_row, last_nonempty, first_col, last_col);
    let mut active: Vec<MergeRect> = Vec::new();
    let mut next_rect = 0usize;
    let mut raw_intervals: Vec<(usize, usize)> = Vec::new();
    let mut covered: Vec<(usize, usize)> = Vec::new();
    let mut rows = Vec::with_capacity(last_nonempty - first_row + 1);
    for row in first_row..=last_nonempty {
        active.retain(|rect| rect.row_end >= row);
        while next_rect < merges.rects.len() && merges.rects[next_rect].row_start <= row {
            let rect = merges.rects[next_rect];
            next_rect += 1;
            if rect.row_end >= row {
                active.push(rect);
            }
        }
        raw_intervals.clear();
        for rect in &active {
            if row == rect.row_start && rect.has_anchor_at_start {
                if rect.col_start < rect.col_end {
                    raw_intervals.push((rect.col_start + 1, rect.col_end));
                }
            } else {
                raw_intervals.push((rect.col_start, rect.col_end));
            }
        }
        raw_intervals.sort_cold();
        covered.clear();
        for &(start, end) in &raw_intervals {
            if let Some(last) = covered.last_mut()
                && start <= last.1.saturating_add(1)
            {
                last.1 = last.1.max(end);
            } else {
                covered.push((start, end));
            }
        }
        let mut cells = Vec::new();
        let mut iv_idx = 0usize;
        let mut col = first_col;
        while col <= last_col {
            while iv_idx < covered.len() && covered[iv_idx].1 < col {
                iv_idx += 1;
            }
            if iv_idx < covered.len() && col >= covered[iv_idx].0 {
                let end = covered[iv_idx].1;
                iv_idx += 1;
                match end.checked_add(1) {
                    Some(next) => {
                        col = next;
                        continue;
                    }
                    None => break,
                }
            }
            let (row_span, col_span) = merges
                .spans
                .binary_search_by_key(&(row, col), |&(pos, _)| pos)
                .ok()
                .map_or((1, 1), |idx| merges.spans[idx].1);
            cells.push(Cell {
                row_span: row_span as i64,
                col_span: col_span as i64,
                content: vec![Block::Plain(
                    contents
                        .binary_search_by_key(&(row, col), |&(k, _)| k)
                        .ok()
                        .map(|idx| std::mem::take(&mut contents[idx].1))
                        .unwrap_or_default(),
                )],
                ..Cell::default()
            });
            match col.checked_add(1) {
                Some(next) => col = next,
                None => break,
            }
        }
        rows.push(Row {
            cells,
            ..Row::default()
        });
    }
    Ok(Some(table(width, rows)))
}

/// Reads a cell of type `inlineStr`, which holds its text in `is` and not in
/// the shared strings. Only native mode reads it. Pandoc gives an empty cell.
fn inline_string(
    package: &Package<'_>,
    cell: &XmlElement,
    ns: &str,
    remaining_text: &mut u64,
    native: bool,
) -> Result<Vec<Inline>> {
    let Some(item) = cell.child(ns, "is") else {
        return Ok(Vec::new());
    };
    let text = SharedText::from_item(item, ns, native);
    *remaining_text = remaining_text
        .checked_sub(text.bytes)
        .ok_or_else(|| package.error("Cell text exceeds the output limit"))?;
    Ok(text.inlines())
}

/// Returns the inlines of a boolean cell (`t="b"`): `TRUE` or `FALSE`, as
/// spreadsheet programs show them. Pandoc shows the number (`1.0`).
fn bool_inlines(value: &str) -> Vec<Inline> {
    match parse_excel_bool(value) {
        Some(true) => vec![Inline::Str(weavon_core::shared::text_from("TRUE"))],
        Some(false) => vec![Inline::Str(weavon_core::shared::text_from("FALSE"))],
        None => text_inlines(value),
    }
}

fn read_value(
    package: &Package<'_>,
    cell: &XmlElement,
    value: &str,
    strings: &[SharedText],
    remaining_text: &mut u64,
    native: bool,
) -> Result<Vec<Inline>> {
    let cell_type = cell.attr_unqualified("t");
    if cell_type == Some("s") {
        if let Some(shared) = lookup_shared_string(value, strings) {
            *remaining_text = remaining_text
                .checked_sub(shared.bytes)
                .ok_or_else(|| package.error("Shared strings exceed the output limit"))?;
            Ok(shared.inlines())
        } else {
            Ok(Vec::new())
        }
    } else if (!native || cell_type != Some("str"))
        && let Some(number) = read_double(value)
    {
        Ok(vec![Inline::Str(weavon_core::shared::text_owned(
            show_double(number),
        ))])
    } else {
        Ok(text_inlines(value))
    }
}

fn number_lexeme(mut value: &str) -> (bool, &str) {
    value = value.trim();
    while let Some(inner) = value.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        value = inner.trim();
    }
    value
        .strip_prefix('-')
        .map_or((false, value), |digits| (true, digits.trim_start()))
}

fn radix_prefix(value: &str) -> (&str, u32) {
    if let Some(digits) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        (digits, 16)
    } else if let Some(digits) = value
        .strip_prefix("0o")
        .or_else(|| value.strip_prefix("0O"))
    {
        (digits, 8)
    } else {
        (value, 10)
    }
}

fn integer_digits(value: &str, radix: u32) -> bool {
    !value.is_empty() && value.chars().all(|digit| digit.is_digit(radix))
}

fn read_double(value: &str) -> Option<f64> {
    let (negative, value) = number_lexeme(value);
    let (digits, radix) = radix_prefix(value);
    let number = if radix != 10 {
        if !integer_digits(digits, radix) {
            return None;
        }
        // Keep the leading 53 bits and round once for larger integers.
        let mut bits = digits
            .chars()
            .flat_map(|digit| {
                let digit = digit.to_digit(radix).unwrap_or_default();
                (0..radix.trailing_zeros())
                    .rev()
                    .map(move |shift| (digit >> shift) & 1)
            })
            .skip_while(|bit| *bit == 0);
        let mut significand = 0u64;
        for bit in bits.by_ref().take(f64::MANTISSA_DIGITS as usize) {
            significand = (significand << 1) | u64::from(bit);
        }
        if let Some(round) = bits.next() {
            let mut exponent = 1;
            let mut sticky = false;
            for bit in bits {
                exponent += 1;
                if exponent > f64::MAX_EXP - f64::MANTISSA_DIGITS as i32 {
                    return Some(if negative {
                        f64::NEG_INFINITY
                    } else {
                        f64::INFINITY
                    });
                }
                sticky |= bit != 0;
            }
            if round != 0 && (sticky || significand & 1 != 0) {
                significand += 1;
            }
            significand as f64 * 2f64.powi(exponent)
        } else {
            significand as f64
        }
    } else if matches!(value, "NaN" | "Infinity") {
        value.parse().ok()?
    } else {
        let (mantissa, exponent) = value
            .split_once(['e', 'E'])
            .map_or((value, None), |(m, e)| (m, Some(e)));
        let (whole, fraction) = mantissa
            .split_once('.')
            .map_or((mantissa, None), |(w, f)| (w, Some(f)));
        if !integer_digits(whole, 10)
            || fraction.is_some_and(|f| !integer_digits(f, 10))
            || exponent
                .is_some_and(|e| !integer_digits(e.strip_prefix(['+', '-']).unwrap_or(e), 10))
        {
            return None;
        }
        value.parse().ok()?
    };
    Some(if negative { -number } else { number })
}

struct SharedText {
    text: String,
    bytes: u64,
    struck: Option<Box<[Inline]>>,
}

impl SharedText {
    fn from_item(item: &XmlElement, ns: &str, native: bool) -> Self {
        let mut text = Self::from(shared_text(item, ns));
        if native && let Some(inlines) = rich_text::struck_inlines(item, ns) {
            let count = inlines.len().saturating_add(
                inlines
                    .iter()
                    .map(|inline| match inline {
                        Inline::Strikeout(items) => items.len(),
                        _ => 0,
                    })
                    .sum::<usize>(),
            );
            text.bytes = text
                .text
                .len()
                .saturating_add(count.saturating_mul(std::mem::size_of::<Inline>()))
                as u64;
            text.struck = Some(inlines.into_boxed_slice());
        }
        text
    }

    fn inlines(&self) -> Vec<Inline> {
        self.struck
            .as_deref()
            .map_or_else(|| text_inlines(&self.text), <[Inline]>::to_vec)
    }
}

impl From<String> for SharedText {
    fn from(text: String) -> Self {
        let mut count = 0;
        split_text(&text, |_| count += 1);
        let bytes = text
            .len()
            .saturating_add(count * std::mem::size_of::<Inline>()) as u64;
        Self {
            text,
            bytes,
            struck: None,
        }
    }
}

enum TextPart<'a> {
    Word(&'a str),
    Space,
    Break,
}

fn text_inlines(text: &str) -> Vec<Inline> {
    let mut result = Vec::new();
    split_text(text, |part| {
        result.push(match part {
            TextPart::Word(word) => Inline::Str(weavon_core::shared::text_from(word)),
            TextPart::Space => Inline::Space,
            TextPart::Break => Inline::SoftBreak,
        })
    });
    result
}

fn split_text<'a>(text: &'a str, mut emit: impl FnMut(TextPart<'a>)) {
    let mut word_start = 0;
    let mut whitespace = None;
    for (index, ch) in text.char_indices() {
        let separator = match ch {
            '\r' | '\n' => Some(TextPart::Break),
            ' ' | '\t' => Some(TextPart::Space),
            _ => None,
        };
        if let Some(separator) = separator {
            if whitespace.is_none() && word_start < index {
                emit(TextPart::Word(weavon_core::shared::str_range(
                    text, word_start, index,
                )));
            }
            if whitespace.is_none() || matches!(separator, TextPart::Break) {
                whitespace = Some(separator);
            }
        } else if let Some(separator) = whitespace.take() {
            emit(separator);
            word_start = index;
        }
    }
    if let Some(separator) = whitespace {
        emit(separator);
    } else if word_start < text.len() {
        emit(TextPart::Word(weavon_core::shared::str_from(
            text, word_start,
        )));
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::package::{R, RELS};
    use weavon_archive::zip::ArchiveWriter;

    const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn build_workbook(sheet_xml: &str) -> Vec<u8> {
        build_workbook_with_parts(sheet_xml, &[])
    }

    fn build_workbook_with_parts(sheet_xml: &str, extra_parts: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = ArchiveWriter::new();
        let parts = [
            (
                "_rels/.rels",
                format!(
                    r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
                ),
            ),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Sheet1" r:id="rId1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
                ),
            ),
            ("xl/worksheets/sheet1.xml", sheet_xml.to_owned()),
        ];
        for (name, body) in parts {
            if !extra_parts.iter().any(|(part, _)| *part == name) {
                zip.write_deflated(name, body.as_bytes()).unwrap();
            }
        }
        for &(name, body) in extra_parts {
            zip.write_deflated(name, body.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    #[test]
    fn native_xlsx_preserves_struck_runs_in_cell_text() {
        let rich = r#"<r><t xml:space="preserve">Replace </t></r>
<r><rPr><strike/></rPr><t>ceiling fan</t></r>
<r><rPr><strike val="0"/></rPr><t xml:space="preserve"> wall switch</t></r>"#;
        let sheet = format!(
            r#"<worksheet xmlns="{S}"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>Inline</t></is></c><c r="B1" t="inlineStr"><is><t>Shared</t></is></c></row>
<row r="2"><c r="A2" t="inlineStr"><is>{rich}</is></c><c r="B2" t="s"><v>0</v></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><r><rPr><strike val="1"/></rPr><t>Cancelled</t></r></is></c></row>
</sheetData></worksheet>"#
        );
        let strings = format!("<sst xmlns=\"{S}\"><si>{rich}</si></sst>");
        let rels = format!(
            r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{R}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#
        );
        let bytes = build_workbook_with_parts(
            &sheet,
            &[
                ("xl/_rels/workbook.xml.rels", &rels),
                ("xl/sharedStrings.xml", &strings),
            ],
        );
        let mut native = Context::pure().with_compat(weavon_core::CompatMode::Native);
        let table = read_xlsx_table(&bytes, &mut native).unwrap().unwrap();
        let body = &table.bodies[0].body;
        assert_eq!(body.len(), 2);
        let expected = vec![
            Inline::Str("Replace".into()),
            Inline::Space,
            Inline::Strikeout(text_inlines("ceiling fan")),
            Inline::Space,
            Inline::Str("wall".into()),
            Inline::Space,
            Inline::Str("switch".into()),
        ];
        for cell in &body[0].cells {
            assert_eq!(cell.content, [Block::Plain(expected.clone())]);
        }
        assert_eq!(
            body[1].cells[0].content,
            [Block::Plain(vec![Inline::Strikeout(text_inlines(
                "Cancelled"
            ))])]
        );
    }

    #[test]
    fn native_xlsx_preserves_external_cell_links() {
        use weavon_core::{CompatMode, shared::stringify};

        let sheet = format!(
            r#"<worksheet xmlns="{S}" xmlns:r="{R}"><sheetData>
<row r="1"><c r="A1" t="str"><v>Reference</v></c><c r="B1" t="str"><v>Control</v></c></row>
<row r="2"><c r="A2" t="str"><v>Style guide</v></c><c r="B2" t="str"><v>Plain text</v></c></row>
</sheetData><hyperlinks><hyperlink ref="A2" r:id="rId1" tooltip="Reference for contributors"/></hyperlinks></worksheet>"#
        );
        let rels = format!(
            r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/hyperlink" Target="https://example.com/style-guide" TargetMode="External"/></Relationships>"#
        );
        let bytes =
            build_workbook_with_parts(&sheet, &[("xl/worksheets/_rels/sheet1.xml.rels", &rels)]);
        for mode in [CompatMode::Native, CompatMode::Pandoc3_14] {
            let table = read_xlsx_table(&bytes, &mut Context::pure().with_compat(mode))
                .unwrap()
                .unwrap();
            let row = &table.bodies[0].body[0];
            let [Block::Plain(inlines)] = row.cells[0].content.as_slice() else {
                panic!("expected label");
            };
            assert_eq!(stringify(inlines), "Style guide");
            assert_eq!(cell_text(&row.cells[1]), "Plain text");
            if mode.is_native() {
                assert!(matches!(inlines.as_slice(), [Inline::Link(link)]
                    if link.2.url == "https://example.com/style-guide"
                        && link.2.title == "Reference for contributors"));
            } else {
                assert!(
                    !inlines
                        .iter()
                        .any(|inline| matches!(inline, Inline::Link(_)))
                );
            }
        }
    }

    fn cell_text(cell: &Cell) -> String {
        cell.content
            .iter()
            .filter_map(|b| match b {
                Block::Plain(inlines) => Some(
                    inlines
                        .iter()
                        .filter_map(|i| match i {
                            Inline::Str(s) => Some(s.as_str()),
                            Inline::Space => Some(" "),
                            _ => None,
                        })
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn extract_sheet_rows_preserves_worksheet_coordinates() {
        let xml = format!(
            r#"<worksheet xmlns="{S}"><sheetData>
<row r="4"><c r="C4" t="inlineStr"><is><t>Header</t></is></c></row>
<row r="5"><c r="C5" t="inlineStr"><is><t>Value</t></is></c></row>
</sheetData></worksheet>"#
        );
        let bytes = build_workbook(&xml);
        let mut ctx = Context::pure();

        let hit = extract_sheet_rows(&bytes, None, Some((4, 3, 5, 3)), None, &mut ctx, |hdr| {
            Ok((0..hdr.len()).collect())
        })
        .unwrap();
        let texts: Vec<Vec<String>> = hit
            .iter()
            .map(|r| r.cells.iter().map(cell_text).collect())
            .collect();
        assert_eq!(texts, vec![vec!["Header"], vec!["Value"]]);

        let miss = extract_sheet_rows(&bytes, None, Some((1, 1, 2, 1)), None, &mut ctx, |hdr| {
            Ok((0..hdr.len()).collect())
        })
        .unwrap();
        assert!(
            miss.is_empty(),
            "A1:A2 must be empty when only C4:C5 exists"
        );
    }

    #[test]
    fn extract_sheet_rows_applies_max_rows_and_cell_budget_before_allocating() {
        let mut sheet_rows = String::new();
        for r in 1..=50 {
            sheet_rows.push_str(&format!(
                r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}"><v>{}</v></c><c r="C{r}"><v>{}</v></c></row>"#,
                r * 2,
                r * 3
            ));
        }
        let xml =
            format!(r#"<worksheet xmlns="{S}"><sheetData>{sheet_rows}</sheetData></worksheet>"#);
        let bytes = build_workbook(&xml);

        // 50x3=150 cells would exceed max_table_cells=6, but max_rows=3 + 2 columns = 6 cells fits.
        let mut ctx = Context::pure();
        ctx.limits.max_table_cells = 6;
        let rows =
            extract_sheet_rows(&bytes, None, None, Some(3), &mut ctx, |_| Ok(vec![0, 2])).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(cell_text(&rows[0].cells[0]), "1.0");
        assert_eq!(cell_text(&rows[0].cells[1]), "3.0");
        assert_eq!(cell_text(&rows[2].cells[1]), "9.0");

        // 4 rows * 2 cols = 8 > 6 must fail cleanly.
        let err = extract_sheet_rows(&bytes, None, None, Some(4), &mut ctx, |_| Ok(vec![0, 2]))
            .unwrap_err();
        assert!(err.to_string().contains("max_table_cells"), "{err}");
    }

    #[test]
    fn extract_sheet_values_preserves_booleans_and_detects_truncation() {
        let xml = format!(
            r#"<worksheet xmlns="{S}"><sheetData>
<row r="1"><c r="A1" t="inlineStr"><is><t>name</t></is></c><c r="B1" t="inlineStr"><is><t>active</t></is></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>Alice</t></is></c><c r="B2" t="b"><v>1</v></c></row>
<row r="3"><c r="A3" t="inlineStr"><is><t>Bob</t></is></c><c r="B3" t="b"><v>0</v></c></row>
<row r="5"><c r="A5" t="inlineStr"><is><t>Carol</t></is></c><c r="B5" t="b"><v>0</v></c></row>
</sheetData></worksheet>"#
        );
        let bytes = build_workbook(&xml);
        let mut ctx = Context::pure();

        // Full sheet: booleans decoded as SheetValue::Bool and not truncated.
        let full = extract_sheet_values(&bytes, None, None, Some(10), None, &mut ctx).unwrap();
        assert!(!full.truncated);
        assert_eq!(full.rows[1][1], SheetValue::Bool(true));
        assert_eq!(full.rows[2][1], SheetValue::Bool(false));

        // Capping at 4 rows (row 4 is blank, row 5 has data): must report truncated=true!
        let capped = extract_sheet_values(&bytes, None, None, Some(4), None, &mut ctx).unwrap();
        assert!(capped.truncated);
        assert_eq!(capped.rows.len(), 3); // trailing blank row 4 trimmed

        // Range A1:B5 with max_rows=3 must also report truncated=true.
        let capped_range =
            extract_sheet_values(&bytes, None, Some((1, 1, 5, 2)), Some(3), None, &mut ctx)
                .unwrap();
        assert!(capped_range.truncated);
        assert_eq!(capped_range.rows.len(), 3);

        // extract_sheet_rows also renders t="b" as TRUE/FALSE in native mode.
        let rows = extract_sheet_rows(&bytes, None, Some((1, 1, 3, 2)), None, &mut ctx, |hdr| {
            Ok((0..hdr.len()).collect())
        })
        .unwrap();
        assert_eq!(cell_text(&rows[1].cells[1]), "TRUE");
        assert_eq!(cell_text(&rows[2].cells[1]), "FALSE");
    }

    fn build_workbook_with_strings(sheet_xml: &str, strings_xml: &str) -> Vec<u8> {
        let mut zip = ArchiveWriter::new();
        let parts = [
            (
                "_rels/.rels",
                format!(
                    r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
                ),
            ),
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Sheet1" r:id="rId1"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{R}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#
                ),
            ),
            ("xl/worksheets/sheet1.xml", sheet_xml.to_owned()),
            (
                "xl/sharedStrings.xml",
                format!(r#"<sst xmlns="{S}">{strings_xml}</sst>"#),
            ),
        ];
        for (name, body) in parts {
            zip.write_deflated(name, body.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    fn read_xlsx_table(bytes: &[u8], context: &mut Context) -> Result<Option<weavon_ast::Table>> {
        let doc = XlsxReader.read(bytes, &ReaderOptions::default(), context)?;
        Ok(doc.blocks.into_iter().find_map(|block| match block {
            Block::Table(table) => Some(*table),
            _ => None,
        }))
    }

    #[test]
    fn xlsx_merges_normal_overlap_out_of_bounds_and_cell_budget() {
        // 1. Normal 2x2 merge + horizontal merge in a 3x3 table.
        let normal_xml = format!(
            r#"<worksheet xmlns="{S}">
<sheetData>
  <row r="1"><c r="A1" t="inlineStr"><is><t>H1</t></is></c><c r="C1" t="inlineStr"><is><t>H3</t></is></c></row>
  <row r="2"><c r="C2" t="inlineStr"><is><t>R2C3</t></is></c></row>
  <row r="3"><c r="A3" t="inlineStr"><is><t>R3</t></is></c><c r="C3" t="inlineStr"><is><t>R3C3</t></is></c></row>
</sheetData>
<mergeCells count="2">
  <mergeCell ref="A1:B2"/>
  <mergeCell ref="A3:B3"/>
</mergeCells>
</worksheet>"#
        );
        let normal_table = read_xlsx_table(&build_workbook(&normal_xml), &mut Context::pure())
            .unwrap()
            .unwrap();
        assert_eq!(normal_table.col_specs.len(), 3);
        assert_eq!(normal_table.head.rows.len(), 1);
        assert_eq!(normal_table.head.rows[0].cells.len(), 2);
        assert_eq!(normal_table.head.rows[0].cells[0].row_span, 2);
        assert_eq!(normal_table.head.rows[0].cells[0].col_span, 2);
        assert_eq!(cell_text(&normal_table.head.rows[0].cells[0]), "H1");
        assert_eq!(cell_text(&normal_table.head.rows[0].cells[1]), "H3");
        assert_eq!(normal_table.bodies[0].body.len(), 2);
        assert_eq!(normal_table.bodies[0].body[0].cells.len(), 1);
        assert_eq!(cell_text(&normal_table.bodies[0].body[0].cells[0]), "R2C3");
        assert_eq!(normal_table.bodies[0].body[1].cells.len(), 2);
        assert_eq!(normal_table.bodies[0].body[1].cells[0].col_span, 2);
        assert_eq!(cell_text(&normal_table.bodies[0].body[1].cells[0]), "R3");

        // 2. Overlapping merges: B1 is covered by A1:B2 even though B1:C2 starts there.
        let overlap_xml = format!(
            r#"<worksheet xmlns="{S}">
<sheetData>
  <row r="1"><c r="A1" t="inlineStr"><is><t>A</t></is></c><c r="B1" t="inlineStr"><is><t>B</t></is></c><c r="C1" t="inlineStr"><is><t>C</t></is></c></row>
  <row r="2"><c r="A2" t="inlineStr"><is><t>D</t></is></c><c r="C2" t="inlineStr"><is><t>F</t></is></c></row>
</sheetData>
<mergeCells count="2">
  <mergeCell ref="A1:B2"/>
  <mergeCell ref="B1:C2"/>
</mergeCells>
</worksheet>"#
        );
        let overlap_table = read_xlsx_table(&build_workbook(&overlap_xml), &mut Context::pure())
            .unwrap()
            .unwrap();
        assert_eq!(overlap_table.head.rows[0].cells.len(), 1);
        assert_eq!(overlap_table.head.rows[0].cells[0].row_span, 2);
        assert_eq!(overlap_table.head.rows[0].cells[0].col_span, 2);
        assert_eq!(overlap_table.bodies[0].body[0].cells.len(), 0);

        // 3. Out-of-bounds merge span (huge A1:XFD1048576) clips to emitted table without OOM.
        let oob_xml = format!(
            r#"<worksheet xmlns="{S}">
<sheetData>
  <row r="1"><c r="A1" t="inlineStr"><is><t>Top</t></is></c><c r="B1" t="inlineStr"><is><t>Right</t></is></c></row>
  <row r="2"><c r="A2" t="inlineStr"><is><t>Bot</t></is></c><c r="B2" t="inlineStr"><is><t>Corner</t></is></c></row>
</sheetData>
<mergeCells count="1"><mergeCell ref="A1:XFD1048576"/></mergeCells>
</worksheet>"#
        );
        let oob_table = read_xlsx_table(&build_workbook(&oob_xml), &mut Context::pure())
            .unwrap()
            .unwrap();
        assert_eq!(oob_table.head.rows[0].cells.len(), 1);
        assert_eq!(oob_table.head.rows[0].cells[0].row_span, 2);
        assert_eq!(oob_table.head.rows[0].cells[0].col_span, 2);
        assert_eq!(oob_table.bodies[0].body[0].cells.len(), 0);

        // Empty sheet with gigantic merge produces no table and no allocation blowup.
        let empty_merge_xml = format!(
            r#"<worksheet xmlns="{S}">
<sheetData/>
<mergeCells count="1"><mergeCell ref="A1:XFD1048576"/></mergeCells>
</worksheet>"#
        );
        assert!(
            read_xlsx_table(&build_workbook(&empty_merge_xml), &mut Context::pure())
                .unwrap()
                .is_none()
        );

        // 4. Tight cell budget fails before merge work when implied grid exceeds max_table_cells.
        let tight_xml = format!(
            r#"<worksheet xmlns="{S}">
<sheetData>
  <row r="1"><c r="A1"><v>1</v></c></row>
  <row r="5"><c r="E5"><v>2</v></c></row>
</sheetData>
<mergeCells count="1"><mergeCell ref="A1:XFD1048576"/></mergeCells>
</worksheet>"#
        );
        let tight_bytes = build_workbook(&tight_xml);
        let mut ctx = Context::pure();
        ctx.limits.max_table_cells = 10;
        let err = read_xlsx_table(&tight_bytes, &mut ctx).unwrap_err();
        assert!(err.to_string().contains("cell limit"), "{err}");

        // Exact padding budget (25 - 2 = 23) succeeds and clips the huge merge to 5x5.
        ctx.limits.max_table_cells = 23;
        let ok_table = read_xlsx_table(&tight_bytes, &mut ctx).unwrap().unwrap();
        assert_eq!(ok_table.head.rows[0].cells[0].row_span, 5);
        assert_eq!(ok_table.head.rows[0].cells[0].col_span, 5);
    }

    #[test]
    fn extract_sheet_values_unifies_shared_string_radix_lookup_for_truncation() {
        let xml = format!(
            r#"<worksheet xmlns="{S}"><sheetData>
<row r="1"><c r="A1" t="s"><v>0x0</v></c></row>
<row r="2"><c r="A2" t="s"><v>0x1</v></c></row>
</sheetData></worksheet>"#
        );
        let bytes =
            build_workbook_with_strings(&xml, "<si><t>First</t></si><si><t>Second</t></si>");
        let mut ctx = Context::pure();
        let full = extract_sheet_values(&bytes, None, None, None, None, &mut ctx).unwrap();
        assert_eq!(
            full.rows,
            vec![
                vec![SheetValue::String("First".into())],
                vec![SheetValue::String("Second".into())],
            ]
        );
        assert!(!full.truncated);

        // Capping at 1 row must recognize row 2's `0x1` shared-string cell as nonempty.
        let capped = extract_sheet_values(&bytes, None, None, Some(1), None, &mut ctx).unwrap();
        assert_eq!(capped.rows, vec![vec![SheetValue::String("First".into())]]);
        assert!(capped.truncated);

        // Capping at 0 rows must also recognize row 1's `0x0` shared-string cell as nonempty.
        let zero = extract_sheet_values(&bytes, None, None, Some(0), None, &mut ctx).unwrap();
        assert!(zero.rows.is_empty());
        assert!(zero.truncated);
    }
}
