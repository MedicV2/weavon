use super::*;

pub(super) fn table_parts(text: &str) -> Option<Vec<(usize, &str)>> {
    let body = text.trim_end().strip_prefix('|')?;
    let mut out = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    let mut ticks = 0;
    let mut cursor = 0;
    while cursor < body.len() {
        let byte = body.as_bytes()[cursor];
        if escaped {
            escaped = false;
        } else if byte == b'`' {
            let count = body
                .get(cursor..)
                .unwrap_or_default()
                .bytes()
                .take_while(|b| *b == b'`')
                .count();
            if ticks == 0 {
                ticks = count;
            } else if ticks == count {
                ticks = 0;
            }
            cursor += count;
            continue;
        } else if byte == b'\\' && ticks == 0 {
            escaped = true;
        } else if byte == b'|' && ticks == 0 {
            out.push((start + 1, body.get(start..cursor).unwrap_or_default()));
            start = cursor + 1;
        }
        cursor += 1;
    }
    if start == body.len() && !out.is_empty() {
        Some(out)
    } else {
        None
    }
}

fn alignment(text: &str) -> Option<Alignment> {
    let lines = text.trim_matches(':');
    if lines.is_empty() || !lines.bytes().all(|b| b == b'-') {
        return None;
    }
    Some(match (text.starts_with(':'), text.ends_with(':')) {
        (true, true) => Alignment::AlignCenter,
        (true, false) => Alignment::AlignLeft,
        (false, true) => Alignment::AlignRight,
        (false, false) => Alignment::AlignDefault,
    })
}

impl<'s> State<'_, 's> {
    pub(super) fn table(
        &mut self,
        lines: &[Line<'s>],
        start: usize,
        depth: usize,
    ) -> Result<(Table, usize)> {
        let mut table = Table::default();
        let mut cursor = start;
        let mut rows: Vec<Row> = Vec::new();
        while let Some(line) = lines.get(cursor).map(|line| line.trim()) {
            let Some(parts) = table_parts(line.text) else {
                break;
            };
            self.table_cells = self
                .table_cells
                .checked_sub(parts.len())
                .ok_or_else(size_error)?;
            let mut alignments = Some(Vec::with_capacity(parts.len()));
            for (_, part) in &parts {
                let Some(a) = alignment(part.trim()) else {
                    alignments = None;
                    break;
                };
                if let Some(vec) = &mut alignments {
                    vec.push(a);
                }
            }
            if let Some(alignments) = alignments {
                if table.col_specs.is_empty()
                    || table
                        .col_specs
                        .iter()
                        .all(|spec| spec.align == Alignment::AlignDefault)
                {
                    table.col_specs = alignments
                        .iter()
                        .map(|&align| ColSpec {
                            align,
                            ..ColSpec::default()
                        })
                        .collect();
                }
                if let Some(mut head) = rows.pop() {
                    for (cell, align) in head.cells.iter_mut().zip(&alignments) {
                        cell.align = *align;
                    }
                    if table.head.rows.is_empty() && rows.is_empty() && table.bodies.is_empty() {
                        table.head.rows.push(head);
                    } else {
                        if !rows.is_empty() {
                            table.bodies.push(TableBody {
                                body: std::mem::take(&mut rows),
                                ..TableBody::default()
                            });
                        }
                        table.bodies.push(TableBody {
                            head: vec![head],
                            ..TableBody::default()
                        });
                    }
                }
            } else {
                if table.col_specs.len() < parts.len() {
                    table.col_specs.resize(parts.len(), ColSpec::default());
                }
                let mut previous = 0;
                let mut column = line.column;
                let mut cells = Vec::with_capacity(parts.len());
                for (index, (start, part)) in parts.into_iter().enumerate() {
                    let trimmed = part.trim_start();
                    let offset = start + part.len() - trimmed.len();
                    column += weavon_core::shared::str_range(line.text, previous, offset)
                        .chars()
                        .count();
                    previous = offset;
                    let cell = Line {
                        text: trimmed,
                        column,
                        ..line
                    };
                    cells.push(Cell {
                        align: table.col_specs.at(index).align,
                        content: vec![Block::Plain(self.inline_content(
                            &[cell],
                            depth + 1,
                            true,
                        )?)],
                        ..Cell::default()
                    });
                }
                rows.push(Row {
                    cells,
                    ..Row::default()
                });
            }
            cursor += 1;
        }
        if let Some(body) = table.bodies.last_mut().filter(|body| !body.head.is_empty()) {
            body.body = rows;
        } else {
            table.bodies.push(TableBody {
                body: rows,
                ..TableBody::default()
            });
        }
        let cap_start = cursor
            + usize::from(
                lines
                    .get(cursor)
                    .is_some_and(|line| line.text.trim().is_empty()),
            );
        if let Some(line) = lines.get(cap_start).map(|line| line.trim())
            && line.text.starts_with("^ ")
        {
            cursor = cap_start + 1;
            let mut caption = vec![line.tail(2)];
            while let Some(next) = lines.get(cursor).map(|line| line.trim()) {
                if next.text.is_empty() || block_start(next.text) {
                    break;
                }
                caption.push(next);
                cursor += 1;
            }
            table
                .caption
                .long
                .push(Block::Plain(self.inline_lines(&caption, depth + 1)?));
        }
        Ok((table, cursor))
    }
}
