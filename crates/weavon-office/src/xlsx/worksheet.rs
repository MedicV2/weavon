use weavon_core::Error;

use crate::package::PartXml;

use super::*;

struct OpenedWorksheet<'a> {
    package: Package<'a>,
    xml: PartXml,
    ns: String,
    strings: Vec<SharedText>,
    styles: Vec<Font>,
    remaining_text: u64,
}

struct SheetWindow<'a> {
    occupied: Vec<((usize, usize), &'a XmlElement)>,
    start_row: usize,
    start_col: usize,
    end_row: usize,
    end_col: usize,
    truncated: bool,
}

impl<'a> SheetWindow<'a> {
    fn get(&self, key: (usize, usize)) -> Option<&'a XmlElement> {
        self.occupied
            .binary_search_by_key(&key, |&(k, _)| k)
            .ok()
            .map(|i| self.occupied[i].1)
    }
}

pub(super) fn finalize_occupied(
    mut raw: Vec<((usize, usize), usize, &XmlElement)>,
) -> Vec<((usize, usize), &XmlElement)> {
    // Keep the last cell for duplicate coordinates, matching HashMap::insert.
    raw.sort_cold_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    raw.dedup_by(|a, b| a.0 == b.0);
    raw.into_iter().map(|(k, _, v)| (k, v)).collect()
}

fn open_worksheet<'a>(
    bytes: &'a [u8],
    sheet: Option<&str>,
    load_styles: bool,
    context: &Context,
) -> Result<Option<OpenedWorksheet<'a>>> {
    let mut package = Package::open(bytes, context, "XLSX")?;
    let root = package.relationships("")?;
    let workbook = match root.iter().find(|rel| rel_kind(rel, "officeDocument")) {
        Some(rel) => target(&package, "", rel)?,
        None => "xl/workbook.xml".into(),
    };
    let doc = package.xml(&workbook)?;
    let ns = doc.root.name.ns.as_deref().unwrap_or_default().to_owned();
    let rels = package.relationships(&workbook)?;
    let rels_map = rel_index(rels.clone());

    let sheet_entries: Vec<(String, String)> = doc
        .root
        .child(&ns, "sheets")
        .into_iter()
        .flat_map(|sheets| sheets.children_ns(&ns, "sheet"))
        .map(|s| {
            let name = s.attr_unqualified("name").unwrap_or_default().to_owned();
            let id = rel_attr(s, "id").unwrap_or_default().to_owned();
            (name, id)
        })
        .collect();
    if sheet_entries.is_empty() {
        return Ok(None);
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
                return Err(crate::BoxError::from(Error::App(
                    weavon_core::shared::text_owned(weavon_data::concat5(
                        "sheet `",
                        name,
                        "` not found (available: ",
                        &(available.join(", ")),
                        ")",
                    )),
                )));
            }
        }
    };

    let (_, rel_id) = &sheet_entries[chosen_idx];
    let rel = rels_map
        .get(rel_id.as_str())
        .ok_or_else(|| package.error("Missing sheet relationship"))?;
    let sheet_path = target(&package, &workbook, rel)?;

    let mut strings = Vec::new();
    let mut styles = Vec::new();
    for rel in &rels {
        if rel_kind(rel, "sharedStrings") {
            let path = target(&package, &workbook, rel)?;
            let xml = package.xml(&path)?;
            strings = xml
                .root
                .children_ns(&ns, "si")
                .map(|element| {
                    SharedText::new(
                        shared_text(element, &ns),
                        load_styles && context.compat_mode().is_native(),
                    )
                })
                .collect();
        } else if load_styles && rel_kind(rel, "styles") {
            let path = target(&package, &workbook, rel)?;
            styles = font_styles(&package.xml(&path)?.root, &ns);
        }
    }

    let remaining_text = context
        .limits
        .max_input_size
        .min(package.xml_budget.limits.max_dom_bytes as u64)
        .min((bytes.len() as u64).saturating_mul(256));

    let xml = package.xml(&sheet_path)?;
    Ok(Some(OpenedWorksheet {
        package,
        xml,
        ns,
        strings,
        styles,
        remaining_text,
    }))
}

pub(super) fn lookup_shared_string<'a>(
    value: &str,
    strings: &'a [SharedText],
) -> Option<&'a SharedText> {
    let (negative, digits) = number_lexeme(value);
    let (digits, radix) = radix_prefix(digits);
    integer_digits(digits, radix)
        .then(|| usize::from_str_radix(digits, radix).ok())
        .flatten()
        .filter(|index| !negative || *index == 0)
        .and_then(|index| strings.get(index))
}

fn cell_has_value(cell: &XmlElement, ns: &str, strings: &[SharedText]) -> bool {
    match cell.attr_unqualified("t") {
        Some("inlineStr") => cell
            .child(ns, "is")
            .is_some_and(|item| !shared_text(item, ns).is_empty()),
        Some("s") => cell
            .child(ns, "v")
            .and_then(|v| lookup_shared_string(&v.text(), strings))
            .is_some_and(|s| !s.text.is_empty()),
        _ => cell.child(ns, "v").is_some_and(|v| !v.text().is_empty()),
    }
}

fn collect_sheet_window<'a>(
    data: &'a XmlElement,
    ns: &'a str,
    strings: &[SharedText],
    range: Option<(usize, usize, usize, usize)>,
    max_rows: Option<usize>,
) -> Option<SheetWindow<'a>> {
    if max_rows == Some(0) {
        let mut truncated = false;
        for row in data.children_ns(ns, "row") {
            for cell in row.children_ns(ns, "c") {
                let Some((r, c)) = cell.attr_unqualified("r").and_then(coordinate) else {
                    continue;
                };
                if let Some((r1, c1, r2, c2)) = range
                    && (r < r1 || r > r2 || c < c1 || c > c2)
                {
                    continue;
                }
                if cell_has_value(cell, ns, strings) {
                    truncated = true;
                    break;
                }
            }
            if truncated {
                break;
            }
        }
        return truncated.then(|| SheetWindow {
            occupied: Vec::new(),
            start_row: 1,
            start_col: 1,
            end_row: 0,
            end_col: 0,
            truncated: true,
        });
    }

    let row_cap_upper = range.and_then(|(r1, _, r2, _)| {
        max_rows.map(|m| r2.min(r1.saturating_add(m.saturating_sub(1))))
    });

    let mut raw_occupied: Vec<((usize, usize), usize, &'a XmlElement)> = Vec::new();
    let (mut min_r, mut min_c, mut max_r, mut max_c) = (usize::MAX, usize::MAX, 0usize, 0usize);
    let mut truncated = false;

    for row in data.children_ns(ns, "row") {
        for cell in row.children_ns(ns, "c") {
            let Some((r, c)) = cell.attr_unqualified("r").and_then(coordinate) else {
                continue;
            };
            if let Some((r1, c1, r2, c2)) = range {
                if r < r1 || r > r2 || c < c1 || c > c2 {
                    continue;
                }
                if let Some(effective_r2) = row_cap_upper
                    && r > effective_r2
                {
                    if cell_has_value(cell, ns, strings) {
                        truncated = true;
                    }
                    continue;
                }
            }
            min_r = min_r.min(r);
            min_c = min_c.min(c);
            max_r = max_r.max(r);
            max_c = max_c.max(c);
            let seq = raw_occupied.len();
            raw_occupied.push(((r, c), seq, cell));
        }
    }
    let occupied = finalize_occupied(raw_occupied);

    if occupied.is_empty() {
        return truncated.then_some(SheetWindow {
            occupied,
            start_row: 1,
            start_col: 1,
            end_row: 0,
            end_col: 0,
            truncated: true,
        });
    }

    let (start_row, start_col, mut end_row, end_col) = match range {
        Some((r1, c1, r2, c2)) => (r1, c1, max_r.min(r2), max_c.min(c2)),
        None => (min_r, min_c, max_r, max_c),
    };
    if let Some(limit_rows) = max_rows {
        let capped_end = start_row.saturating_add(limit_rows.saturating_sub(1));
        if end_row > capped_end {
            if !truncated
                && occupied
                    .iter()
                    .any(|&((r, _), cell)| r > capped_end && cell_has_value(cell, ns, strings))
            {
                truncated = true;
            }
            end_row = capped_end;
        }
    }
    if start_row > end_row || start_col > end_col {
        return truncated.then(|| SheetWindow {
            occupied: Vec::new(),
            start_row,
            start_col,
            end_row: 0,
            end_col: 0,
            truncated: true,
        });
    }

    Some(SheetWindow {
        occupied,
        start_row,
        start_col,
        end_row,
        end_col,
        truncated,
    })
}

pub(super) fn extract_sheet_rows_inner<F>(
    bytes: &[u8],
    sheet: Option<&str>,
    range: Option<(usize, usize, usize, usize)>,
    max_rows: Option<usize>,
    context: &mut Context,
    select_columns: F,
) -> Result<Vec<Row>>
where
    F: FnOnce(&[Cell]) -> weavon_core::Result<Vec<usize>>,
{
    let native = true;
    let Some(mut opened) = open_worksheet(bytes, sheet, true, context)? else {
        return Ok(Vec::new());
    };
    if max_rows == Some(0) {
        return Ok(Vec::new());
    }
    let Some(data) = opened.xml.root.child(&opened.ns, "sheetData") else {
        return Ok(Vec::new());
    };
    let Some(window) = collect_sheet_window(data, &opened.ns, &opened.strings, range, max_rows)
    else {
        return Ok(Vec::new());
    };
    if window.start_row > window.end_row || window.start_col > window.end_col {
        return Ok(Vec::new());
    }

    let width = window.end_col - window.start_col + 1;
    let max_cells = context.limits.max_table_cells;
    if width > max_cells.max(16_384) {
        return Err(crate::BoxError::from(Error::App(
            weavon_core::shared::text_owned(weavon_data::concat4(
                "table width (",
                &weavon_data::usize_str(width),
                ") exceeds max_table_cells limit of ",
                &weavon_data::usize_str(max_cells),
            )),
        )));
    }

    // Decode only the first row in the selected window to resolve column selection.
    let mut first_row_cells = Vec::with_capacity(width);
    for col in window.start_col..=window.end_col {
        let cell = match window.get((window.start_row, col)) {
            Some(el) => decode_cell(
                &opened.package,
                el,
                &opened.ns,
                &opened.strings,
                &opened.styles,
                &mut opened.remaining_text,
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

    let num_rows = window.end_row - window.start_row + 1;
    let num_cols = selected.len();
    if num_rows.checked_mul(num_cols).is_none_or(|n| n > max_cells) {
        return Err(crate::BoxError::from(Error::App(
            weavon_core::shared::text_owned(weavon_data::concat_slices(&[
                "table (",
                &weavon_data::usize_str(num_rows),
                "x",
                &weavon_data::usize_str(num_cols),
                ") exceeds max_table_cells limit of ",
                &weavon_data::usize_str(max_cells),
            ])),
        )));
    }

    let mut rows = Vec::with_capacity(num_rows);
    rows.push(Row {
        cells: selected
            .iter()
            .map(|&idx| first_row_cells.get(idx).cloned().unwrap_or_default())
            .collect(),
        ..Row::default()
    });
    for row_idx in (window.start_row + 1)..=window.end_row {
        let mut cells = Vec::with_capacity(num_cols);
        for &offset in &selected {
            let col = window.start_col + offset;
            let cell = match window.get((row_idx, col)) {
                Some(el) => decode_cell(
                    &opened.package,
                    el,
                    &opened.ns,
                    &opened.strings,
                    &opened.styles,
                    &mut opened.remaining_text,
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

pub(super) fn extract_sheet_values_inner(
    bytes: &[u8],
    sheet: Option<&str>,
    range: Option<(usize, usize, usize, usize)>,
    max_rows: Option<usize>,
    max_columns: Option<usize>,
    context: &mut Context,
) -> Result<SheetTable> {
    let Some(mut opened) = open_worksheet(bytes, sheet, false, context)? else {
        return Ok(SheetTable {
            rows: Vec::new(),
            truncated: false,
        });
    };
    let Some(data) = opened.xml.root.child(&opened.ns, "sheetData") else {
        return Ok(SheetTable {
            rows: Vec::new(),
            truncated: false,
        });
    };
    let Some(window) = collect_sheet_window(data, &opened.ns, &opened.strings, range, max_rows)
    else {
        return Ok(SheetTable {
            rows: Vec::new(),
            truncated: false,
        });
    };
    if window.start_row > window.end_row || window.start_col > window.end_col {
        return Ok(SheetTable {
            rows: Vec::new(),
            truncated: window.truncated,
        });
    }

    let width = window.end_col - window.start_col + 1;
    if let Some(limit) = max_columns
        && width > limit
    {
        return Err(crate::BoxError::from(Error::App(
            weavon_core::shared::text_owned(weavon_data::prefix_u64(
                "worksheet exceeds the maximum column limit of ",
                (limit) as u64,
            )),
        )));
    }
    let max_cells = context.limits.max_table_cells;
    if width > max_cells.max(16_384) {
        return Err(crate::BoxError::from(Error::App(
            weavon_core::shared::text_owned(weavon_data::concat4(
                "table width (",
                &weavon_data::usize_str(width),
                ") exceeds max_table_cells limit of ",
                &weavon_data::usize_str(max_cells),
            )),
        )));
    }

    let num_rows = window.end_row - window.start_row + 1;
    if num_rows.checked_mul(width).is_none_or(|n| n > max_cells) {
        return Err(crate::BoxError::from(Error::App(
            weavon_core::shared::text_owned(weavon_data::concat_slices(&[
                "table (",
                &weavon_data::usize_str(num_rows),
                "x",
                &weavon_data::usize_str(width),
                ") exceeds max_table_cells limit of ",
                &weavon_data::usize_str(max_cells),
            ])),
        )));
    }

    let mut rows = Vec::with_capacity(num_rows);
    for row_idx in window.start_row..=window.end_row {
        let mut cells = Vec::with_capacity(width);
        for col in window.start_col..=window.end_col {
            let value = match window.get((row_idx, col)) {
                Some(el) => decode_sheet_value(
                    &opened.package,
                    el,
                    &opened.ns,
                    &opened.strings,
                    &mut opened.remaining_text,
                )?,
                None => SheetValue::Empty,
            };
            cells.push(value);
        }
        rows.push(cells);
    }

    if range.is_none() {
        while rows
            .last()
            .is_some_and(|r| r.iter().all(|c| matches!(c, SheetValue::Empty)))
        {
            rows.pop();
        }
    }

    Ok(SheetTable {
        rows,
        truncated: window.truncated,
    })
}

pub(super) fn parse_excel_bool(value: &str) -> Option<bool> {
    match value.trim() {
        "1" | "true" | "TRUE" => Some(true),
        "0" | "false" | "FALSE" => Some(false),
        _ => None,
    }
}

fn decode_sheet_value(
    package: &Package<'_>,
    cell: &XmlElement,
    ns: &str,
    strings: &[SharedText],
    remaining_text: &mut u64,
) -> Result<SheetValue> {
    let cell_type = cell.attr_unqualified("t");
    if cell_type == Some("inlineStr") {
        let Some(item) = cell.child(ns, "is") else {
            return Ok(SheetValue::Empty);
        };
        let text = SharedText::new(shared_text(item, ns), false);
        *remaining_text = remaining_text
            .checked_sub(text.bytes)
            .ok_or_else(|| package.error("Cell text exceeds the output limit"))?;
        return Ok(if text.text.is_empty() {
            SheetValue::Empty
        } else {
            SheetValue::String(text.text)
        });
    }

    let value = cell
        .child(ns, "v")
        .map(XmlElement::text)
        .unwrap_or_default();

    if cell_type == Some("b") {
        if let Some(b) = parse_excel_bool(&value) {
            return Ok(SheetValue::Bool(b));
        }
        return Ok(if value.is_empty() {
            SheetValue::Empty
        } else {
            SheetValue::String(value.into_string())
        });
    }

    if cell_type == Some("s") {
        return if let Some(shared) = lookup_shared_string(&value, strings) {
            *remaining_text = remaining_text
                .checked_sub(shared.bytes)
                .ok_or_else(|| package.error("Shared strings exceed the output limit"))?;
            Ok(if shared.text.is_empty() {
                SheetValue::Empty
            } else {
                SheetValue::String(shared.text.clone())
            })
        } else {
            Ok(SheetValue::Empty)
        };
    }

    if value.is_empty() {
        return Ok(SheetValue::Empty);
    }

    let raw = value.into_string();
    *remaining_text = remaining_text
        .checked_sub(raw.len() as u64)
        .ok_or_else(|| package.error("Cell text exceeds the output limit"))?;

    if matches!(cell_type, Some("str" | "e")) {
        return Ok(SheetValue::String(raw));
    }

    if read_double(&raw).is_some() {
        Ok(SheetValue::Number(raw.trim().to_owned()))
    } else {
        Ok(SheetValue::String(raw))
    }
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
        inline_string(package, cell, ns, remaining_text, native)?
    } else if native && cell.attr_unqualified("t") == Some("b") {
        bool_inlines(&value)
    } else {
        read_value(
            package,
            cell,
            &value,
            strings,
            remaining_text,
            native,
            native,
        )?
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
