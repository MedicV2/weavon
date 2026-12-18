use std::collections::HashMap;

use weavon_archive::xml::XmlElement;

use crate::shield::color::{Rgb, parse_css, parse_hex};
use crate::shield::rules::{self, Rule};
use crate::shield::{Sink, Site};

use super::package::{Package, first_part, paragraph_text, relationship_id, union};
use super::pptx::shape_text;

#[derive(Debug, Clone, Copy)]
struct Format {
    hidden: bool,
    background: Rgb,
}

const PLAIN: Format = Format {
    hidden: false,
    background: Rgb::WHITE,
};

/// Tells if a number format code shows no value, as `;;;` does.
fn shows_nothing(code: &str) -> bool {
    let code = code.trim();
    !code.is_empty() && code.split(';').all(|section| section.trim().is_empty())
}

/// Returns the first color that a number format code names, as in
/// `[White]General`.
fn format_color(code: &str) -> Option<Rgb> {
    code.split('[')
        .skip(1)
        .filter_map(|rest| rest.split_once(']').map(|(name, _)| name))
        .find_map(|name| parse_css(&name.to_ascii_lowercase()))
}

fn formats(root: &XmlElement) -> Vec<Format> {
    let codes: HashMap<&str, &str> = root
        .child_local("numFmts")
        .map(|formats| {
            formats
                .children_local("numFmt")
                .filter_map(|format| {
                    Some((
                        format.attr_unqualified("numFmtId")?,
                        format.attr_unqualified("formatCode")?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let fonts: Vec<(f32, Option<Rgb>)> = root
        .child_local("fonts")
        .map(|fonts| {
            fonts
                .children_local("font")
                .map(|font| {
                    let size = font
                        .child_local("sz")
                        .and_then(|size| size.attr_unqualified("val"))
                        .and_then(|size| size.parse().ok())
                        .unwrap_or(11.0);
                    (size, font.child_local("color").and_then(spreadsheet_color))
                })
                .collect()
        })
        .unwrap_or_default();
    let fills: Vec<Option<Rgb>> = root
        .child_local("fills")
        .map(|fills| {
            fills
                .children_local("fill")
                .map(|fill| {
                    let pattern = fill.child_local("patternFill")?;
                    if pattern.attr_unqualified("patternType") != Some("solid") {
                        return None;
                    }
                    pattern.child_local("fgColor").and_then(spreadsheet_color)
                })
                .collect()
        })
        .unwrap_or_default();
    let index = |format: &XmlElement, name: &str| {
        format
            .attr_unqualified(name)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0)
    };
    root.child_local("cellXfs")
        .map(|formats| {
            formats
                .children_local("xf")
                .map(|format| {
                    let code = format
                        .attr_unqualified("numFmtId")
                        .and_then(|id| codes.get(id))
                        .copied()
                        .unwrap_or("");
                    let (size, font_color) = fonts
                        .get(index(format, "fontId"))
                        .copied()
                        .unwrap_or((11.0, None));
                    let background = fills
                        .get(index(format, "fillId"))
                        .copied()
                        .flatten()
                        .unwrap_or(Rgb::WHITE);
                    let color = format_color(code).or(font_color);
                    Format {
                        hidden: shows_nothing(code)
                            || size <= 1.5
                            || color.is_some_and(|color| color.hides_on(background)),
                        background,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn spreadsheet_color(element: &XmlElement) -> Option<Rgb> {
    if let Some(rgb) = element.attr_unqualified("rgb") {
        return parse_hex(rgb);
    }
    let white = Some(Rgb::WHITE);
    let black = Some(Rgb::new(0.0, 0.0, 0.0));
    match (
        element.attr_unqualified("theme"),
        element.attr_unqualified("indexed"),
    ) {
        (Some("0"), _) | (_, Some("1" | "9")) => white,
        (Some("1"), _) | (_, Some("0" | "8")) => black,
        _ => None,
    }
}

struct Run {
    text: String,
    color: Option<Rgb>,
    size: Option<f32>,
    /// A phonetic run, which a spreadsheet shows only when the reader asks
    /// for the phonetic guide.
    phonetic: bool,
}

impl Run {
    fn hides_on(&self, background: Rgb) -> bool {
        self.phonetic
            || self.size.is_some_and(|size| size <= 1.5)
            || self.color.is_some_and(|color| color.hides_on(background))
    }
}

fn runs(item: &XmlElement) -> Vec<Run> {
    let mut out = Vec::new();
    for child in item.elements() {
        let text = |element: &XmlElement| {
            element
                .children_local("t")
                .map(|text| text.text().to_string())
                .collect::<String>()
        };
        weavon_ast::match_name! { child.name.local.as_str(),
            "t" => out.push(Run {
                text: child.text().to_string(),
                color: None,
                size: None,
                phonetic: false,
            }),
            "r" => {
                let properties = child.child_local("rPr");
                out.push(Run {
                    text: text(child),
                    color: properties
                        .and_then(|properties| properties.child_local("color"))
                        .and_then(spreadsheet_color),
                    size: properties
                        .and_then(|properties| properties.child_local("sz"))
                        .and_then(|size| size.attr_unqualified("val"))
                        .and_then(|size| size.parse().ok()),
                    phonetic: false,
                });
            },
            "rPh" => out.push(Run {
                text: text(child),
                color: None,
                size: None,
                phonetic: true,
            }),
            _ => {}
        }
    }
    out
}

fn cell(reference: &str) -> Option<(u32, &str)> {
    let letters = reference
        .chars()
        .take_while(char::is_ascii_uppercase)
        .count();
    let (column, row) = reference.split_at(letters);
    if letters == 0 || row.is_empty() || !row.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let number = column.bytes().fold(0u32, |total, letter| {
        total
            .saturating_mul(26)
            .saturating_add(u32::from(letter - b'A' + 1))
    });
    Some((number, row))
}

struct Sheet<'a> {
    name: &'a str,
    part: &'a str,
    hidden: bool,
    formats: &'a [Format],
    shared: &'a [Vec<Run>],
}

pub(super) fn scan(
    sink: &mut Sink<'_>,
    package: &mut Package<'_>,
    main: &str,
    workbook: &XmlElement,
) {
    let formats = first_part(sink, package, main, "styles", "xl/styles.xml")
        .and_then(|name| package.xml(sink, &name))
        .map(|root| formats(&root))
        .unwrap_or_default();
    let shared: Vec<Vec<Run>> =
        first_part(sink, package, main, "sharedStrings", "xl/sharedStrings.xml")
            .and_then(|name| package.xml(sink, &name))
            .map(|root| root.children_local("si").map(runs).collect())
            .unwrap_or_default();
    let relationships = package.relationships(sink, main);
    if let Some(names) = workbook.child_local("definedNames") {
        for name in names.children_local("definedName") {
            let text = name.text();
            if text.chars().any(char::is_alphabetic) {
                sink.hidden(rules::OFFICE_ATTR, &Site::part(main), &text);
            }
        }
    }
    let mut comments = Vec::new();
    let mut drawings = Vec::new();
    let sheets = workbook.child_local("sheets");
    for sheet in sheets
        .iter()
        .flat_map(|sheets| sheets.children_local("sheet"))
    {
        let Some(target) = relationship_id(sheet)
            .and_then(|id| {
                relationships
                    .iter()
                    .find(|relationship| relationship.id == id)
            })
            .map(|relationship| relationship.target.clone())
        else {
            continue;
        };
        if !package.has(&target) {
            continue;
        }
        for relationship in package.relationships(sink, &target) {
            if relationship.is("comments") || relationship.is("threadedComment") {
                union(&mut comments, [relationship.target]);
            } else if relationship.is("drawing") {
                union(&mut drawings, [relationship.target]);
            }
        }
        let Some(root) = package.xml(sink, &target) else {
            continue;
        };
        let sheet = Sheet {
            name: sheet.attr_unqualified("name").unwrap_or("Sheet"),
            part: &target,
            hidden: sheet
                .attr_unqualified("state")
                .is_some_and(|state| matches!(state, "hidden" | "veryHidden")),
            formats: &formats,
            shared: &shared,
        };
        sheet.scan(sink, &root);
    }
    union(&mut comments, package.names("xl/comments", ".xml"));
    union(&mut comments, package.names("xl/threadedComments/", ".xml"));
    union(&mut drawings, package.names("xl/drawings/drawing", ".xml"));
    for name in comments {
        if package.has(&name)
            && let Some(root) = package.xml(sink, &name)
        {
            let text = paragraph_text(&root);
            if text.chars().any(char::is_alphanumeric) {
                sink.hidden(rules::OFFICE_COMMENT, &Site::part(name.as_str()), &text);
            }
        }
    }
    for name in drawings {
        if package.has(&name)
            && let Some(root) = package.xml(sink, &name)
        {
            drawing(sink, &Site::part(name.as_str()), &root);
        }
    }
}

fn drawing(sink: &mut Sink<'_>, site: &Site, root: &XmlElement) {
    let mut stack = vec![root];
    while let Some(element) = stack.pop() {
        weavon_ast::match_name! { element.name.local.as_str(),
            "cNvPr" => {
                for attribute in ["descr", "title"] {
                    if let Some(text) = element.attr_unqualified(attribute) {
                        sink.hidden(rules::OFFICE_ATTR, site, text);
                    }
                }
            },
            "sp" => {
                let (visible, hidden) = shape_text(element);
                if visible.chars().any(char::is_alphanumeric) {
                    sink.visible(site, &visible);
                }
                if hidden.chars().any(char::is_alphanumeric) {
                    sink.hidden(rules::OFFICE_HIDDEN, site, &hidden);
                }
                stack.extend(
                    element
                        .elements()
                        .filter(|child| child.name.local != "txBody"),
                );
            },
            "txBody" => {
                let text = paragraph_text(element);
                if text.chars().any(char::is_alphanumeric) {
                    sink.visible(site, &text);
                }
            },
            _ => stack.extend(element.elements()),
        }
    }
}

impl Sheet<'_> {
    fn scan(&self, sink: &mut Sink<'_>, root: &XmlElement) {
        let mut hidden_columns: Vec<(u32, u32)> = Vec::new();
        for column in root
            .child_local("cols")
            .iter()
            .flat_map(|cols| cols.children_local("col"))
        {
            let hidden = column
                .attr_unqualified("hidden")
                .is_some_and(|hidden| matches!(hidden, "1" | "true"))
                || column
                    .attr_unqualified("width")
                    .and_then(|width| width.parse::<f32>().ok())
                    .is_some_and(|width| width <= 0.1);
            let bound = |name: &str| {
                column
                    .attr_unqualified(name)
                    .and_then(|value| value.parse().ok())
            };
            if let (true, Some(min), Some(max)) = (hidden, bound("min"), bound("max"))
                && min <= max
            {
                hidden_columns.push((min, max));
            }
        }
        hidden_columns.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(hidden_columns.len());
        for (min, max) in hidden_columns {
            match merged.last_mut() {
                Some(last) if min <= last.1.saturating_add(1) => last.1 = last.1.max(max),
                _ => merged.push((min, max)),
            }
        }
        let rows = root.child_local("sheetData");
        for row in rows.iter().flat_map(|data| data.children_local("row")) {
            let row_hidden = row
                .attr_unqualified("hidden")
                .is_some_and(|hidden| matches!(hidden, "1" | "true"))
                || row
                    .attr_unqualified("ht")
                    .and_then(|height| height.parse::<f32>().ok())
                    .is_some_and(|height| height <= 0.5);
            let mut visible = Line::default();
            let mut styled = Line::default();
            let mut part_hidden = Line::default();
            for cell_element in row.children_local("c") {
                let reference = cell_element.attr_unqualified("r").unwrap_or("");
                let column = cell(reference).map_or(0, |(column, _)| column);
                if let Some(formula) = cell_element.child_local("f") {
                    let formula = formula.text();
                    if formula.chars().any(char::is_alphabetic) {
                        sink.hidden(
                            rules::OFFICE_ATTR,
                            &self.site(reference, reference),
                            &formula,
                        );
                    }
                }
                let format = cell_element
                    .attr_unqualified("s")
                    .and_then(|style| style.parse::<usize>().ok())
                    .and_then(|style| self.formats.get(style))
                    .copied()
                    .unwrap_or(PLAIN);
                let Some((shown, hidden)) = self.value(cell_element, format.background) else {
                    continue;
                };
                let next = merged.partition_point(|&(_, max)| max < column);
                let column_hidden = merged.get(next).is_some_and(|&(min, _)| min <= column);
                if self.hidden || row_hidden || column_hidden {
                    part_hidden.add(reference, &shown);
                    part_hidden.add(reference, &hidden);
                } else if format.hidden {
                    styled.add(reference, &shown);
                    styled.add(reference, &hidden);
                } else {
                    visible.add(reference, &shown);
                    styled.add(reference, &hidden);
                }
            }
            self.flush(sink, &visible, None);
            self.flush(sink, &styled, Some(rules::OFFICE_HIDDEN));
            self.flush(sink, &part_hidden, Some(rules::OFFICE_HIDDEN_PART));
        }
    }

    /// Returns the shown text and the hidden text of a cell.
    fn value(&self, cell: &XmlElement, background: Rgb) -> Option<(String, String)> {
        let split = |runs: &[Run]| {
            let mut shown = String::new();
            let mut hidden = String::new();
            for run in runs {
                let target = if run.hides_on(background) {
                    &mut hidden
                } else {
                    &mut shown
                };
                target.push_str(&run.text);
            }
            (shown, hidden)
        };
        let (shown, hidden) = match cell.attr_unqualified("t") {
            Some("s") => {
                let index = cell.child_local("v")?.text().trim().parse::<usize>().ok()?;
                split(self.shared.get(index)?)
            }
            Some("inlineStr") => split(&runs(cell.child_local("is")?)),
            Some("str") => (cell.child_local("v")?.text().to_string(), String::new()),
            _ => return None,
        };
        (shown.chars().any(char::is_alphanumeric) || hidden.chars().any(char::is_alphanumeric))
            .then_some((shown, hidden))
    }

    fn site(&self, first: &str, last: &str) -> Site {
        let locator = (cell(first).is_some() && cell(last).is_some())
            .then(|| format!("{}/{first}:{last}", self.name));
        Site::part(self.part).with_locator(locator)
    }

    fn flush(&self, sink: &mut Sink<'_>, line: &Line, rule: Option<Rule>) {
        if line.text.is_empty() {
            return;
        }
        let site = self.site(&line.first, &line.last);
        match rule {
            Some(rule) => sink.hidden(rule, &site, &line.text),
            None => sink.visible(&site, &line.text),
        }
    }
}

#[derive(Default)]
struct Line {
    first: String,
    last: String,
    text: String,
}

impl Line {
    fn add(&mut self, reference: &str, text: &str) {
        if !text.chars().any(char::is_alphanumeric) {
            return;
        }
        if self.text.is_empty() {
            reference.clone_into(&mut self.first);
        } else {
            self.text.push('\t');
        }
        reference.clone_into(&mut self.last);
        self.text.push_str(text);
    }
}
