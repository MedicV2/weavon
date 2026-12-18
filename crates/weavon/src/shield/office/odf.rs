use weavon_archive::xml::{XmlElement, XmlNode};

use crate::shield::color::{Rgb, Shade, parse_css};
use crate::shield::markup::Words;
use crate::shield::markup::css::pixels;
use crate::shield::rules::{self, Rule};
use crate::shield::{ShieldSeverity, Sink, Site};

use super::package::{Package, leaves, macro_part, paragraph_text, report};
use super::style::{Look, Styles, TINY_POINTS};

fn style_look(style: &XmlElement) -> Look {
    let mut look = Look::default();
    for properties in style.elements() {
        let background = properties
            .attr_local("background-color")
            .filter(|value| *value != "transparent")
            .and_then(parse_css);
        look.fill = look.fill.or(background);
        if properties.name.local == "table-properties"
            && let Some(display) = properties.attr_local("display")
        {
            look.hidden_table = Some(display == "false");
        }
        if properties.name.local != "text-properties" {
            continue;
        }
        if let Some(display) = properties.attr_local("display") {
            look.hidden = Some(display == "none");
        }
        if let Some(size) = properties.attr_local("font-size") {
            look.tiny = Some(tiny(size));
        }
        if let Some(color) = properties.attr_local("color").and_then(parse_css) {
            look.color = Some(Shade::Known(color));
        }
    }
    look
}

const TINY_PERCENT: f32 = 15.0;

fn tiny(size: &str) -> bool {
    let size = size.trim().to_ascii_lowercase();
    match size.strip_suffix('%') {
        Some(percent) => percent
            .trim()
            .parse::<f32>()
            .is_ok_and(|percent| percent <= TINY_PERCENT),
        None => pixels(&size).is_some_and(|pixels| pixels * 72.0 / 96.0 <= TINY_POINTS),
    }
}

#[derive(Debug, Clone, Copy)]
enum Element {
    Skip,
    Script,
    Comment,
    Title,
    HiddenText,
    Spaces,
    Tab,
    LineBreak,
    Paragraph,
}

const ELEMENT_NAMES: Words = Words(
    "automatic-styles styles font-face-decls forms scripts event-listeners annotation tracked-changes title desc hidden-text hidden-paragraph s tab line-break p h",
);

impl Element {
    const ALL: [Element; 17] = {
        use Element::*;
        [
            Skip, Skip, Skip, Skip, Script, Script, Comment, Comment, Title, Title, HiddenText,
            HiddenText, Spaces, Tab, LineBreak, Paragraph, Paragraph,
        ]
    };

    fn named(name: &str) -> Option<Element> {
        Element::ALL.get(ELEMENT_NAMES.position(name)?).copied()
    }
}

const _: () = assert!(ELEMENT_NAMES.count() == Element::ALL.len());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    Visible,
    Hidden,
    HiddenPart,
}

struct Walker<'s, 'o> {
    sink: &'s mut Sink<'o>,
    site: Site,
    styles: &'s Styles,
    page: Rgb,
    texts: [(Option<Rule>, String); 3],
}

pub(super) fn scan(sink: &mut Sink<'_>, package: &mut Package<'_>) {
    let mut parts = Vec::new();
    for name in ["content.xml", "styles.xml"] {
        if let Some(root) = package.xml(sink, name) {
            parts.push((name, root));
        }
    }
    let mut styles = Styles::default();
    let mut page = Rgb::WHITE;
    for (_, root) in parts.iter().rev() {
        for group in ["styles", "automatic-styles", "master-styles"] {
            for style in root.children_local(group).flat_map(XmlElement::elements) {
                if style.name.local == "page-layout"
                    && let Some(color) = style
                        .child_local("page-layout-properties")
                        .and_then(|properties| properties.attr_local("background-color"))
                        .and_then(parse_css)
                {
                    page = color;
                }
                if let Some(name) = style.attr_local("name") {
                    styles.add(
                        name,
                        style.attr_local("parent-style-name"),
                        style_look(style),
                    );
                }
            }
        }
    }
    styles.resolve(sink, &Site::part("styles.xml"));
    for (name, root) in &parts {
        let mut walker = Walker {
            sink: &mut *sink,
            site: Site::part(*name),
            styles: &styles,
            page,
            texts: [
                (None, String::new()),
                (Some(rules::OFFICE_HIDDEN), String::new()),
                (Some(rules::OFFICE_HIDDEN_PART), String::new()),
            ],
        };
        for child in root.elements() {
            if weavon_ast::is_name!(
                child.name.local.as_str(),
                "body" | "master-styles" | "scripts"
            ) {
                walker.element(child, Look::default(), Channel::Visible);
            }
        }
        walker.flush();
    }
    if let Some(root) = package.xml(sink, "meta.xml") {
        leaves(sink, rules::OFFICE_META, &Site::part("meta.xml"), &root);
    }
    for name in package.names("", "") {
        let key = name.to_ascii_lowercase();
        if (key.starts_with("basic/") || key.starts_with("scripts/")) && !key.ends_with('/') {
            macro_part(sink, &name, "a macro or a script", ShieldSeverity::High);
        }
    }
}

impl Walker<'_, '_> {
    fn walk(&mut self, element: &XmlElement, look: Look, channel: Channel) {
        for node in &element.children {
            match node {
                XmlNode::Text(text) => self.push(look, channel, text),
                XmlNode::Element(child) => self.element(child, look, channel),
            }
        }
    }

    fn element(&mut self, element: &XmlElement, look: Look, channel: Channel) {
        let own = self.styles.get(element.attr_local("style-name"));
        let look = own.over(look);
        let local = element.name.local.as_str();
        let kind = Element::named(local);
        match kind {
            Some(Element::Skip) => {}
            Some(Element::Script) => {
                if element.elements().any(|child| {
                    !child.all_text().trim().is_empty()
                        || child.elements().next().is_some()
                        || !child.attrs.is_empty()
                }) {
                    self.sink.push(
                        rules::OFFICE_MACRO,
                        ShieldSeverity::High,
                        &self.site,
                        local,
                        "The document holds a script or an event macro, which can run code when a program opens it.".to_owned(),
                    );
                }
            }
            Some(Element::Comment) => report(
                self.sink,
                Some(rules::OFFICE_COMMENT),
                &self.site,
                &paragraph_text(element),
            ),
            Some(Element::Title) => report(
                self.sink,
                Some(rules::OFFICE_ATTR),
                &self.site,
                &element.all_text(),
            ),
            Some(Element::HiddenText) => {
                if let Some(text) = element.attr_local("string-value") {
                    report(self.sink, Some(rules::OFFICE_HIDDEN), &self.site, text);
                }
                self.walk(element, look, Channel::Hidden);
            }
            Some(Element::Spaces) => {
                let count = element
                    .attr_local("c")
                    .and_then(|count| count.parse().ok())
                    .unwrap_or(1usize);
                self.push(look, channel, &" ".repeat(count.min(64)));
            }
            Some(Element::Tab) => self.push(look, channel, "\t"),
            Some(Element::LineBreak) => self.push(look, channel, "\n"),
            Some(Element::Paragraph) | None => {
                let hidden_section = own.hidden_table == Some(true)
                    || element
                        .attr_local("display")
                        .is_some_and(|display| display == "none")
                    || element.attr_local("visibility").is_some_and(|value| {
                        weavon_ast::is_name!(value, "collapse" | "filter" | "hidden")
                    });
                let channel = if hidden_section {
                    Channel::HiddenPart
                } else {
                    channel
                };
                self.walk(element, look, channel);
                if kind.is_some() {
                    self.push(look, channel, "\n");
                    if channel == Channel::Visible {
                        self.flush();
                    }
                }
            }
        }
    }

    fn push(&mut self, look: Look, channel: Channel, text: &str) {
        let channel = match channel {
            Channel::Visible if look.hides(Some(self.page)) => Channel::Hidden,
            channel => channel,
        };
        if let Some((_, target)) = self.texts.get_mut(channel as usize) {
            target.push_str(text);
        }
    }

    fn flush(&mut self) {
        for (rule, text) in &mut self.texts {
            report(self.sink, *rule, &self.site, &std::mem::take(text));
        }
    }
}
