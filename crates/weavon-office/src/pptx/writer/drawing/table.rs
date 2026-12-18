use weavon_ast::{Alignment, Cell, ColWidth, Row};
use weavon_core::Error;

use super::runs::escape_content;
use super::*;

const TABLE_URI: &str = "http://schemas.openxmlformats.org/drawingml/2006/table";

impl<'a, 'b, 'c> Builder<'a, 'b, 'c> {
    pub(super) fn table(
        &mut self,
        table: &'c Table,
        depth: usize,
        area: Bounds,
        slot: usize,
    ) -> Result<String> {
        check_depth(depth, self.state.context.limits.max_nesting_depth)?;
        let (rows, width, real_cells) = table_extent(table)?;
        let height = rows.len();
        if width == 0 || height == 0 {
            return Ok(String::new());
        }
        let area_cells = height.checked_mul(width).ok_or_else(table_limit)?;
        let remaining = self.state.context.limits.max_table_cells - self.state.table_cells;
        if area_cells.saturating_sub(real_cells) > remaining {
            return Err(crate::BoxError::from(table_limit()));
        }
        let has_caption = !table.caption.long.is_empty() || table.caption.short.is_some();
        let native = self.reference.native;
        let imported = self.reference.imported && !native;
        let (mut xml, area, frame) =
            self.table_open_xml(table, area, slot, width, has_caption, imported);
        let row_height = if imported {
            0
        } else {
            (frame.h / height as i64).clamp(1, 381_000)
        };
        let mut grid = TableGrid {
            table,
            depth,
            width,
            height,
            native,
            imported,
            row_height,
            covering: vec![Merge::default(); width],
            has_math: false,
        };
        for (row_index, row) in rows.into_iter().enumerate() {
            self.table_row(&mut grid, &mut xml, row_index, row)?;
        }
        xml.push_str("</a:tbl></a:graphicData></a:graphic></p:graphicFrame>");
        let mut xml = math_shape(xml, grid.has_math);
        if has_caption {
            self.table_caption(&mut xml, table, area, frame, slot, imported)?;
        }
        Ok(xml)
    }

    fn table_open_xml(
        &mut self,
        table: &Table,
        area: Bounds,
        slot: usize,
        width: usize,
        has_caption: bool,
        imported: bool,
    ) -> (String, Bounds, Bounds) {
        const EMU_PER_POINT: i64 = 12_700;
        const CAPTION_HEIGHT: i64 = 40 * EMU_PER_POINT;
        let area = if imported {
            let whole_points = |value| (value / EMU_PER_POINT) * EMU_PER_POINT;
            Bounds {
                x: whole_points(area.x),
                y: whole_points(area.y),
                w: whole_points(area.w).max(1),
                h: whole_points(area.h).max(1),
            }
        } else {
            area
        };
        let frame = if imported && has_caption {
            Bounds {
                h: (area.h - CAPTION_HEIGHT).max(1),
                ..area
            }
        } else if has_caption {
            Bounds {
                h: (area.h * 4 / 5).max(1),
                ..area
            }
        } else {
            area
        };
        let id = self.shape_id();
        let position = frame.transform("p");
        let first = usize::from(!table.head.rows.is_empty());
        let frame_properties = if imported {
            // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses ID 6 for each table frame.
            r#"<p:cNvPr id="6" name="Content Placeholder 5" /><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1" /></p:cNvGraphicFramePr>"#.to_owned()
        } else {
            weavon_data::concat5(
                "<p:cNvPr id=\"",
                &weavon_data::usize_str(id),
                "\" name=\"Table ",
                &weavon_data::usize_str(id),
                "\" /><p:cNvGraphicFramePr />",
            )
        };
        let table_properties = if imported {
            let mut style = String::new();
            escape_content(&self.reference.table_style, &mut style);
            weavon_data::concat5(
                "<a:tblPr firstRow=\"",
                &weavon_data::usize_str(first),
                "\" bandRow=\"1\"><a:tableStyleId>",
                &style,
                "</a:tableStyleId></a:tblPr>",
            )
        } else {
            weavon_data::wrap_u64(
                "<a:tblPr firstRow=\"",
                (first) as u64,
                "\" bandRow=\"1\" />",
            )
        };
        let mut xml = weavon_data::concat_slices(&[
            "<p:graphicFrame><p:nvGraphicFramePr>",
            &frame_properties,
            "<p:nvPr><p:ph idx=\"",
            &weavon_data::usize_str(slot),
            "\" /></p:nvPr></p:nvGraphicFramePr>",
            &position,
            "<a:graphic><a:graphicData uri=\"",
            TABLE_URI,
            "\"><a:tbl>",
            &table_properties,
            "<a:tblGrid>",
        ]);
        let equal = (area.w / width as i64).max(1);
        let custom = table.col_specs.len() == width && table.col_specs.iter().all(|spec| matches!(spec.width, ColWidth::ColWidth(frac) if frac.is_finite() && frac > 0.0 && frac <= 1.0));
        for col in 0..width {
            let width = match table.col_specs.get(col).map(|spec| spec.width) {
                Some(ColWidth::ColWidth(fraction)) if custom => {
                    ((area.w as f64 * fraction) as i64).max(1)
                }
                _ => equal,
            };
            weavon_data::push_wrap_i64(&mut xml, "<a:gridCol w=\"", width, "\" />");
        }
        xml.push_str("</a:tblGrid>");
        (xml, area, frame)
    }

    fn table_row(
        &mut self,
        grid: &mut TableGrid<'c>,
        xml: &mut String,
        row_index: usize,
        row: &'c Row,
    ) -> Result<()> {
        weavon_data::push_wrap_i64(xml, "<a:tr h=\"", grid.row_height, "\">");
        let mut col = 0;
        for cell in &row.cells {
            while col < grid.width && grid.covering.at(col).end > row_index {
                self.merge_cell(xml, grid.covering.copy_at(col), true, grid.native)?;
                col += 1;
            }
            if col == grid.width {
                break;
            }
            col += self.table_cell(grid, xml, row_index, col, cell)?;
        }
        for &merge in grid.covering.get(col..).unwrap_or_default() {
            if grid.native && merge.end > row_index {
                self.merge_cell(xml, merge, true, true)?;
            } else {
                self.padding(xml, 1)?;
            }
        }
        xml.push_str("</a:tr>");
        if xml.len() as u64 > super::super::output_limit(self.state.context) {
            return Err(crate::BoxError::from(crate::app_err(
                "PPTX exceeds the output limit",
            )));
        }
        Ok(())
    }

    fn table_cell(
        &mut self,
        grid: &mut TableGrid<'c>,
        xml: &mut String,
        row_index: usize,
        col: usize,
        cell: &'c Cell,
    ) -> Result<usize> {
        let span = (cell.col_span.max(1) as usize).min(grid.width - col);
        let rowspan = (cell.row_span.max(1) as usize).min(grid.height - row_index);
        for (offset, merge) in grid
            .covering
            .get_mut(col..col + span)
            .unwrap_or_default()
            .iter_mut()
            .enumerate()
        {
            *merge = Merge {
                end: row_index + rowspan,
                cols: span,
                rows: rowspan,
                right: offset != 0,
            };
        }
        let alignment = match cell.align {
            Alignment::AlignDefault => grid
                .table
                .col_specs
                .get(col)
                .map_or(Alignment::AlignDefault, |column| column.align),
            align => align,
        };
        let alignment = match alignment {
            Alignment::AlignLeft => "l",
            Alignment::AlignRight => "r",
            Alignment::AlignCenter => "ctr",
            Alignment::AlignDefault => "",
        };
        xml.push_str("<a:tc");
        if grid.native {
            grid.covering.at(col).attributes(xml, false);
        }
        xml.push_str("><a:txBody><a:bodyPr /><a:lstStyle />");
        let mut notes = Vec::new();
        let paragraphs = flatten_from(
            cell.content.iter(),
            grid.depth,
            false,
            self.state.context.limits.max_nesting_depth,
            &mut notes,
        )?;
        let mut written = false;
        for item in paragraphs {
            if let Item::Paragraph(para) = item {
                let paragraph = self.paragraph(para, alignment, 1600)?;
                grid.has_math |= paragraph.contains("<a14:m>");
                xml.push_str(&paragraph);
                written = true;
            }
        }
        if !written {
            xml.push_str("<a:p />");
        }
        xml.push_str("</a:txBody>");
        if !grid.imported || row_index < grid.table.head.rows.len() {
            xml.push_str("<a:tcPr />");
        }
        xml.push_str("</a:tc>");
        for &merge in grid.covering.get(col + 1..col + span).unwrap_or_default() {
            self.merge_cell(xml, merge, false, grid.native)?;
        }
        Ok(span)
    }

    fn table_caption(
        &mut self,
        xml: &mut String,
        table: &Table,
        area: Bounds,
        frame: Bounds,
        slot: usize,
        imported: bool,
    ) -> Result<()> {
        let caption = table.caption.short.as_ref().map_or_else(
            || stringify_blocks(&table.caption.long),
            |text| stringify(text),
        );
        let bounds = Bounds {
            y: area.y + frame.h,
            h: (area.h - frame.h).max(1),
            ..area
        };
        if imported {
            // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses the group ID 1 for each table caption.
            let position = bounds.transform("a");
            let run = make_run(
                &caption,
                Style {
                    compact: true,
                    ..Style::default()
                },
            );
            {
                weavon_data::push_wrap_u64(
                    xml,
                    "<p:sp><p:nvSpPr><p:cNvPr id=\"1\" name=\"TextBox 3\" /><p:cNvSpPr txBox=\"1\" /><p:nvPr><p:ph idx=\"",
                    (slot) as u64,
                    "\" /></p:nvPr></p:nvSpPr><p:spPr>",
                );
                xml.push_str(&position);
                xml.push_str("<a:prstGeom prst=\"rect\"><a:avLst /></a:prstGeom><a:noFill /></p:spPr><p:txBody><a:bodyPr /><a:lstStyle /><a:p><a:pPr lvl=\"0\" indent=\"0\" marL=\"0\" algn=\"ctr\"><a:buNone /></a:pPr>");
                xml.push_str(&run);
                xml.push_str("</a:p></p:txBody></p:sp>");
            }
        } else {
            let para = self.plain_paragraph(&caption, "ctr", 1400, false)?;
            xml.push_str(&self.text_shape(None, 0, Some(bounds), &para, &[]));
        }
        Ok(())
    }

    fn merge_cell(
        &mut self,
        xml: &mut String,
        merge: Merge,
        below: bool,
        native: bool,
    ) -> Result<()> {
        if !native {
            return self.padding(xml, 1);
        }
        self.charge_cells(1)?;
        xml.push_str("<a:tc");
        merge.attributes(xml, below);
        xml.push_str("><a:txBody><a:bodyPr /><a:lstStyle /><a:p /></a:txBody><a:tcPr /></a:tc>");
        Ok(())
    }

    fn charge_cells(&mut self, count: usize) -> Result<()> {
        self.state.table_cells = self
            .state
            .table_cells
            .checked_add(count)
            .filter(|total| *total <= self.state.context.limits.max_table_cells)
            .ok_or_else(table_limit)?;
        Ok(())
    }

    fn padding(&mut self, xml: &mut String, count: usize) -> Result<()> {
        self.charge_cells(count)?;
        for _ in 0..count {
            xml.push_str(
                "<a:tc><a:txBody><a:bodyPr /><a:lstStyle /><a:p /></a:txBody><a:tcPr /></a:tc>",
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Merge {
    end: usize,
    cols: usize,
    rows: usize,
    right: bool,
}

impl Merge {
    fn attributes(self, xml: &mut String, below: bool) {
        if self.cols > 1 && !self.right {
            weavon_data::push_wrap_u64(xml, " gridSpan=\"", (self.cols) as u64, "\"");
        }
        if self.rows > 1 && !below {
            weavon_data::push_wrap_u64(xml, " rowSpan=\"", (self.rows) as u64, "\"");
        }
        if self.right {
            xml.push_str(r#" hMerge="1""#);
        }
        if below {
            xml.push_str(r#" vMerge="1""#);
        }
    }
}

fn table_extent(table: &Table) -> Result<(Vec<&Row>, usize, usize)> {
    let mut rows: Vec<&Row> = Vec::new();
    rows.extend(&table.head.rows);
    for body in &table.bodies {
        rows.extend(&body.head);
        rows.extend(&body.body);
    }
    rows.extend(&table.foot.rows);
    let mut width = table.col_specs.len();
    let mut real_cells = 0usize;
    for row in &rows {
        real_cells += row.cells.len();
        let mut row_w = 0usize;
        for cell in &row.cells {
            let span = usize::try_from(cell.col_span.max(1))
                .ok()
                .and_then(|s| row_w.checked_add(s))
                .ok_or_else(|| crate::app_err("Table exceeds the cell limit"))?;
            row_w = span;
        }
        width = width.max(row_w);
    }
    Ok((rows, width, real_cells))
}

struct TableGrid<'c> {
    table: &'c Table,
    depth: usize,
    width: usize,
    height: usize,
    native: bool,
    imported: bool,
    row_height: i64,
    covering: Vec<Merge>,
    has_math: bool,
}

fn table_limit() -> Error {
    crate::app_err("Table exceeds the cell limit")
}
