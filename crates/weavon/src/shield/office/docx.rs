use std::collections::{HashMap, HashSet};

use weavon_archive::xml::XmlElement;

use crate::shield::color::{Rgb, Shade, parse_hex};
use crate::shield::rules::{self, Rule};
use crate::shield::{Sink, Site};

use super::package::{Package, first_part, leaves};

#[derive(Debug, Clone, Copy, Default)]
struct RunStyle {
    hidden: Option<bool>,
    /// The font size in half points.
    size: Option<u32>,
    color: Option<Shade>,
    fill: Option<Rgb>,
}

impl RunStyle {
    fn over(self, base: RunStyle) -> RunStyle {
        RunStyle {
            hidden: self.hidden.or(base.hidden),
            size: self.size.or(base.size),
            color: self.color.or(base.color),
            fill: self.fill.or(base.fill),
        }
    }

    fn read(properties: Option<&XmlElement>) -> RunStyle {
        let Some(properties) = properties else {
            return RunStyle::default();
        };
        let mut style = RunStyle::default();
        for element in properties.elements() {
            let value = element.attr_local("val");
            weavon_ast::match_name! { element.name.local.as_str(),
                "vanish" | "specVanish" | "webHidden" => {
                    style.hidden = Some(value.is_none_or(|value| !is_off(value)));
                },
                "sz" => style.size = value.and_then(|size| size.parse().ok()),
                "color" => {
                    style.color =
                        value.map(|value| parse_hex(value).map_or(Shade::Unknown, Shade::Known));
                },
                "shd" => {
                    if let Some(fill) = element.attr_local("fill").and_then(parse_hex) {
                        style.fill = Some(fill);
                    }
                },
                "highlight" => {
                    if let Some(fill) = value.and_then(highlight) {
                        style.fill = Some(fill);
                    }
                },
                _ => {}
            }
        }
        style
    }
}

fn is_off(value: &str) -> bool {
    weavon_ast::is_name!(value, "0" | "false" | "off")
}

fn highlight(name: &str) -> Option<Rgb> {
    let hex = weavon_ast::match_name! { name,
        "black" => "000000",
        "blue" => "0000FF",
        "cyan" => "00FFFF",
        "darkBlue" => "000080",
        "darkCyan" => "008080",
        "darkGray" => "808080",
        "darkGreen" => "008000",
        "darkMagenta" => "800080",
        "darkRed" => "800000",
        "darkYellow" => "808000",
        "green" => "00FF00",
        "lightGray" => "C0C0C0",
        "magenta" => "FF00FF",
        "red" => "FF0000",
        "white" => "FFFFFF",
        "yellow" => "FFFF00",
        _ => return None,
    };
    parse_hex(hex)
}

#[derive(Default)]
struct Styles {
    defaults: RunStyle,
    resolved: HashMap<String, RunStyle>,
    too_deep: bool,
}

impl Styles {
    fn read(root: &XmlElement, max_depth: usize) -> Styles {
        let mut styles = Styles::default();
        if let Some(properties) = root
            .child_local("docDefaults")
            .and_then(|defaults| defaults.child_local("rPrDefault"))
            .and_then(|default| default.child_local("rPr"))
        {
            styles.defaults = RunStyle::read(Some(properties));
        }
        let mut own: HashMap<String, (Option<String>, RunStyle)> = HashMap::new();
        for style in root.children_local("style") {
            let Some(id) = style.attr_local("styleId") else {
                continue;
            };
            let based_on = style
                .child_local("basedOn")
                .and_then(|base| base.attr_local("val"))
                .map(str::to_owned);
            let mut run = RunStyle::read(style.child_local("rPr"));
            if let Some(fill) = style
                .child_local("pPr")
                .and_then(|paragraph| paragraph.child_local("shd"))
                .and_then(|shading| shading.attr_local("fill"))
                .and_then(parse_hex)
            {
                run.fill = run.fill.or(Some(fill));
            }
            own.insert(id.to_owned(), (based_on, run));
        }
        for id in own.keys() {
            let mut style = RunStyle::default();
            let mut visited = HashSet::new();
            let mut next = Some(id.as_str());
            while let Some(current) = next {
                if !visited.insert(current) {
                    break;
                }
                if visited.len() > max_depth {
                    styles.too_deep = true;
                    break;
                }
                let Some((based_on, run)) = own.get(current) else {
                    break;
                };
                style = style.over(*run);
                next = based_on.as_deref();
            }
            styles.resolved.insert(id.clone(), style);
        }
        styles
    }

    fn resolve(&self, id: Option<&str>) -> RunStyle {
        id.and_then(|id| self.resolved.get(id))
            .copied()
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Body,
    Comments,
    Hidden,
}

#[derive(Default)]
struct Paragraph {
    style: RunStyle,
    visible: String,
    hidden: String,
    deleted: String,
    field: String,
}

struct Walker<'s, 'o> {
    sink: &'s mut Sink<'o>,
    site: Site,
    mode: Mode,
    styles: &'s Styles,
    page: Rgb,
    fills: Vec<Rgb>,
    paragraphs: Vec<Paragraph>,
    deleted: usize,
    fallback: usize,
}

/// The part types that the main part relates, with the scan mode of each.
const PARTS: [(&str, Mode); 6] = [
    ("header", Mode::Body),
    ("footer", Mode::Body),
    ("footnotes", Mode::Body),
    ("endnotes", Mode::Body),
    ("comments", Mode::Comments),
    ("glossaryDocument", Mode::Hidden),
];

/// The usual part names of each mode, for parts that no relationship names.
const PREFIXES: [(&str, Mode); 6] = [
    ("word/header", Mode::Body),
    ("word/footer", Mode::Body),
    ("word/footnotes", Mode::Body),
    ("word/endnotes", Mode::Body),
    ("word/comments", Mode::Comments),
    ("word/glossary/", Mode::Hidden),
];

pub(super) fn scan(sink: &mut Sink<'_>, package: &mut Package<'_>, main: &str, root: &XmlElement) {
    let styles = first_part(sink, package, main, "styles", "word/styles.xml")
        .and_then(|name| {
            let root = package.xml(sink, &name)?;
            let styles = Styles::read(&root, sink.options.limits.max_nesting_depth);
            if styles.too_deep {
                sink.incomplete(
                    &Site::part(name.as_str()),
                    "The style chain is longer than the nesting limit, so the scan did not read the oldest styles.".to_owned(),
                );
            }
            Some(styles)
        })
        .unwrap_or_default();
    let mut parts: Vec<(String, Mode)> = Vec::new();
    let relationships = package.relationships(sink, main);
    for relationship in &relationships {
        if let Some(&(_, mode)) = PARTS.iter().find(|(kind, _)| relationship.is(kind)) {
            add_part(&mut parts, relationship.target.clone(), mode);
        }
    }
    for (prefix, mode) in PREFIXES {
        for name in package.names(prefix, ".xml") {
            if !name.to_ascii_lowercase().contains("/_rels/") {
                add_part(&mut parts, name, mode);
            }
        }
    }
    walk_part(sink, &styles, main, Mode::Body, root);
    for (name, mode) in parts {
        if name.eq_ignore_ascii_case(main) || !package.has(&name) {
            continue;
        }
        if let Some(root) = package.xml(sink, &name) {
            walk_part(sink, &styles, &name, mode, &root);
        }
    }
    if let Some(name) = first_part(sink, package, main, "settings", "word/settings.xml")
        && let Some(root) = package.xml(sink, &name)
        && let Some(variables) = root.child_local("docVars")
    {
        leaves(
            sink,
            rules::OFFICE_META,
            &Site::part(name.as_str()),
            variables,
        );
    }
}

fn add_part(parts: &mut Vec<(String, Mode)>, name: String, mode: Mode) {
    if !parts
        .iter()
        .any(|(part, _)| part.eq_ignore_ascii_case(&name))
    {
        parts.push((name, mode));
    }
}

fn walk_part(sink: &mut Sink<'_>, styles: &Styles, name: &str, mode: Mode, root: &XmlElement) {
    let page = root
        .child_local("background")
        .and_then(|background| background.attr_local("color"))
        .and_then(parse_hex)
        .unwrap_or(Rgb::WHITE);
    let mut walker = Walker {
        sink,
        site: Site::part(name),
        mode,
        styles,
        page,
        fills: Vec::new(),
        paragraphs: Vec::new(),
        deleted: 0,
        fallback: 0,
    };
    walker.paragraph(root);
}

impl Walker<'_, '_> {
    fn paragraph(&mut self, element: &XmlElement) {
        let opens = element.name.local == "p";
        if opens {
            let properties = element.child_local("pPr");
            let style_id = properties
                .and_then(|properties| properties.child_local("pStyle"))
                .and_then(|style| style.attr_local("val"));
            let mut style = self.styles.resolve(style_id);
            if let Some(fill) = properties
                .and_then(|properties| properties.child_local("shd"))
                .and_then(|shading| shading.attr_local("fill"))
                .and_then(parse_hex)
            {
                style.fill = Some(fill);
            }
            self.paragraphs.push(Paragraph {
                style,
                ..Paragraph::default()
            });
        }
        self.children(element);
        if opens && let Some(paragraph) = self.paragraphs.pop() {
            self.flush(paragraph);
        }
    }

    fn children(&mut self, element: &XmlElement) {
        for child in element.elements() {
            self.element(child);
        }
    }

    fn element(&mut self, element: &XmlElement) {
        weavon_ast::match_name! { element.name.local.as_str(),
            "p" => self.paragraph(element),
            "r" => self.run(element),
            "pPr" | "rPr" | "sectPr" | "tblPr" | "sdtPr" | "Fallback" => {},
            "del" | "moveFrom" => {
                self.deleted += 1;
                self.children(element);
                self.deleted -= 1;
            },
            "tc" => {
                let fill = element
                    .child_local("tcPr")
                    .and_then(|properties| properties.child_local("shd"))
                    .and_then(|shading| shading.attr_local("fill"))
                    .and_then(parse_hex);
                if let Some(fill) = fill {
                    self.fills.push(fill);
                }
                self.children(element);
                if fill.is_some() {
                    self.fills.pop();
                }
            },
            "AlternateContent" => {
                let shown = element
                    .child_local("Choice")
                    .or_else(|| element.child_local("Fallback"));
                for branch in element.elements() {
                    if shown.is_some_and(|shown| std::ptr::eq(shown, branch)) {
                        self.children(branch);
                    } else {
                        self.fallback += 1;
                        self.children(branch);
                        self.fallback -= 1;
                    }
                }
            },
            "fldSimple" => {
                if let Some(instruction) = element.attr_local("instr") {
                    self.push_field(instruction);
                }
                self.children(element);
            },
            "docPr" | "cNvPr" => {
                for name in ["descr", "title"] {
                    if let Some(text) = element.attr_local(name) {
                        self.sink.hidden(rules::OFFICE_ATTR, &self.site, text);
                    }
                }
            },
            _ => self.children(element),
        }
    }

    fn push_field(&mut self, text: &str) {
        if let Some(paragraph) = self.paragraphs.last_mut() {
            paragraph.field.push_str(text);
            paragraph.field.push(' ');
        } else {
            self.sink.hidden(rules::OFFICE_ATTR, &self.site, text);
        }
    }

    fn run(&mut self, run: &XmlElement) {
        let properties = run.child_local("rPr");
        let style_id = properties
            .and_then(|properties| properties.child_local("rStyle"))
            .and_then(|style| style.attr_local("val"));
        let paragraph_style = self
            .paragraphs
            .last()
            .map(|paragraph| paragraph.style)
            .unwrap_or_default();
        let style = RunStyle::read(properties)
            .over(self.styles.resolve(style_id))
            .over(paragraph_style)
            .over(self.styles.defaults);
        let hides = self.hides(style);
        for child in run.elements() {
            let text = weavon_ast::match_name! { child.name.local.as_str(),
                "t" => child.text().to_string(),
                "delText" => {
                    self.push(Channel::Deleted, &child.text());
                    continue;
                },
                "instrText" => {
                    self.push_field(&child.text());
                    continue;
                },
                "tab" | "ptab" => "\t".to_owned(),
                "br" | "cr" => "\n".to_owned(),
                "noBreakHyphen" => "-".to_owned(),
                "rPr" => continue,
                _ => {
                    self.element(child);
                    continue;
                }
            };
            let channel = if self.deleted > 0 {
                Channel::Deleted
            } else if hides || self.fallback > 0 {
                Channel::Hidden
            } else {
                Channel::Visible
            };
            self.push(channel, &text);
        }
    }

    fn hides(&self, style: RunStyle) -> bool {
        let background = style
            .fill
            .or_else(|| self.fills.last().copied())
            .unwrap_or(self.page);
        style.hidden == Some(true)
            || style.size.is_some_and(|size| size <= 3)
            || style
                .color
                .and_then(Shade::known)
                .is_some_and(|color| color.hides_on(background))
    }

    fn push(&mut self, channel: Channel, text: &str) {
        let Some(paragraph) = self.paragraphs.last_mut() else {
            return;
        };
        let target = match channel {
            Channel::Visible => &mut paragraph.visible,
            Channel::Hidden => &mut paragraph.hidden,
            Channel::Deleted => &mut paragraph.deleted,
        };
        target.push_str(text);
    }

    fn flush(&mut self, paragraph: Paragraph) {
        let visible_rule: Option<Rule> = match self.mode {
            Mode::Body => None,
            Mode::Comments => Some(rules::OFFICE_COMMENT),
            Mode::Hidden => Some(rules::OFFICE_HIDDEN),
        };
        let channels: [(Option<Rule>, &str); 4] = [
            (visible_rule, &paragraph.visible),
            (Some(rules::OFFICE_HIDDEN), &paragraph.hidden),
            (Some(rules::OFFICE_COMMENT), &paragraph.deleted),
            (Some(rules::OFFICE_ATTR), &paragraph.field),
        ];
        for (rule, text) in channels {
            if !text.chars().any(char::is_alphanumeric) {
                continue;
            }
            match rule {
                Some(rule) => self.sink.hidden(rule, &self.site, text),
                None => self.sink.visible(&self.site, text),
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Channel {
    Visible,
    Hidden,
    Deleted,
}
