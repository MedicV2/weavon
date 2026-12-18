use weavon_archive::xml::XmlElement;

use crate::shield::color::{Rgb, Shade, parse_hex};
use crate::shield::markup::Words;
use crate::shield::rules::{self, Rule};
use crate::shield::{Sink, Site};

use super::package::{
    Package, PartKind, alternative_text, branches, first_part, leaves, parts, report,
};
use super::style::{Look, Styles, TINY_POINTS};

const HIGHLIGHTS: Words = Words(
    "black blue cyan darkBlue darkCyan darkGray darkGreen darkMagenta darkRed darkYellow green lightGray magenta red white yellow",
);

const HIGHLIGHT_COLORS: [[u8; 3]; 16] = [
    [0, 0, 0],
    [0, 0, 255],
    [0, 255, 255],
    [0, 0, 128],
    [0, 128, 128],
    [128, 128, 128],
    [0, 128, 0],
    [128, 0, 128],
    [128, 0, 0],
    [128, 128, 0],
    [0, 255, 0],
    [192, 192, 192],
    [255, 0, 255],
    [255, 0, 0],
    [255, 255, 255],
    [255, 255, 0],
];

const _: () = assert!(HIGHLIGHTS.count() == HIGHLIGHT_COLORS.len());

fn highlight(name: &str) -> Option<Rgb> {
    let [red, green, blue] = *HIGHLIGHT_COLORS.get(HIGHLIGHTS.position(name)?)?;
    Some(Rgb::from_bytes(red, green, blue))
}

fn run_look(properties: Option<&XmlElement>) -> Look {
    let mut look = Look::default();
    let Some(properties) = properties else {
        return look;
    };
    for element in properties.elements() {
        let value = element.attr_local("val");
        weavon_ast::match_name! { element.name.local.as_str(),
            "vanish" | "specVanish" | "webHidden" => {
                look.hidden =
                    Some(value.is_none_or(|value| !weavon_ast::is_name!(value, "0" | "false" | "off")));
            },
            "sz" => {
                look.tiny = value
                    .and_then(|size| size.parse::<u32>().ok())
                    .map(|half_points| half_points as f32 / 2.0 <= TINY_POINTS);
            },
            "color" => {
                look.color =
                    value.map(|value| parse_hex(value).map_or(Shade::Unknown, Shade::Known));
            },
            "shd" => look.fill = element.attr_local("fill").and_then(parse_hex).or(look.fill),
            "highlight" => look.fill = value.and_then(highlight).or(look.fill),
            _ => {}
        }
    }
    look
}

fn shading(properties: Option<&XmlElement>) -> Option<Rgb> {
    parse_hex(properties?.child_local("shd")?.attr_local("fill")?)
}

fn styles(sink: &mut Sink<'_>, package: &mut Package<'_>, main: &str) -> Styles {
    let mut styles = Styles::default();
    let Some(name) = first_part(sink, package, main, "styles", "word/styles.xml") else {
        return styles;
    };
    let Some(root) = package.xml(sink, &name) else {
        return styles;
    };
    styles.defaults = run_look(
        root.child_local("docDefaults")
            .and_then(|defaults| defaults.child_local("rPrDefault"))
            .and_then(|default| default.child_local("rPr")),
    );
    for style in root.children_local("style") {
        let Some(id) = style.attr_local("styleId") else {
            continue;
        };
        let based_on = style
            .child_local("basedOn")
            .and_then(|base| base.attr_local("val"));
        let mut look = run_look(style.child_local("rPr"));
        look.fill = look.fill.or(shading(style.child_local("pPr")));
        styles.add(id, based_on, look);
    }
    styles.resolve(sink, &Site::part(name.as_str()));
    styles
}

#[derive(Default)]
struct Paragraph {
    look: Look,
    visible: String,
    hidden: String,
    deleted: String,
    field: String,
}

struct Walker<'s, 'o> {
    sink: &'s mut Sink<'o>,
    site: Site,
    rule: Option<Rule>,
    styles: &'s Styles,
    page: Rgb,
    fills: Vec<Rgb>,
    paragraphs: Vec<Paragraph>,
    deleted: usize,
    fallback: usize,
}

/// The text of a header or a footer is not in the converted document, so the
/// scan checks it as a package part.
const PARTS: [PartKind; 6] = [
    PartKind {
        relationship: "header",
        prefix: "word/header",
        rule: Some(rules::OFFICE_META),
    },
    PartKind {
        relationship: "footer",
        prefix: "word/footer",
        rule: Some(rules::OFFICE_META),
    },
    PartKind {
        relationship: "footnotes",
        prefix: "word/footnotes",
        rule: None,
    },
    PartKind {
        relationship: "endnotes",
        prefix: "word/endnotes",
        rule: None,
    },
    PartKind {
        relationship: "comments",
        prefix: "word/comments",
        rule: Some(rules::OFFICE_COMMENT),
    },
    PartKind {
        relationship: "glossaryDocument",
        prefix: "word/glossary/",
        rule: Some(rules::OFFICE_HIDDEN),
    },
];

pub(super) fn scan(sink: &mut Sink<'_>, package: &mut Package<'_>, main: &str, root: &XmlElement) {
    let styles = styles(sink, package, main);
    let parts = parts(sink, package, &[main.to_owned()], &PARTS);
    let walk = |sink: &mut Sink<'_>, name: &str, rule, root: &XmlElement| {
        let page = root
            .child_local("background")
            .and_then(|background| background.attr_local("color"))
            .and_then(parse_hex)
            .unwrap_or(Rgb::WHITE);
        Walker {
            sink,
            site: Site::part(name),
            rule,
            styles: &styles,
            page,
            fills: Vec::new(),
            paragraphs: Vec::new(),
            deleted: 0,
            fallback: 0,
        }
        .paragraph(root);
    };
    walk(sink, main, None, root);
    for (name, rule) in parts {
        if !name.eq_ignore_ascii_case(main)
            && let Some(root) = package.xml(sink, &name)
        {
            walk(sink, &name, rule, &root);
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

impl Walker<'_, '_> {
    fn paragraph(&mut self, element: &XmlElement) {
        let opens = element.name.local == "p";
        if opens {
            let properties = element.child_local("pPr");
            let style = properties
                .and_then(|properties| properties.child_local("pStyle"))
                .and_then(|style| style.attr_local("val"));
            let mut look = self.styles.get(style);
            look.fill = shading(properties).or(look.fill);
            self.paragraphs.push(Paragraph {
                look,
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
                let fill = shading(element.child_local("tcPr"));
                if let Some(fill) = fill {
                    self.fills.push(fill);
                }
                self.children(element);
                if fill.is_some() {
                    self.fills.pop();
                }
            },
            "AlternateContent" => {
                for (branch, hidden) in branches(element) {
                    self.fallback += hidden;
                    self.children(branch);
                    self.fallback -= hidden;
                }
            },
            "fldSimple" => {
                if let Some(instruction) = element.attr_local("instr") {
                    self.push_field(instruction);
                }
                self.children(element);
            },
            "docPr" | "cNvPr" => alternative_text(self.sink, &self.site, element),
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
        let style = properties
            .and_then(|properties| properties.child_local("rStyle"))
            .and_then(|style| style.attr_local("val"));
        let paragraph = self
            .paragraphs
            .last()
            .map(|paragraph| paragraph.look)
            .unwrap_or_default();
        let page = self.fills.last().copied().unwrap_or(self.page);
        let hides = run_look(properties)
            .over(self.styles.get(style))
            .over(paragraph)
            .over(self.styles.defaults)
            .hides(Some(page));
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
        for (rule, text) in [
            (self.rule, &paragraph.visible),
            (Some(rules::OFFICE_HIDDEN), &paragraph.hidden),
            (Some(rules::OFFICE_COMMENT), &paragraph.deleted),
            (Some(rules::OFFICE_ATTR), &paragraph.field),
        ] {
            report(self.sink, rule, &self.site, text);
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Channel {
    Visible,
    Hidden,
    Deleted,
}
