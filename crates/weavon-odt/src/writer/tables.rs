use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Alignment, ColWidth, Row, Table};
use weavon_core::{CaptionPosition, Error};
use weavon_layout::{Doc, text, vcat};

use super::{Renderer, attribute, structure};

impl Renderer<'_> {
    pub(super) fn table(&mut self, table: &Table, depth: usize) -> Result<Doc> {
        self.check_depth(depth)?;
        self.charge_cells(table.col_specs.len())?;
        self.table_count += 1;
        let number = self.table_count;
        let name = weavon_data::prefix_u64("Table", (number) as u64);
        let total_width: f64 = table
            .col_specs
            .iter()
            .filter_map(|col| match col.width {
                ColWidth::ColWidth(width) => Some(width),
                ColWidth::ColWidthDefault => None,
            })
            .sum();
        let width = if total_width > 0.0 && total_width <= 1.0 {
            let percent = (total_width * 100.0).round_ties_even() as u64;
            weavon_data::wrap_u64(" style:rel-width=\"", percent, "%\"")
        } else {
            String::new()
        };
        if self.table_styles.is_empty() {
            let native = self.context.compat_mode().is_native();
            for (cell, shading) in [
                ("TableHeaderRowCell", r##" fo:background-color="#e8f0f4""##),
                ("TableRowCell", ""),
            ] {
                let properties = if native {
                    weavon_data::concat2(
                        "fo:border-bottom=\"0.5pt solid #c3d1db\" fo:padding=\"0.08in\"",
                        shading,
                    )
                } else {
                    r#"fo:border="none""#.to_owned()
                };
                self.table_styles.push(weavon_data::concat5(
                    "<style:style style:name=\"",
                    cell,
                    "\" style:family=\"table-cell\">\n  <style:table-cell-properties ",
                    &properties,
                    " />\n</style:style>",
                ));
            }
        }
        self.table_styles.push(weavon_data::concat5(
            "<style:style style:name=\"",
            &name,
            "\" style:family=\"table\">\n  <style:table-properties table:align=\"center\"",
            &width,
            " />\n</style:style>",
        ));
        let mut content = Vec::new();
        for (index, col) in table.col_specs.iter().enumerate() {
            let column = weavon_data::concat3(&name, ".", &(column_name(index)));
            let start = weavon_data::concat3(
                "<style:style style:name=\"",
                &column,
                "\" style:family=\"table-column\"",
            );
            let style = match col.width {
                ColWidth::ColWidthDefault => weavon_data::concat2(&start, " />"),
                ColWidth::ColWidth(width) => {
                    let width = (width.clamp(0.0, 1.0) * 65535.0) as u32;
                    weavon_data::concat4(
                        &start,
                        ">\n  <style:table-column-properties style:rel-column-width=\"",
                        &weavon_data::u64_str(u64::from(width)),
                        "*\" />\n</style:style>",
                    )
                }
            };
            self.table_styles.push(style);
            content.push(text(weavon_data::concat3(
                "<table:table-column table:style-name=\"",
                &column,
                "\" />",
            )));
        }
        let caption_above = self.options.table_caption_position == CaptionPosition::CaptionAbove;
        let caption = if caption_above {
            self.caption(
                &table.caption,
                "Table",
                "Table",
                &table.attr.id,
                number,
                depth,
            )?
        } else {
            Doc::default()
        };
        let mut styles = Vec::new();
        for head in [true, false] {
            let mut row_styles = Vec::new();
            for col in &table.col_specs {
                let parent = cell_parent(head);
                row_styles.push(match alignment_properties(col.align) {
                    Some(properties) => self.add_paragraph_style(parent, properties),
                    None => parent.to_owned(),
                });
            }
            styles.push(row_styles);
        }
        let mut layout = RowLayout {
            styles,
            occupied: vec![0; table.col_specs.len()],
            index: 0,
        };
        if !table.head.rows.is_empty() {
            let mut rows = Vec::new();
            for row in &table.head.rows {
                rows.push(self.row(row, &mut layout, true, usize::MAX, depth)?);
            }
            content.push(structure("table:table-header-rows", "", vcat(rows)));
        }
        for body in &table.bodies {
            for row in &body.head {
                content.push(self.row(row, &mut layout, false, usize::MAX, depth)?);
            }
            let heads = usize::try_from(body.row_head_columns).unwrap_or_default();
            for row in &body.body {
                content.push(self.row(row, &mut layout, false, heads, depth)?);
            }
        }
        for row in &table.foot.rows {
            content.push(self.row(row, &mut layout, false, 0, depth)?);
        }
        let table_doc = structure(
            "table:table",
            &(attribute("table:name", &name) + &attribute("table:style-name", &name)),
            vcat(content),
        );
        if caption_above {
            Ok(vcat([caption, table_doc]))
        } else {
            Ok(vcat([
                table_doc,
                self.caption(
                    &table.caption,
                    "Table",
                    "Table",
                    &table.attr.id,
                    number,
                    depth,
                )?,
            ]))
        }
    }

    fn charge_cells(&mut self, count: usize) -> Result<()> {
        self.table_cells = self.table_cells.saturating_add(count);
        if self.table_cells > self.context.limits.max_table_cells {
            return Err(crate::BoxError::from(Error::App(
                weavon_core::shared::text_from("The OpenDocument table cell limit was exceeded."),
            )));
        }
        Ok(())
    }

    fn row(
        &mut self,
        row: &Row,
        layout: &mut RowLayout,
        header: bool,
        header_columns: usize,
        depth: usize,
    ) -> Result<Doc> {
        self.charge_cells(row.cells.len().max(1))?;
        let mut column = 0;
        let mut content = Vec::new();
        for cell in &row.cells {
            while layout.covered(column) {
                column += 1;
            }
            let heading = column < header_columns;
            let cell_style = if header {
                "TableHeaderRowCell"
            } else {
                "TableRowCell"
            };
            let parent = layout
                .styles
                .at(usize::from(!heading))
                .get(column)
                .map_or_else(|| cell_parent(heading), String::as_str);
            let style = alignment_properties(cell.align).map_or_else(
                || parent.to_owned(),
                |props| self.paragraph_style(parent, props),
            );
            let mut attrs = attribute("table:style-name", cell_style);
            attrs.push_str(" office:value-type=\"string\"");
            let col_span = usize::try_from(cell.col_span.max(1)).unwrap_or(usize::MAX);
            let row_span = usize::try_from(cell.row_span.max(1)).unwrap_or(usize::MAX);
            self.charge_cells(col_span.saturating_mul(row_span).saturating_sub(1))?;
            if col_span > 1 {
                attrs.push_str(&attribute(
                    "table:number-columns-spanned",
                    &col_span.to_string(),
                ));
            }
            if row_span > 1 {
                attrs.push_str(&attribute(
                    "table:number-rows-spanned",
                    &row_span.to_string(),
                ));
            }
            let value = self.blocks(&cell.content, Some(&style), depth, true)?;
            content.push(structure("table:table-cell", &attrs, value));
            let end = column + col_span;
            if row_span > 1 {
                if layout.occupied.len() < end {
                    layout.occupied.resize(end, 0);
                }
                layout
                    .occupied
                    .get_mut(column..end)
                    .unwrap_or_default()
                    .fill(layout.index + row_span);
            }
            column = end;
        }
        layout.index += 1;
        Ok(structure("table:table-row", "", vcat(content)))
    }
}

struct RowLayout {
    styles: Vec<Vec<String>>,
    occupied: Vec<usize>,
    index: usize,
}

impl RowLayout {
    fn covered(&self, column: usize) -> bool {
        self.occupied
            .get(column)
            .is_some_and(|&end| end > self.index)
    }
}

fn cell_parent(header: bool) -> &'static str {
    if header {
        "Table_20_Heading"
    } else {
        "Table_20_Contents"
    }
}

fn alignment_properties(align: Alignment) -> Option<&'static str> {
    match align {
        Alignment::AlignCenter => {
            Some("fo:text-align=\"center\" style:justify-single-word=\"false\"")
        }
        Alignment::AlignRight => Some("fo:text-align=\"end\" style:justify-single-word=\"false\""),
        Alignment::AlignLeft | Alignment::AlignDefault => None,
    }
}

fn column_name(mut index: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.push(char::from(b'A' + (index % 26) as u8));
        let Some(next) = (index / 26).checked_sub(1) else {
            break;
        };
        index = next;
    }
    name.into_iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_ast::{
        Block, Cell, ColSpec, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, Pandoc,
        TableBody,
    };
    use weavon_core::{Context, WriterOptions};

    #[test]
    fn automatic_styles_follow_document_order_and_reuse_cell_overrides() -> Result<()> {
        let cell = Cell {
            align: Alignment::AlignCenter,
            content: vec![Block::Plain(vec![Inline::Str("cell".into())])],
            ..Cell::default()
        };
        let table = Table {
            col_specs: vec![
                ColSpec {
                    align: Alignment::AlignRight,
                    width: ColWidth::ColWidth(0.5),
                },
                ColSpec {
                    align: Alignment::AlignDefault,
                    width: ColWidth::ColWidthDefault,
                },
            ],
            bodies: vec![TableBody {
                body: vec![
                    Row {
                        cells: vec![cell.clone()],
                        ..Row::default()
                    },
                    Row {
                        cells: vec![cell],
                        ..Row::default()
                    },
                ],
                ..TableBody::default()
            }],
            ..Table::default()
        };
        let doc = Pandoc {
            blocks: vec![
                Block::Table(Box::new(table)),
                Block::ordered_list(
                    ListAttributes {
                        start: 1,
                        style: ListNumberStyle::UpperRoman,
                        delim: ListNumberDelim::Period,
                    },
                    vec![vec![Block::Plain(vec![Inline::Str("item".into())])]],
                ),
            ],
            ..Pandoc::default()
        };
        let xml = super::super::package::write_fodt(
            &doc,
            &WriterOptions::default(),
            &mut Context::pure(),
        )?;
        assert!(xml.contains("style:family=\"table\">\n      <style:table-properties"));
        assert!(
            xml.contains("style:family=\"table-column\">\n      <style:table-column-properties")
        );
        assert!(
            xml.contains(r#"<style:style style:name="Table1.B" style:family="table-column" />"#)
        );
        assert_eq!(xml.matches(r#"fo:text-align="center""#).count(), 1);
        assert_eq!(
            xml.matches(r#"<text:p text:style-name="P3">cell</text:p>"#)
                .count(),
            2
        );
        let names = [
            r#"style:name="P3""#,
            r#"style:name="Table1""#,
            r#"style:name="Pandoc_5f_Numbering_5f_1""#,
        ];
        let positions = names.map(|name| xml.find(name).unwrap_or(usize::MAX));
        assert!(
            positions[0] < positions[1] && positions[1] < positions[2] && positions[2] < xml.len()
        );
        Ok(())
    }
}
