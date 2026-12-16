use std::collections::{BTreeMap, BTreeSet};

use super::{A, internal_target, rel_attr, rel_kind, table};
use super::{Attr, Block, Cell, Inline, RelIndex, Result, Row, SlideReader, XmlElement};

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

        let mut names = Vec::new();
        let mut categories = BTreeMap::new();
        let mut values = Vec::new();
        let mut indices = BTreeSet::new();
        for series in plot.children_ns(C, "ser") {
            self.context.check_deadline()?;
            let labels = series.child(C, "cat").map(points).unwrap_or_default();
            for (index, label) in labels {
                if categories.entry(index).or_insert_with(|| label.clone()) != &label {
                    return Ok(None);
                }
                indices.insert(index);
            }
            let Some(data) = series.child(C, "val") else {
                return Ok(None);
            };
            let data = points(data);
            indices.extend(data.keys().copied());
            names.push(series.child(C, "tx").map(series_name).unwrap_or_default());
            values.push(data);
        }
        if values.is_empty() || indices.is_empty() {
            return Ok(None);
        }
        let width = names.len() + 1;
        self.used_cells = (indices.len() + 1)
            .checked_mul(width)
            .and_then(|area| self.used_cells.checked_add(area))
            .filter(|total| *total <= self.context.limits.max_table_cells)
            .ok_or_else(|| self.package.error("Chart exceeds the table cell limit"))?;
        let head = row(std::iter::once("").chain(names.iter().map(|name| name.as_str())));
        let rows = indices.into_iter().map(|index| {
            let category = categories.get(&index).map_or("", |text| text.as_str());
            row(std::iter::once(category).chain(
                values
                    .iter()
                    .map(|series| series.get(&index).map_or("", |text| text.as_str())),
            ))
        });
        let mut block = table(width, std::iter::once(head).chain(rows));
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

fn points(element: &XmlElement) -> BTreeMap<u32, weavon_ast::Text> {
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

fn title_text(rich: &XmlElement) -> String {
    rich.children_ns(A, "p")
        .map(|paragraph| {
            paragraph
                .elements()
                .filter_map(|run| run.child(A, "t"))
                .map(XmlElement::text)
                .collect::<Vec<_>>()
                .join("")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn series_name(element: &XmlElement) -> weavon_ast::Text {
    element
        .child(C, "v")
        .map(XmlElement::text)
        .or_else(|| points(element).remove(&0))
        .unwrap_or_default()
}

fn row<'a>(values: impl Iterator<Item = &'a str>) -> Row {
    Row {
        cells: values
            .map(|text| Cell {
                content: plain(text),
                ..Cell::default()
            })
            .collect(),
        ..Row::default()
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
