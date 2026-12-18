use crate::CrateResult as Result;
use weavon_archive::xml::XmlElement;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, ListAttributes, Row, Table,
    TableBody, TableFoot, TableHead,
};
use weavon_core::Error;

use super::{Converter, RawBlock, is_ignored_container, merge_raw_blocks};
use crate::ns::{TABLE, TEXT, XML, is_el};
use crate::reader::styles::ListLevelKind;

impl<'a, 'b> Converter<'a, 'b> {
    pub(super) fn convert_list(
        &mut self,
        el: &XmlElement,
        inherited_style: Option<&str>,
        level: usize,
        depth: usize,
    ) -> Result<Vec<Block>> {
        self.check_depth(depth)?;
        let style_name = el.attr(TEXT, "style-name").or(inherited_style);
        let xml_id = el.attr(XML, "id");
        let continue_numbering = el
            .attr(TEXT, "continue-numbering")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let continue_list = el.attr(TEXT, "continue-list");
        let level_kind = style_name.and_then(|sn| self.styles.list_level(sn, level));
        let native = self.context.compat_mode().is_native();
        let numbered = matches!(level_kind, Some(ListLevelKind::Number { .. }));
        let mut blocks = Vec::new();
        let mut items = Vec::new();
        for child in el.elements() {
            let header = is_el(child, TEXT, "list-header");
            if !header && !is_el(child, TEXT, "list-item") {
                continue;
            }
            let item = self.convert_list_item(child, style_name, level, depth + 1)?;
            if native && header {
                blocks.extend(item.into_iter().map(|block| match block {
                    Block::Plain(inlines) => Block::Para(inlines),
                    other => other,
                }));
                continue;
            }
            // Pandoc ignores `text:start-value` on a list item.
            let reset = if native && numbered {
                child
                    .attr(TEXT, "start-value")
                    .and_then(weavon_data::parse_i64)
                    .filter(|value| *value >= 0)
            } else {
                None
            };
            items.push((reset, item));
        }

        if matches!(level_kind, Some(ListLevelKind::Bullet)) {
            if !items.is_empty() || blocks.is_empty() {
                blocks.push(Block::BulletList(
                    items.into_iter().map(|(_, item)| item).collect(),
                ));
            }
            return Ok(blocks);
        }
        let mut attributes = match level_kind {
            Some(ListLevelKind::Number {
                start,
                style,
                delim,
            }) => ListAttributes {
                start,
                style,
                delim,
            },
            _ => ListAttributes::default(),
        };
        attributes.start = self.resolve_list_start(
            attributes.start,
            style_name,
            level,
            continue_numbering,
            continue_list,
        );
        let mut next = attributes.start;
        let mut run = Vec::new();
        for (reset, item) in items {
            if let Some(start) = reset.filter(|start| *start != next) {
                if !run.is_empty() {
                    blocks.push(Block::ordered_list(attributes, std::mem::take(&mut run)));
                }
                attributes.start = start;
                next = start;
            }
            run.push(item);
            next = next.saturating_add(1);
        }
        if !run.is_empty() || blocks.is_empty() {
            blocks.push(Block::ordered_list(attributes, run));
        }
        self.record_list_next(style_name, xml_id, level, next);
        Ok(blocks)
    }

    fn record_list_next(
        &mut self,
        style_name: Option<&str>,
        xml_id: Option<&str>,
        level: usize,
        next_num: i64,
    ) {
        if let Some(sn) = style_name {
            if let Some((_, val)) = self
                .list_next_by_style
                .iter_mut()
                .find(|((s, l), _)| s == sn && *l == level)
            {
                *val = next_num;
            } else {
                self.list_next_by_style
                    .push(((sn.to_owned(), level), next_num));
            }
        }
        if let Some(id) = xml_id {
            if let Some((_, val)) = self.list_next_by_id.iter_mut().find(|(k, _)| k == id) {
                *val = next_num;
            } else {
                self.list_next_by_id.push((id.to_owned(), next_num));
            }
        }
        if let Some((_, val)) = self.last_list_next.iter_mut().find(|(l, _)| *l == level) {
            *val = next_num;
        } else {
            self.last_list_next.push((level, next_num));
        }
    }

    fn resolve_list_start(
        &self,
        style_start: i64,
        style_name: Option<&str>,
        level: usize,
        continue_numbering: bool,
        continue_list: Option<&str>,
    ) -> i64 {
        if let Some(target_id) = continue_list
            && let Some(&(_, next)) = self.list_next_by_id.iter().find(|(k, _)| k == target_id)
        {
            return next;
        }
        if continue_numbering {
            if let Some(sn) = style_name
                && let Some(&(_, next)) = self
                    .list_next_by_style
                    .iter()
                    .find(|((s, l), _)| s == sn && *l == level)
            {
                return next;
            }
            if style_name.is_none()
                && let Some(&(_, next)) = self.last_list_next.iter().find(|(l, _)| *l == level)
            {
                return next;
            }
        }
        style_start
    }

    fn convert_list_item(
        &mut self,
        item: &XmlElement,
        inherited_style: Option<&str>,
        level: usize,
        depth: usize,
    ) -> Result<Vec<Block>> {
        self.check_depth(depth)?;
        let mut raw_blocks: Vec<RawBlock> = Vec::new();
        for child in item.elements() {
            if is_ignored_container(child) {
                continue;
            }
            if is_el(child, TEXT, "list") {
                let nested = self.convert_list(child, inherited_style, level + 1, depth + 1)?;
                raw_blocks.extend(nested.into_iter().map(RawBlock::Block));
            } else {
                self.convert_block_element(child, depth + 1, &mut raw_blocks)?;
            }
        }
        let mut blocks = merge_raw_blocks(raw_blocks);
        if blocks.len() == 1
            && let Some(Block::Para(_)) = blocks.first()
            && let Block::Para(inlines) = blocks.remove_at(0)
        {
            blocks.push(Block::Plain(inlines));
        }
        Ok(blocks)
    }

    pub(super) fn convert_table(&mut self, table_el: &XmlElement, depth: usize) -> Result<Table> {
        self.check_depth(depth)?;
        let mut head_rows: Vec<Row> = Vec::new();
        let mut body_rows: Vec<Row> = Vec::new();
        let mut max_row_cols: usize = 0;

        for child in table_el.elements() {
            if is_el(child, TABLE, "table-header-rows") {
                for row_el in child.elements() {
                    if is_el(row_el, TABLE, "table-row") {
                        self.push_table_row(row_el, depth + 1, &mut head_rows, &mut max_row_cols)?;
                    }
                }
            } else if is_el(child, TABLE, "table-rows") {
                for row_el in child.elements() {
                    if is_el(row_el, TABLE, "table-row") {
                        self.push_table_row(row_el, depth + 1, &mut body_rows, &mut max_row_cols)?;
                    }
                }
            } else if is_el(child, TABLE, "table-row") {
                self.push_table_row(child, depth + 1, &mut body_rows, &mut max_row_cols)?;
            }
        }

        self.fit_table_rows(&mut head_rows, max_row_cols)?;
        self.fit_table_rows(&mut body_rows, max_row_cols)?;
        let col_specs = vec![
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            };
            max_row_cols
        ];

        let bodies = vec![TableBody {
            body: body_rows,
            ..TableBody::default()
        }];

        Ok(Table {
            attr: Attr::default(),
            caption: Caption {
                short: None,
                long: Vec::new(),
            },
            col_specs,
            head: TableHead {
                attr: Attr::default(),
                rows: head_rows,
            },
            bodies,
            foot: TableFoot {
                attr: Attr::default(),
                rows: Vec::new(),
            },
        })
    }

    // Fit the rows to the width calculated from their declared column spans.
    // Count row spans within each section, with a limit at the last row.
    fn fit_table_rows(&mut self, rows: &mut [Row], width: usize) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut occupied_until = vec![0; width];
        let row_count = rows.len();
        for (index, row) in rows.iter_mut().enumerate() {
            let mut cells = std::mem::take(&mut row.cells).into_iter();
            let mut column = 0;
            while column < width {
                if occupied_until.copy_at(column) > index {
                    self.charge_table_cells(1)?;
                    column += 1;
                    continue;
                }
                let mut cell = if let Some(cell) = cells.next() {
                    cell
                } else {
                    self.charge_table_cells(1)?;
                    Cell::default()
                };
                let wanted = usize::try_from(cell.col_span).unwrap_or(usize::MAX);
                let free = occupied_until
                    .get(column..)
                    .unwrap_or_default()
                    .iter()
                    .take(wanted)
                    .take_while(|&&end| end <= index)
                    .count();
                let rows_left = i64::try_from(row_count - index).unwrap_or(i64::MAX);
                cell.row_span = cell.row_span.clamp(1, rows_left);
                cell.col_span = i64::try_from(free).unwrap_or(i64::MAX);
                let end = column + free;
                occupied_until
                    .get_mut(column..end)
                    .unwrap_or_default()
                    .fill(index + cell.row_span as usize);
                row.cells.push(cell);
                column = end;
            }
        }
        Ok(())
    }

    fn push_table_row(
        &mut self,
        row_el: &XmlElement,
        depth: usize,
        dest: &mut Vec<Row>,
        max_row_cols: &mut usize,
    ) -> Result<()> {
        let row_repeat = usize::try_from(table_count(row_el, "number-rows-repeated").max(1))
            .unwrap_or(usize::MAX);
        if row_repeat > self.context.limits.max_table_cells {
            return Err(crate::BoxError::from(Error::Parse(
                weavon_core::shared::text_owned(weavon_data::concat4(
                    "ODT table row repeat ",
                    &weavon_data::usize_str(row_repeat),
                    " exceeds limit of ",
                    &weavon_data::usize_str(self.context.limits.max_table_cells),
                )),
            )));
        }

        let (row, row_cols) = self.with_repeat(row_repeat, |converter| {
            converter.charge_table_cells(1)?;
            converter.convert_table_row(row_el, depth)
        })?;
        *max_row_cols = (*max_row_cols).max(row_cols);

        for _ in 1..row_repeat {
            dest.push(row.clone());
        }
        dest.push(row);
        Ok(())
    }

    fn convert_table_row(&mut self, row_el: &XmlElement, depth: usize) -> Result<(Row, usize)> {
        self.check_depth(depth)?;
        let mut cells: Vec<Cell> = Vec::new();
        let mut col_sum: i64 = 0;

        for child in row_el.elements() {
            if is_el(child, TABLE, "table-cell") {
                let repeat = table_count(child, "number-columns-repeated").max(1);
                let col_repeat = usize::try_from(repeat).unwrap_or(usize::MAX);
                let col_span = table_count(child, "number-columns-spanned");
                let span_cost = col_repeat
                    .saturating_mul(usize::try_from(col_span.max(1)).unwrap_or(usize::MAX));
                self.charge_table_cells(span_cost)?;
                col_sum = col_sum.saturating_add(repeat.saturating_mul(col_span));

                let mut blocks = self.with_repeat(col_repeat, |converter| {
                    converter.convert_blocks(child, depth + 1)
                })?;
                if blocks.len() == 1
                    && let Some(Block::Para(_)) = blocks.first()
                    && let Block::Para(inlines) = blocks.remove_at(0)
                {
                    blocks.push(Block::Plain(inlines));
                }

                let cell = Cell {
                    attr: Attr::default(),
                    align: Alignment::AlignDefault,
                    row_span: table_count(child, "number-rows-spanned"),
                    col_span: col_span.max(1),
                    content: blocks,
                };
                for _ in 1..col_repeat {
                    cells.push(cell.clone());
                }
                cells.push(cell);
            }
        }
        Ok((
            Row {
                attr: Attr::default(),
                cells,
            },
            usize::try_from(col_sum.max(0)).unwrap_or(usize::MAX),
        ))
    }
}

fn table_count(el: &XmlElement, attr_name: &str) -> i64 {
    el.attr(TABLE, attr_name)
        .and_then(|raw| raw.trim().parse().ok())
        .unwrap_or(1)
}
