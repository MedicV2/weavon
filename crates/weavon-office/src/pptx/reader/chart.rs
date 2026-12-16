use super::{A, internal_target, rel_attr, rel_kind, table};
use super::{Attr, Block, Cell, Inline, RelIndex, Result, Row, SlideReader, XmlElement};
use weavon_ast::Text;

pub(super) const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

impl SlideReader<'_, '_> {
    pub(super) fn chart(
        &mut self,
        path: &str,
        rels: &RelIndex,
        reference: &XmlElement,
    ) -> Result<Option<Block>> {
        let Some(part) = rel_attr(reference, "id")
            .and_then(|id| rels.get(id))
            .filter(|rel| rel_kind(rel, "chart"))
            .and_then(|rel| internal_target(path, rel))
        else {
            return Ok(None);
        };
        let doc = self.package.xml(&part)?;
        let Some(chart) = doc.root.child(C, "chart") else {
            return Ok(None);
        };
        let Some(area) = chart.child(C, "plotArea") else {
            return Ok(None);
        };
        let mut plots = area.elements().filter(|plot| {
            plot.name.ns.as_deref() == Some(C) && plot.name.local.ends_with("Chart")
        });
        let Some(plot) = plots.next() else {
            return Ok(None);
        };
        let kind = match (plot.name.local.as_str(), plots.next()) {
            ("barChart", None) => "bar",
            ("lineChart", None) => "line",
            ("pieChart", None) => "pie",
            _ => return Ok(None),
        };

        let mut names = vec![cell("")];
        let mut categories = Vec::new();
        let mut values = Vec::new();
        let mut indices = Vec::new();
        for series in plot.children_ns(C, "ser") {
            self.context.check_deadline()?;
            if let Some(labels) = series.child(C, "cat") {
                categories.extend(points(labels));
            }
            let Some(data) = series.child(C, "val") else {
                return Ok(None);
            };
            let mut data = points(data);
            data.sort_unstable_by_key(|point| point.0);
            indices.extend(data.iter().map(|point| point.0));
            let name = series.child(C, "tx").map(series_name).unwrap_or_default();
            names.push(cell(&name));
            values.push(data);
        }
        categories.sort_unstable_by_key(|point| point.0);
        if categories
            .windows(2)
            .any(|p| p[0].0 == p[1].0 && p[0].1 != p[1].1)
        {
            return Ok(None);
        }
        indices.extend(categories.iter().map(|point| point.0));
        indices.sort_unstable();
        indices.dedup();
        if values.is_empty() || indices.is_empty() {
            return Ok(None);
        }
        let width = names.len();
        self.used_cells = (indices.len() + 1)
            .checked_mul(width)
            .and_then(|area| self.used_cells.checked_add(area))
            .filter(|total| *total <= self.context.limits.max_table_cells)
            .ok_or_else(|| self.package.error("Chart exceeds the table cell limit"))?;
        let mut rows = vec![Row {
            cells: names,
            ..Row::default()
        }];
        for index in indices {
            let mut cells = Vec::with_capacity(width);
            cells.push(cell(point_text(&categories, index)));
            for series in &values {
                cells.push(cell(point_text(series, index)));
            }
            rows.push(Row {
                cells,
                ..Row::default()
            });
        }
        let mut block = table(width, rows);
        if let Block::Table(table) = &mut block
            && let Some(title) = chart
                .child(C, "title")
                .and_then(|title| title.child(C, "tx"))
        {
            let title = title
                .child(C, "rich")
                .map(title_text)
                .unwrap_or_else(|| series_name(title).to_string());
            if !title.is_empty() {
                table.caption.long = plain(&title);
            }
        }
        Ok(Some(Block::div(
            Attr::new("", vec!["chart".into()], vec![("type".into(), kind.into())]),
            vec![block],
        )))
    }
}

fn points(element: &XmlElement) -> Vec<(u32, Text)> {
    let source = element
        .child(C, "strRef")
        .and_then(|reference| reference.child(C, "strCache"))
        .or_else(|| {
            element
                .child(C, "numRef")
                .and_then(|reference| reference.child(C, "numCache"))
        })
        .or_else(|| element.child(C, "strLit"))
        .or_else(|| element.child(C, "numLit"));
    source
        .into_iter()
        .flat_map(|source| source.children_ns(C, "pt"))
        .filter_map(|point| {
            let index = point
                .attr_unqualified("idx")
                .and_then(weavon_data::parse_u32)?;
            Some((index, point.child(C, "v")?.text()))
        })
        .collect()
}

fn point_text(points: &[(u32, Text)], index: u32) -> &str {
    points
        .binary_search_by_key(&index, |point| point.0)
        .map_or("", |found| points[found].1.as_str())
}

fn title_text(rich: &XmlElement) -> String {
    let mut title = String::new();
    for (index, paragraph) in rich.children_ns(A, "p").enumerate() {
        if index != 0 {
            title.push(' ');
        }
        for run in paragraph.elements() {
            if let Some(text) = run.child(A, "t") {
                title.push_str(&text.text());
            }
        }
    }
    title
}

fn series_name(element: &XmlElement) -> Text {
    if let Some(value) = element.child(C, "v") {
        return value.text();
    }
    points(element)
        .into_iter()
        .find(|(index, _)| *index == 0)
        .map_or_else(Text::default, |(_, text)| text)
}

fn cell(text: &str) -> Cell {
    Cell {
        content: plain(text),
        ..Cell::default()
    }
}

fn plain(text: &str) -> Vec<Block> {
    let mut inlines = Vec::new();
    for word in text.split_whitespace() {
        if !inlines.is_empty() {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str(word.into()));
    }
    vec![Block::Plain(inlines)]
}
