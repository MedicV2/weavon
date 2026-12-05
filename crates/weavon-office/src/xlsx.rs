use std::collections::HashMap;

use weavon_archive::opc::Relationship;
use weavon_archive::xml::XmlElement;
use weavon_ast::{Attr, Block, Cell, Inline, Pandoc, Row, json::show_double};
use weavon_core::{BinaryReader, Context, Error, ReaderOptions, Result};

use crate::package::{Package, internal_target, rel_attr, rel_index, rel_kind, table};

pub(crate) struct XlsxReader;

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
) -> Result<Vec<Row>>
where
    F: FnOnce(&[Cell]) -> Result<Vec<usize>>,
{
    let native = true;
    let mut package = Package::open(bytes, &context.limits, "XLSX")?;
    let root = package.relationships("")?;
    let workbook = match root.iter().find(|rel| rel_kind(rel, "officeDocument")) {
        Some(rel) => target(&package, "", rel, native)?,
        None => "xl/workbook.xml".into(),
    };
    let doc = package.xml(&workbook)?;
    let ns = doc.root.name.ns.as_deref().unwrap_or_default();
    let rels = package.relationships(&workbook)?;
    let rels_map = rel_index(rels.clone());

    let sheet_entries: Vec<(String, String)> = doc
        .root
        .child(ns, "sheets")
        .into_iter()
        .flat_map(|sheets| sheets.children_ns(ns, "sheet"))
        .map(|s| {
            let name = s.attr_unqualified("name").unwrap_or_default().to_owned();
            let id = rel_attr(s, "id").unwrap_or_default().to_owned();
            (name, id)
        })
        .collect();
    if sheet_entries.is_empty() {
        return Ok(Vec::new());
    }

    let chosen_idx = match sheet {
        None => 0,
        Some(raw) => {
            let name = raw.trim();
            if let Some(pos) = sheet_entries.iter().position(|(n, _)| n == name) {
                pos
            } else if let Ok(index) = name.parse::<usize>()
                && index >= 1
                && index <= sheet_entries.len()
            {
                index - 1
            } else {
                let available: Vec<&str> = sheet_entries.iter().map(|(n, _)| n.as_str()).collect();
                return Err(Error::App(
                    format!(
                        "sheet `{name}` not found (available: {})",
                        available.join(", ")
                    )
                    .into(),
                ));
            }
        }
    };
    if max_rows == Some(0) {
        return Ok(Vec::new());
    }

    let (_, rel_id) = &sheet_entries[chosen_idx];
    let rel = rels_map
        .get(rel_id.as_str())
        .ok_or_else(|| package.error("Missing sheet relationship"))?;
    let sheet_path = target(&package, &workbook, rel, native)?;

    let mut strings = Vec::new();
    let mut styles = Vec::new();
    for rel in &rels {
        if rel_kind(rel, "sharedStrings") {
            let path = target(&package, &workbook, rel, native)?;
            let xml = package.xml(&path)?;
            strings = xml
                .root
                .children_ns(ns, "si")
                .map(|element| SharedText::from(shared_text(element, ns, native)))
                .collect();
        } else if rel_kind(rel, "styles") {
            let path = target(&package, &workbook, rel, native)?;
            styles = font_styles(&package.xml(&path)?.root, ns, native);
        }
    }

    let mut remaining_text = context
        .limits
        .max_input_size
        .min(package.xml_limits.max_dom_bytes as u64)
        .min((bytes.len() as u64).saturating_mul(256));

    let xml = package.xml(&sheet_path)?;
    let Some(data) = xml.root.child(ns, "sheetData") else {
        return Ok(Vec::new());
    };

    let row_cap_upper = range.and_then(|(r1, _, r2, _)| {
        max_rows.map(|m| r2.min(r1.saturating_add(m.saturating_sub(1))))
    });

    let mut occupied: HashMap<(usize, usize), &XmlElement> = HashMap::new();
    let (mut min_r, mut min_c, mut max_r, mut max_c) = (usize::MAX, usize::MAX, 0usize, 0usize);
    for row in data.children_ns(ns, "row") {
        for cell in row.children_ns(ns, "c") {
            let Some((r, c)) = cell.attr_unqualified("r").and_then(coordinate) else {
                continue;
            };
            if let Some((r1, c1, r2, c2)) = range {
                let effective_r2 = row_cap_upper.unwrap_or(r2);
                if r < r1 || r > effective_r2 || c < c1 || c > c2 {
                    continue;
                }
            }
            min_r = min_r.min(r);
            min_c = min_c.min(c);
            max_r = max_r.max(r);
            max_c = max_c.max(c);
            occupied.insert((r, c), cell);
        }
    }
    if occupied.is_empty() {
        return Ok(Vec::new());
    }

    let (start_row, start_col, mut end_row, end_col) = match range {
        Some((r1, c1, r2, c2)) => (r1, c1, max_r.min(r2), max_c.min(c2)),
        None => (min_r, min_c, max_r, max_c),
    };
    if let Some(limit_rows) = max_rows {
        end_row = end_row.min(start_row.saturating_add(limit_rows.saturating_sub(1)));
    }
    if start_row > end_row || start_col > end_col {
        return Ok(Vec::new());
    }

    let width = end_col - start_col + 1;
    let max_cells = context.limits.max_table_cells;
    if width > max_cells.max(16_384) {
        return Err(Error::App(
            format!("table width ({width}) exceeds max_table_cells limit of {max_cells}").into(),
        ));
    }

    // Decode only the first row in the selected window to resolve column selection.
    let mut first_row_cells = Vec::with_capacity(width);
    for col in start_col..=end_col {
        let cell = match occupied.get(&(start_row, col)) {
            Some(el) => decode_cell(
                &package,
                el,
                ns,
                &strings,
                &styles,
                &mut remaining_text,
                native,
            )?,
            None => Cell::default(),
        };
        first_row_cells.push(cell);
    }

    let selected = select_columns(&first_row_cells)?;
    if selected.is_empty() {
        return Ok(Vec::new());
    }

    let num_rows = end_row - start_row + 1;
    let num_cols = selected.len();
    if num_rows.checked_mul(num_cols).is_none_or(|n| n > max_cells) {
        return Err(Error::App(
            format!("table ({num_rows}x{num_cols}) exceeds max_table_cells limit of {max_cells}")
                .into(),
        ));
    }

    let mut rows = Vec::with_capacity(num_rows);
    rows.push(Row {
        cells: selected
            .iter()
            .map(|&idx| first_row_cells.get(idx).cloned().unwrap_or_default())
            .collect(),
        ..Row::default()
    });
    for row_idx in (start_row + 1)..=end_row {
        let mut cells = Vec::with_capacity(num_cols);
        for &offset in &selected {
            let col = start_col + offset;
            let cell = match occupied.get(&(row_idx, col)) {
                Some(el) => decode_cell(
                    &package,
                    el,
                    ns,
                    &strings,
                    &styles,
                    &mut remaining_text,
                    native,
                )?,
                None => Cell::default(),
            };
            cells.push(cell);
        }
        rows.push(Row {
            cells,
            ..Row::default()
        });
    }

    if range.is_none() {
        while rows
            .last()
            .is_some_and(|r| r.cells.iter().all(|c| c.content.is_empty()))
        {
            rows.pop();
        }
    }
    Ok(rows)
}

fn decode_cell(
    package: &Package<'_>,
    cell: &XmlElement,
    ns: &str,
    strings: &[SharedText],
    styles: &[Font],
    remaining_text: &mut u64,
    native: bool,
) -> Result<Cell> {
    let value = cell
        .child(ns, "v")
        .map(XmlElement::text)
        .unwrap_or_default();
    let mut inlines = if native && cell.attr_unqualified("t") == Some("inlineStr") {
        inline_string(package, cell, ns, remaining_text)?
    } else {
        read_value(package, cell, &value, strings, remaining_text, native)?
    };
    if let Some(style) = index(cell, "s").and_then(|id| styles.get(id)) {
        if style.bold {
            inlines = vec![Inline::Strong(inlines)];
        }
        if style.italic {
            inlines = vec![Inline::Emph(inlines)];
        }
    }
    Ok(Cell {
        content: if inlines.is_empty() {
            Vec::new()
        } else {
            vec![Block::Plain(inlines)]
        },
        ..Cell::default()
    })
}

impl BinaryReader for XlsxReader {
    fn read(&self, bytes: &[u8], options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
        let native = options.native_features;
        let mut package = Package::open(bytes, &context.limits, "XLSX")?;
        let root = package.relationships("")?;
        let workbook = match root.iter().find(|rel| rel_kind(rel, "officeDocument")) {
            Some(rel) => target(&package, "", rel, native)?,
            None => "xl/workbook.xml".into(),
        };
        let doc = package.xml(&workbook)?;
        let ns = doc.root.name.ns.as_deref().unwrap_or_default();
        let rels = package.relationships(&workbook)?;
        let mut strings = Vec::new();
        let mut styles = Vec::new();
        for rel in &rels {
            if rel_kind(rel, "sharedStrings") {
                let path = target(&package, &workbook, rel, native)?;
                let xml = package.xml(&path)?;
                strings = xml
                    .root
                    .children_ns(ns, "si")
                    .map(|element| SharedText::from(shared_text(element, ns, native)))
                    .collect();
            } else if rel_kind(rel, "styles") {
                let path = target(&package, &workbook, rel, native)?;
                styles = font_styles(&package.xml(&path)?.root, ns, native);
            }
        }
        let rels = rel_index(rels);
        let mut remaining_cells = context.limits.max_table_cells;
        let mut remaining_text = context
            .limits
            .max_input_size
            .min(package.xml_limits.max_dom_bytes as u64)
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
            let path = target(&package, &workbook, rel, native)?;
            let xml = package.xml(&path)?;
            blocks.push(Block::header(
                2,
                Attr::new(format!("sheet-{}", index + 1), vec![], vec![]),
                text_inlines(sheet.attr_unqualified("name").unwrap_or_default()),
            ));
            if let Some(data) = xml.root.child(ns, "sheetData")
                && let Some(table) = sheet_table(
                    &package,
                    data,
                    ns,
                    &strings,
                    &styles,
                    &mut remaining_cells,
                    &mut remaining_text,
                    native,
                )?
            {
                blocks.push(table);
            }
        }
        Ok(Pandoc {
            blocks,
            ..Pandoc::default()
        })
    }
}

/// Resolves the target of `rel` from the part `owner`.
///
/// Writers such as `openpyxl` (used by `pandas`) write absolute targets like
/// `/xl/worksheets/sheet1.xml`. Native mode resolves them from the package
/// root. Compat mode gives the error of Pandoc, which joins the target to the
/// folder of `owner`.
fn target(package: &Package<'_>, owner: &str, rel: &Relationship, native: bool) -> Result<String> {
    let resolved = internal_target(owner, rel)
        .ok_or_else(|| package.error(format_args!("Invalid target: {}", rel.target)))?;
    if !native && rel.target.starts_with('/') {
        let dir = owner.rsplit_once('/').map_or("", |(dir, _)| dir);
        let path = if dir.is_empty() {
            rel.target.clone()
        } else {
            format!("{dir}/{}", rel.target).into()
        };
        return Err(package.error(format_args!("Entry not found: {path}")));
    }
    Ok(resolved)
}

/// Returns the text of a string item: `si` in the shared strings, or `is` in
/// an inline string cell.
///
/// Native mode joins the `t` of each rich-text run `r` with no separator, so
/// that `Hel` and `lo` give `Hello`, and ignores the phonetic runs `rPh`.
/// Compat mode joins the text of all child elements with a space, as Pandoc
/// does.
fn shared_text(element: &XmlElement, ns: &str, native: bool) -> String {
    if let Some(text) = element.child(ns, "t") {
        return (text.text()).into_string();
    }
    if native {
        return element
            .children_ns(ns, "r")
            .filter_map(|run| run.child(ns, "t"))
            .map(XmlElement::text)
            .collect();
    }
    element
        .elements()
        .filter(|item| item.name.ns.as_deref() == Some(ns))
        .filter_map(|item| item.child(ns, "t"))
        .map(XmlElement::text)
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Copy, Default)]
struct Font {
    bold: bool,
    italic: bool,
}

fn font_styles(root: &XmlElement, ns: &str, native: bool) -> Vec<Font> {
    let fonts: Vec<_> = root
        .child(ns, "fonts")
        .into_iter()
        .flat_map(|fonts| fonts.children_ns(ns, "font"))
        .map(|font| Font {
            bold: font.child(ns, "b").is_some(),
            italic: font.child(ns, "i").is_some(),
        })
        .collect();
    if !native {
        // Pandoc uses the cell's style number as an index into the font list.
        return fonts;
    }
    root.child(ns, "cellXfs")
        .into_iter()
        .flat_map(|formats| formats.children_ns(ns, "xf"))
        .map(|format| {
            index(format, "fontId")
                .and_then(|id| fonts.get(id))
                .copied()
                .unwrap_or_default()
        })
        .collect()
}

fn index(element: &XmlElement, name: &str) -> Option<usize> {
    element.attr_unqualified(name)?.parse().ok()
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

#[allow(clippy::too_many_arguments)]
fn sheet_table(
    package: &Package<'_>,
    data: &XmlElement,
    ns: &str,
    strings: &[SharedText],
    styles: &[Font],
    remaining_cells: &mut usize,
    remaining_text: &mut u64,
    native: bool,
) -> Result<Option<Block>> {
    let mut occupied = HashMap::new();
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
            occupied.insert((r, c), cell);
        }
    }
    if occupied.is_empty() {
        return Ok(None);
    }
    let width = last_col - first_col + 1;
    let padding = (last_row - first_row + 1)
        .checked_mul(width)
        .and_then(|area| area.checked_sub(occupied.len()))
        .ok_or_else(|| package.error("Table exceeds the cell limit"))?;
    *remaining_cells = remaining_cells
        .checked_sub(padding)
        .ok_or_else(|| package.error("Table exceeds the cell limit"))?;
    let mut last_nonempty = first_row;
    let mut contents = HashMap::new();
    for ((row, col), cell) in occupied {
        let value = cell
            .child(ns, "v")
            .map(XmlElement::text)
            .unwrap_or_default();
        let mut inlines = if native && cell.attr_unqualified("t") == Some("inlineStr") {
            inline_string(package, cell, ns, remaining_text)?
        } else {
            read_value(package, cell, &value, strings, remaining_text, native)?
        };
        if inlines
            .iter()
            .any(|inline| matches!(inline, Inline::Str(_)))
        {
            last_nonempty = last_nonempty.max(row);
        }
        if let Some(style) = index(cell, "s").and_then(|id| styles.get(id)) {
            if style.bold {
                inlines = vec![Inline::Strong(inlines)];
            }
            if style.italic {
                inlines = vec![Inline::Emph(inlines)];
            }
        }
        if !inlines.is_empty() {
            contents.insert((row, col), inlines);
        }
    }
    let rows = (first_row..=last_nonempty).map(|row| Row {
        cells: (first_col..=last_col)
            .map(|col| Cell {
                content: vec![Block::Plain(
                    contents.remove(&(row, col)).unwrap_or_default(),
                )],
                ..Cell::default()
            })
            .collect(),
        ..Row::default()
    });
    Ok(Some(table(width, rows)))
}

/// Reads a cell of type `inlineStr`, which holds its text in `is` and not in
/// the shared strings. Only native mode reads it. Pandoc gives an empty cell.
fn inline_string(
    package: &Package<'_>,
    cell: &XmlElement,
    ns: &str,
    remaining_text: &mut u64,
) -> Result<Vec<Inline>> {
    let Some(item) = cell.child(ns, "is") else {
        return Ok(Vec::new());
    };
    let text = SharedText::from(shared_text(item, ns, true));
    *remaining_text = remaining_text
        .checked_sub(text.bytes)
        .ok_or_else(|| package.error("Cell text exceeds the output limit"))?;
    Ok(text_inlines(&text.text))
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
        let (negative, digits) = number_lexeme(value);
        let (digits, radix) = radix_prefix(digits);
        let shared = integer_digits(digits, radix)
            .then(|| usize::from_str_radix(digits, radix).ok())
            .flatten()
            .filter(|index| !negative || *index == 0)
            .and_then(|index| strings.get(index));
        if let Some(shared) = shared {
            *remaining_text = remaining_text
                .checked_sub(shared.bytes)
                .ok_or_else(|| package.error("Shared strings exceed the output limit"))?;
            Ok(text_inlines(&shared.text))
        } else {
            Ok(Vec::new())
        }
    } else if (!native || cell_type != Some("str"))
        && let Some(number) = read_double(value)
    {
        Ok(vec![Inline::Str(weavon_ast::Text::from(show_double(
            number,
        )))])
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
}

impl From<String> for SharedText {
    fn from(text: String) -> Self {
        let mut count = 0;
        split_text(&text, |_| count += 1);
        let bytes = text
            .len()
            .saturating_add(count * std::mem::size_of::<Inline>()) as u64;
        Self { text, bytes }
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
            TextPart::Word(word) => Inline::Str(word.into()),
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
                emit(TextPart::Word(&text[word_start..index]));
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
        emit(TextPart::Word(&text[word_start..]));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::package::{R, RELS};
    use weavon_archive::zip::ArchiveWriter;

    const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn build_workbook(sheet_xml: &str) -> Vec<u8> {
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
            zip.write_deflated(name, body.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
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
}
