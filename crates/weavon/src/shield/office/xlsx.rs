use weavon_archive::xml::XmlElement;
use weavon_ast::SortCold as _;

use crate::shield::color::{Rgb, parse_css, parse_hex};
use crate::shield::rules::{self, Rule};
use crate::shield::{Sink, Site};

use super::package::{
    Package, PartKind, alternative_text, check_part, children, first_part, has_text,
    paragraph_text, parts, report, target_of,
};
use super::pptx::shape_text;
use super::style::TINY_POINTS;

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
    let mut codes = Vec::new();
    for format in children(root, "numFmts", "numFmt") {
        if let (Some(id), Some(code)) = (
            format.attr_unqualified("numFmtId"),
            format.attr_unqualified("formatCode"),
        ) {
            codes.push((id, code));
        }
    }
    codes.sort_cold_by_key(|&(id, _)| id);
    let mut fonts = Vec::new();
    for font in children(root, "fonts", "font") {
        fonts.push(font_style(font));
    }
    let mut fills = Vec::new();
    for fill in children(root, "fills", "fill") {
        let color = fill
            .child_local("patternFill")
            .filter(|pattern| pattern.attr_unqualified("patternType") == Some("solid"))
            .and_then(|pattern| pattern.child_local("fgColor"))
            .and_then(spreadsheet_color);
        fills.push(color);
    }
    let mut styles = Vec::new();
    for format in children(root, "cellXfs", "xf") {
        let index = |name| {
            format
                .attr_unqualified(name)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
        };
        let code = format
            .attr_unqualified("numFmtId")
            .and_then(|id| {
                let end = codes.partition_point(|&(key, _)| key <= id);
                let &(key, code) = codes.get(end.checked_sub(1)?)?;
                (key == id).then_some(code)
            })
            .unwrap_or("");
        let (size, font_color) = fonts.get(index("fontId")).copied().unwrap_or_default();
        let background = fills
            .get(index("fillId"))
            .copied()
            .flatten()
            .unwrap_or(Rgb::WHITE);
        let color = format_color(code).or(font_color);
        styles.push(Format {
            hidden: shows_nothing(code)
                || size.is_some_and(|size| size <= TINY_POINTS)
                || color.is_some_and(|color| color.hides_on(background)),
            background,
        });
    }
    styles
}

fn font_style(font: &XmlElement) -> (Option<f32>, Option<Rgb>) {
    let size = font
        .child_local("sz")
        .and_then(|size| size.attr_unqualified("val"))
        .and_then(|size| size.parse().ok());
    (size, font.child_local("color").and_then(spreadsheet_color))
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
            || self.size.is_some_and(|size| size <= TINY_POINTS)
            || self.color.is_some_and(|color| color.hides_on(background))
    }
}

fn runs(item: &XmlElement) -> Vec<Run> {
    let mut out = Vec::new();
    for child in item.elements() {
        let mut text = String::new();
        let mut style = None;
        let name = child.name.local.as_str();
        match name {
            "t" => text.push_str(&child.text()),
            "r" | "rPh" => {
                for part in child.children_local("t") {
                    text.push_str(&part.text());
                }
                if name == "r" {
                    style = child.child_local("rPr").map(font_style);
                }
            }
            _ => continue,
        }
        let (size, color) = style.unwrap_or_default();
        out.push(Run {
            text,
            size,
            color,
            phonetic: name == "rPh",
        });
    }
    out
}

fn column_number(reference: &str) -> Option<u32> {
    let letters = reference.bytes().take_while(u8::is_ascii_uppercase).count();
    let (column, row) = reference.split_at(letters);
    if letters == 0 || row.is_empty() || !row.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let number = column.bytes().fold(0u32, |total, letter| {
        total
            .saturating_mul(26)
            .saturating_add(u32::from(letter - b'A' + 1))
    });
    Some(number)
}

struct Sheet<'a> {
    name: &'a str,
    part: &'a str,
    hidden: bool,
    formats: &'a [Format],
    shared: &'a [Vec<Run>],
}

const PARTS: [PartKind; 3] = [
    PartKind {
        relationship: "comments",
        prefix: "xl/comments",
        rule: Some(rules::OFFICE_COMMENT),
    },
    PartKind {
        relationship: "threadedComment",
        prefix: "xl/threadedComments/",
        rule: Some(rules::OFFICE_COMMENT),
    },
    PartKind {
        relationship: "drawing",
        prefix: "xl/drawings/drawing",
        rule: None,
    },
];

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
    let mut sheets = Vec::new();
    let mut targets = Vec::new();
    for sheet in children(workbook, "sheets", "sheet") {
        if let Some(target) = target_of(&relationships, sheet).filter(|target| package.has(target))
        {
            sheets.push(sheet);
            targets.push(target);
        }
    }
    let parts = parts(sink, package, &targets, &PARTS);
    for (sheet, target) in sheets.iter().zip(&targets) {
        let Some(root) = package.xml(sink, target) else {
            continue;
        };
        let sheet = Sheet {
            name: sheet.attr_unqualified("name").unwrap_or("Sheet"),
            part: target,
            hidden: sheet
                .attr_unqualified("state")
                .is_some_and(|state| matches!(state, "hidden" | "veryHidden")),
            formats: &formats,
            shared: &shared,
        };
        sheet.scan(sink, &root);
    }
    for (name, rule) in &parts {
        if rule.is_some() {
            check_part(sink, package, name, *rule);
        }
    }
    for (name, rule) in &parts {
        if rule.is_none()
            && let Some(root) = package.xml(sink, name)
        {
            drawing(sink, &Site::part(name.as_str()), &root);
        }
    }
}

fn drawing(sink: &mut Sink<'_>, site: &Site, root: &XmlElement) {
    let mut stack = vec![root];
    while let Some(element) = stack.pop() {
        weavon_ast::match_name! { element.name.local.as_str(),
            "cNvPr" => alternative_text(sink, site, element),
            "sp" => {
                let (visible, hidden) = shape_text(element);
                report(sink, None, site, &visible);
                report(sink, Some(rules::OFFICE_HIDDEN), site, &hidden);
                stack.extend(
                    element
                        .elements()
                        .filter(|child| child.name.local != "txBody"),
                );
            },
            "txBody" => report(sink, None, site, &paragraph_text(element)),
            _ => stack.extend(element.elements()),
        }
    }
}

impl Sheet<'_> {
    fn scan(&self, sink: &mut Sink<'_>, root: &XmlElement) {
        let mut hidden_columns: Vec<(u32, u32)> = Vec::new();
        for column in children(root, "cols", "col") {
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
        hidden_columns.sort_cold();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(hidden_columns.len());
        for (min, max) in hidden_columns {
            match merged.last_mut() {
                Some(last) if min <= last.1.saturating_add(1) => last.1 = last.1.max(max),
                _ => merged.push((min, max)),
            }
        }
        for row in children(root, "sheetData", "row") {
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
                let column = column_number(reference).unwrap_or(0);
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
        (has_text(&shown) || has_text(&hidden)).then_some((shown, hidden))
    }

    fn site(&self, first: &str, last: &str) -> Site {
        let locator = (column_number(first).is_some() && column_number(last).is_some())
            .then(|| [self.name, "/", first, ":", last].concat());
        Site::part(self.part).with_locator(locator)
    }

    fn flush(&self, sink: &mut Sink<'_>, line: &Line, rule: Option<Rule>) {
        if line.text.is_empty() {
            return;
        }
        report(sink, rule, &self.site(&line.first, &line.last), &line.text);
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
        if !has_text(text) {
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
