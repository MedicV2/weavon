use super::*;
use weavon_ast::slicing::SliceExt as _;

impl<'a> Evaluator<'a, '_> {
    pub(super) fn table(
        &mut self,
        element: &Element<'a>,
        cols: Option<Value<'a>>,
        align: Option<Value<'a>>,
        depth: usize,
        pos: usize,
    ) -> Result<Table> {
        let count = match &cols {
            Some(Value::Array(widths)) => widths.len(),
            Some(value) => value.number().unwrap_or(1.) as usize,
            None => 1,
        }
        .max(1);
        let mut body = Vec::new();
        let mut head = Vec::new();
        let mut foot = Vec::new();
        for value in &element.pos {
            if let Value::Element(item) = value
                && let Some((_, name)) = item.name.split_once('.')
            {
                weavon_ast::match_name! { name,
                    "header" => {
                        head.extend(item.pos.iter().cloned());
                        continue;
                    },
                    "footer" => {
                        foot.extend(item.pos.iter().cloned());
                        continue;
                    },
                    "hline" | "vline" => continue,
                    _ => {}
                }
            }
            body.push(value.clone());
        }
        let limit = self.context.limits.max_table_cells;
        let real_cells = head
            .len()
            .saturating_add(body.len())
            .saturating_add(foot.len());
        let extra_columns = count.saturating_sub(real_cells);
        if real_cells > 0 && extra_columns > limit {
            return Err(crate::BoxError::from(
                self.fail(pos, "The Typst table exceeds the cell limit."),
            ));
        }
        self.spend(
            extra_columns.saturating_mul(std::mem::size_of::<ColSpec>()),
            pos,
        )?;
        let mut specs = vec![ColSpec::default(); count];
        if let Some(Value::Array(widths)) = cols {
            let total: f64 = widths
                .iter()
                .filter_map(|w| match w {
                    Value::Number(n, "fr") => Some(n),
                    _ => None,
                })
                .sum();
            if total > 0. && widths.iter().all(|w| matches!(w, Value::Number(_, "fr"))) {
                for (col, w) in specs.iter_mut().zip(widths.iter()) {
                    col.width = ColWidth::ColWidth(w.number().unwrap_or(0.) / total);
                }
            }
        }
        if let Some(align) = align {
            if let Value::Array(aligns) = align {
                for (col, value) in specs.iter_mut().zip(aligns.iter()) {
                    col.align = alignment(&self.text(value, pos)?);
                }
            } else {
                let align = alignment(&self.text(&align, pos)?);
                for col in &mut specs {
                    col.align = align;
                }
            }
        }
        let mut remaining = limit;
        let mut head = self.table_rows(head, count, 0, &mut remaining, depth, pos)?;
        let mut body = self.table_rows(body, count, head.len(), &mut remaining, depth, pos)?;
        let mut foot = self.table_rows(
            foot,
            count,
            head.len() + body.len(),
            &mut remaining,
            depth,
            pos,
        )?;
        let all_plain = [&head, &body, &foot].iter().all(|sec| {
            sec.iter().all(|row| {
                row.cells
                    .iter()
                    .all(|cell| matches!(cell.content.as_slice(), [] | [Block::Para(_)]))
            })
        });
        if all_plain {
            for sec in [&mut head, &mut body, &mut foot] {
                for row in sec.iter_mut() {
                    for cell in &mut row.cells {
                        if let [Block::Para(xs)] = cell.content.as_mut_slice() {
                            cell.content = vec![Block::Plain(std::mem::take(xs))];
                        }
                    }
                }
            }
        }
        Ok(Table {
            col_specs: specs,
            head: TableHead {
                rows: head,
                ..TableHead::default()
            },
            bodies: vec![TableBody {
                body,
                ..TableBody::default()
            }],
            foot: TableFoot {
                rows: foot,
                ..TableFoot::default()
            },
            ..Table::default()
        })
    }

    fn table_cell(&mut self, value: Value<'a>, origin: usize) -> Result<TableCell<'a>> {
        let Value::Element(cell) = &value else {
            return Ok(TableCell::automatic(value, origin));
        };
        if !matches!(cell.name.as_str(), "table.cell" | "grid.cell") {
            return Ok(TableCell::automatic(value, origin));
        }
        let origin = cell.origin;
        let integer = |key, span: bool| match cell.named.get(key) {
            None => Ok(None),
            Some(Value::Builtin(name)) if !span && name == "auto" => Ok(None),
            Some(Value::Number(n, ""))
                if *n >= f64::from(u8::from(span))
                    && *n < usize::MAX as f64
                    && n.fract() == 0.0 =>
            {
                Ok(Some(*n as usize))
            }
            _ => Err(self.fail(
                origin,
                &weavon_data::concat3("Invalid Typst cell ", key, "."),
            )),
        };
        Ok(TableCell {
            x: integer("x", false)?,
            y: integer("y", false)?,
            width: integer("colspan", true)?.unwrap_or(1),
            height: integer("rowspan", true)?.unwrap_or(1),
            align: match cell.named.get("align") {
                Some(value) => alignment(&self.text(value, origin)?),
                None => Alignment::AlignDefault,
            },
            value: cell.pos.last().cloned().unwrap_or(Value::None),
            origin,
        })
    }

    fn table_rows(
        &mut self,
        items: Vec<Value<'a>>,
        cols: usize,
        top: usize,
        remaining: &mut usize,
        depth: usize,
        pos: usize,
    ) -> Result<Vec<Row>> {
        // Each slot is empty, covered by a span, or the start of a cell.
        const COVERED: usize = usize::MAX;
        let max_rows = remaining.saturating_add(items.len()) / cols;
        let mut slots = Vec::new();
        let mut cells = Vec::with_capacity(items.len());
        for value in items {
            cells.push(self.table_cell(value, pos)?);
        }
        let mut next = 0;
        // Reserve exact positions, then cells with one coordinate, then automatic cells.
        for coordinates in [2, 1, 0] {
            for (index, cell) in cells.iter().enumerate() {
                if usize::from(cell.x.is_some()) + usize::from(cell.y.is_some()) != coordinates {
                    continue;
                }
                let TableCell {
                    x,
                    y,
                    width,
                    height,
                    origin,
                    ..
                } = *cell;
                let too_large = || self.fail(origin, "The Typst table exceeds the cell limit.");
                if width > cols || x.is_some_and(|x| x > cols - width) {
                    return Err(crate::BoxError::from(self.fail(
                        origin,
                        "The Typst cell column and span exceed the table width.",
                    )));
                }
                let last_row = max_rows.checked_sub(height).ok_or_else(too_large)?;
                let y = y
                    .map(|row| {
                        row.checked_sub(top).ok_or_else(|| {
                            self.fail(origin, "The Typst cell row is before its table section.")
                        })
                    })
                    .transpose()?;
                if y.is_some_and(|row| row > last_row) {
                    return Err(crate::BoxError::from(too_large()));
                }
                let limit = (last_row + 1) * cols;
                let (start, end, step) = match (x, y) {
                    (Some(x), Some(y)) => (y * cols + x, y * cols + x + 1, 1),
                    (Some(x), None) => (x, limit, cols),
                    (None, Some(y)) => (y * cols, (y + 1) * cols, 1),
                    (None, None) => (next, limit, 1),
                };
                let mut location = None;
                for slot in (start..end).step_by(step) {
                    if slot % cols > cols - width {
                        continue;
                    }
                    self.work(1, origin)?;
                    let bottom = slot + (height - 1) * cols;
                    let mut free = true;
                    let column = slot % cols;
                    let row = slot / cols;
                    for row in row..(row + height).min(slots.len() / cols) {
                        let offset = row * cols + column;
                        self.work(width.div_ceil(16), origin)?;
                        if slots
                            .get(offset..offset + width)
                            .unwrap_or_default()
                            .iter()
                            .any(|&slot| slot != 0)
                        {
                            free = false;
                            break;
                        }
                    }
                    if free {
                        location = Some((slot, bottom));
                        break;
                    }
                }
                let Some((slot, bottom)) = location else {
                    return Err(if y.is_some() {
                        crate::BoxError::from(
                            self.fail(origin, "The requested Typst cell position is occupied."),
                        )
                    } else {
                        crate::BoxError::from(
                            self.fail(origin, "The Typst table exceeds the cell limit."),
                        )
                    });
                };
                slots.resize(slots.len().max((bottom / cols + 1) * cols), 0);
                for offset in (slot..=bottom).step_by(cols) {
                    slots
                        .get_mut(offset..offset + width)
                        .unwrap_or_default()
                        .fill(COVERED);
                }
                *slots.at_mut(slot) = index + 1;
                if coordinates == 0 {
                    next = slot + width;
                }
            }
        }
        // Source cells already use the input budget. Charge gaps and span extensions here.
        *remaining -= slots.len() - cells.len();
        let mut rows = Vec::with_capacity(slots.len() / cols);
        for slots in slots.chunks_exact(cols) {
            let mut row = Row::default();
            for &slot in slots {
                match slot {
                    COVERED => {}
                    0 => row.cells.push(Cell::default()),
                    _ => {
                        let cell = cells.at_mut(slot - 1);
                        let value = std::mem::replace(&mut cell.value, Value::None);
                        row.cells.push(Cell {
                            content: finish(self.content(value, depth, cell.origin)?),
                            align: cell.align,
                            row_span: cell.height as i64,
                            col_span: cell.width as i64,
                            ..Cell::default()
                        });
                    }
                }
            }
            rows.push(row);
        }
        Ok(rows)
    }
}

struct TableCell<'a> {
    value: Value<'a>,
    x: Option<usize>,
    y: Option<usize>,
    width: usize,
    height: usize,
    align: Alignment,
    origin: usize,
}

impl<'a> TableCell<'a> {
    fn automatic(value: Value<'a>, origin: usize) -> Self {
        Self {
            value,
            x: None,
            y: None,
            width: 1,
            height: 1,
            align: Alignment::AlignDefault,
            origin,
        }
    }
}

fn alignment(text: &str) -> Alignment {
    match text
        .split(" + ")
        .find(|s| weavon_ast::is_name!(*s, "left" | "right" | "center"))
    {
        Some("left") => Alignment::AlignLeft,
        Some("right") => Alignment::AlignRight,
        Some("center") => Alignment::AlignCenter,
        _ => Alignment::AlignDefault,
    }
}
