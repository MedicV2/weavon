use std::collections::{HashMap, HashSet};

use crate::shield::color::{Rgb, Shade};
use crate::shield::rules::{self, Rule};
use crate::shield::{ShieldSeverity, Sink, Site};

use super::css::{Element, Sheet, Style};
use super::{VisibleBlock, check_url, decode_entities, hidden_entities, markdown};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Html,
    Markdown,
}

enum Token<'t> {
    Comment {
        start: usize,
        end: usize,
        body: &'t str,
    },
    Start(Tag<'t>),
    End {
        name: String,
    },
    Text {
        start: usize,
        raw: &'t str,
    },
}

struct Tag<'t> {
    name: String,
    start: usize,
    end: usize,
    attributes: Vec<Attribute<'t>>,
}

struct Attribute<'t> {
    name: String,
    value: &'t str,
    start: usize,
}

impl Tag<'_> {
    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value)
    }
}

const VOID: &[&str] = &[
    "base", "link", "meta", "img", "embed", "source", "track", "area", "param", "input", "col",
    "br", "wbr", "hr",
];
const RAW_TEXT: &[&str] = &["script", "style", "textarea", "title", "xmp"];
const BLOCKS: &[&str] = &[
    "p",
    "div",
    "li",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "td",
    "th",
    "tr",
    "table",
    "section",
    "article",
    "header",
    "footer",
    "nav",
    "aside",
    "blockquote",
    "pre",
    "br",
    "hr",
    "dd",
    "dt",
    "dl",
    "figure",
    "figcaption",
    "main",
    "form",
    "body",
    "html",
    "head",
    "option",
    "caption",
    "summary",
    "details",
    "address",
    "fieldset",
    "legend",
];
const TEXT_ATTRIBUTES: &[&str] = &[
    "title",
    "alt",
    "aria-label",
    "aria-description",
    "aria-roledescription",
    "aria-placeholder",
    "placeholder",
    "summary",
    "label",
    "longdesc",
    "srcdoc",
];
const URL_ATTRIBUTES: &[&str] = &[
    "href",
    "src",
    "action",
    "formaction",
    "data",
    "xlink:href",
    "poster",
    "background",
];

struct Tokens<'t> {
    text: &'t str,
    at: usize,
    raw_until: Option<String>,
}

impl<'t> Tokens<'t> {
    fn find_from(&self, from: usize, needle: &str) -> Option<usize> {
        self.text
            .get(from..)?
            .find(needle)
            .map(|offset| from + offset)
    }

    fn find_ci(&self, from: usize, needle: &str) -> Option<usize> {
        let needle = needle.as_bytes();
        self.text
            .as_bytes()
            .get(from..)?
            .windows(needle.len())
            .position(|window| window.eq_ignore_ascii_case(needle))
            .map(|offset| from + offset)
    }
}

/// The result of one step of the tokenizer.
enum Step<'t> {
    Token(Token<'t>),
    /// A declaration or a processing instruction, which gives no token.
    Skip,
    Done,
}

impl<'t> Iterator for Tokens<'t> {
    type Item = Token<'t>;

    fn next(&mut self) -> Option<Token<'t>> {
        loop {
            match self.step() {
                Step::Token(token) => return Some(token),
                Step::Skip => {}
                Step::Done => return None,
            }
        }
    }
}

impl<'t> Tokens<'t> {
    fn step(&mut self) -> Step<'t> {
        let text = self.text;
        let start = self.at;
        if start >= text.len() {
            return Step::Done;
        }
        if let Some(name) = self.raw_until.take() {
            let end = self
                .find_ci(start, &format!("</{name}"))
                .unwrap_or(text.len());
            self.at = end;
            return Step::Token(Token::Text {
                start,
                raw: text.get(start..end).unwrap_or(""),
            });
        }
        let Some(rest) = text.get(start..) else {
            return Step::Done;
        };
        if !rest.starts_with('<') {
            let end = self.find_from(start, "<").unwrap_or(text.len());
            self.at = end;
            return Step::Token(Token::Text {
                start,
                raw: text.get(start..end).unwrap_or(""),
            });
        }
        if rest.starts_with("<!--") {
            let body_start = start + 4;
            let (body_end, end) = match self.find_from(body_start, "-->") {
                Some(close) => (close, close + 3),
                None => (text.len(), text.len()),
            };
            self.at = end;
            return Step::Token(Token::Comment {
                start,
                end,
                body: text.get(body_start..body_end).unwrap_or(""),
            });
        }
        if rest.starts_with("<![CDATA[") {
            let body_start = start + 9;
            let (body_end, end) = match self.find_from(body_start, "]]>") {
                Some(close) => (close, close + 3),
                None => (text.len(), text.len()),
            };
            self.at = end;
            return Step::Token(Token::Text {
                start: body_start,
                raw: text.get(body_start..body_end).unwrap_or(""),
            });
        }
        let second = rest.as_bytes().get(1).copied().unwrap_or(b' ');
        if second == b'!' || second == b'?' {
            self.at = self
                .find_from(start, ">")
                .map_or(text.len(), |close| close + 1);
            return Step::Skip;
        }
        if second == b'/' && rest.as_bytes().get(2).is_some_and(u8::is_ascii_alphabetic) {
            let close = self.find_from(start, ">").unwrap_or(text.len());
            let name = tag_name(text.get(start + 2..close).unwrap_or(""));
            self.at = (close + 1).min(text.len());
            return Step::Token(Token::End { name });
        }
        if !second.is_ascii_alphabetic() {
            let end = self.find_from(start + 1, "<").unwrap_or(text.len());
            self.at = end;
            return Step::Token(Token::Text {
                start,
                raw: text.get(start..end).unwrap_or(""),
            });
        }
        let tag = parse_tag(text, start);
        self.at = tag.end;
        if RAW_TEXT.contains(&tag.name.as_str()) {
            self.raw_until = Some(tag.name.clone());
        }
        Step::Token(Token::Start(tag))
    }
}

fn tag_name(text: &str) -> String {
    text.chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.'))
        .collect::<String>()
        .to_ascii_lowercase()
}

fn parse_tag(text: &str, start: usize) -> Tag<'_> {
    let bytes = text.as_bytes();
    let name = tag_name(text.get(start + 1..).unwrap_or(""));
    let mut at = start + 1 + name.len();
    let mut attributes = Vec::new();
    loop {
        while bytes
            .get(at)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'/')
        {
            at += 1;
        }
        match bytes.get(at) {
            None => break,
            Some(b'>') => {
                at += 1;
                break;
            }
            Some(_) => {}
        }
        let name_start = at;
        while bytes
            .get(at)
            .is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'=' | b'>' | b'/'))
        {
            at += 1;
        }
        let attribute_name = text.get(name_start..at).unwrap_or("").to_ascii_lowercase();
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let mut value = ("", at);
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            match bytes.get(at) {
                Some(&quote @ (b'"' | b'\'')) => {
                    let value_start = at + 1;
                    let value_end = bytes
                        .get(value_start..)
                        .and_then(|rest| rest.iter().position(|&b| b == quote))
                        .map_or(text.len(), |offset| value_start + offset);
                    value = (text.get(value_start..value_end).unwrap_or(""), value_start);
                    at = (value_end + 1).min(text.len());
                }
                _ => {
                    let value_start = at;
                    while bytes
                        .get(at)
                        .is_some_and(|b| !b.is_ascii_whitespace() && *b != b'>')
                    {
                        at += 1;
                    }
                    value = (text.get(value_start..at).unwrap_or(""), value_start);
                }
            }
        }
        if attribute_name.is_empty() {
            at += 1;
            continue;
        }
        attributes.push(Attribute {
            name: attribute_name,
            value: value.0,
            start: value.1,
        });
    }
    Tag {
        name,
        start,
        end: at.min(text.len()),
        attributes,
    }
}

/// One open element, with the text color and the background that it gives
/// its content.
struct Frame {
    name: String,
    background: Shade,
    color: Rgb,
}

struct Hidden {
    depth: usize,
    start: usize,
    end: usize,
    text: String,
}

/// The deepest nesting of elements that the scan follows.
const MAX_DEPTH: usize = 512;

/// The number of style rules that the scan tests for all elements of one
/// document together.
const CSS_BUDGET: usize = 1 << 22;

/// The start tags that close an open element of the same group, because
/// the end tag of that element is optional (HTML, clause 13.1.2.4).
const IMPLIED_ENDS: &[(&str, &[&str])] = &[
    ("li", &["li"]),
    ("dt", &["dt", "dd"]),
    ("dd", &["dt", "dd"]),
    ("option", &["option"]),
    ("tr", &["tr", "td", "th"]),
    ("td", &["td", "th"]),
    ("th", &["td", "th"]),
];

struct Walker<'s, 'o, 'b> {
    sink: &'s mut Sink<'o>,
    base: &'b Site,
    mode: Mode,
    sheet: Sheet,
    stack: Vec<Frame>,
    open: HashMap<String, usize>,
    hidden: Option<Hidden>,
    block: VisibleBlock,
    script: bool,
    css_budget: usize,
    too_deep: bool,
}

pub(crate) fn scan(sink: &mut Sink<'_>, text: &str, mode: Mode, sheet: &Sheet, base: &Site) {
    let mut own = sheet.clone();
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(open) = lower.get(from..).and_then(|rest| rest.find("<style")) {
        let body_start = lower
            .get(from + open..)
            .and_then(|rest| rest.find('>'))
            .map_or(text.len(), |offset| from + open + offset + 1);
        let body_end = lower
            .get(body_start..)
            .and_then(|rest| rest.find("</style"))
            .map_or(text.len(), |offset| body_start + offset);
        own.add(text.get(body_start..body_end).unwrap_or(""));
        from = body_end;
    }
    if own.incomplete {
        sink.incomplete(
            base,
            "The style sheet nests its rules too deep, so the scan did not read the deepest rules."
                .to_owned(),
        );
    }
    let mut walker = Walker {
        sink,
        base,
        mode,
        sheet: own,
        stack: Vec::new(),
        open: HashMap::new(),
        hidden: None,
        block: VisibleBlock::default(),
        script: false,
        css_budget: CSS_BUDGET,
        too_deep: false,
    };
    let tokens = Tokens {
        text,
        at: 0,
        raw_until: None,
    };
    for token in tokens {
        walker.token(token);
    }
    walker.close_hidden();
    walker.flush();
}

impl Walker<'_, '_, '_> {
    fn token(&mut self, token: Token<'_>) {
        match token {
            Token::Comment { start, end, body } => {
                let rule = match self.mode {
                    Mode::Html => rules::HTML_COMMENT,
                    Mode::Markdown => rules::MD_HIDDEN,
                };
                self.check_hidden(rule, start, end, body);
            }
            Token::Text { start, raw } => self.text(start, raw),
            Token::End { name } => self.end(&name),
            Token::Start(tag) => self.start(&tag),
        }
    }

    fn check_hidden(&mut self, rule: Rule, start: usize, end: usize, raw: &str) {
        hidden_entities(self.sink, rule, &self.base.sub(start, end), raw);
    }

    fn text(&mut self, start: usize, raw: &str) {
        let parent = self.stack.last().map(|frame| frame.name.as_str());
        match parent {
            Some("script") => {
                if self.script && !raw.trim().is_empty() {
                    self.active_script(start, start + raw.len(), raw);
                }
                self.check_hidden(rules::HTML_HIDDEN, start, start + raw.len(), raw);
                return;
            }
            Some("style" | "xmp") => {
                self.check_hidden(rules::HTML_HIDDEN, start, start + raw.len(), raw);
                return;
            }
            Some("title") => {
                self.check_hidden(rules::HTML_META, start, start + raw.len(), raw);
                return;
            }
            _ => {}
        }
        if self.mode == Mode::Markdown && self.hidden.is_none() {
            markdown::text(self.sink, self.base, &mut self.block, start, raw);
            return;
        }
        let decoded = decode_entities(raw);
        if let Some(hidden) = &mut self.hidden {
            hidden.text.push_str(&decoded);
            hidden.end = start + raw.len();
            return;
        }
        if decoded != raw {
            let site = self.base.sub(start, start + raw.len());
            self.sink.unicode_decoded(&site, &decoded);
        }
        self.block.push(start, start + raw.len(), &decoded);
    }

    fn active_script(&mut self, start: usize, end: usize, snippet: &str) {
        self.sink.push(
            rules::HTML_ACTIVE,
            ShieldSeverity::Medium,
            &self.base.sub(start, end),
            snippet,
            "The page has a script that runs when a browser opens it.".to_owned(),
        );
    }

    fn flush(&mut self) {
        self.block.flush(self.sink, self.base);
    }

    fn close_hidden(&mut self) {
        if let Some(hidden) = self.hidden.take() {
            self.sink.hidden_text(
                rules::HTML_HIDDEN,
                &self.base.sub(hidden.start, hidden.end),
                &hidden.text,
            );
        }
    }

    fn end(&mut self, name: &str) {
        if self.open.get(name).is_none_or(|&count| count == 0) {
            return;
        }
        while let Some(frame) = self.stack.pop() {
            if let Some(count) = self.open.get_mut(&frame.name) {
                *count -= 1;
            }
            if frame.name == name {
                break;
            }
        }
        let position = self.stack.len();
        if self
            .hidden
            .as_ref()
            .is_some_and(|hidden| hidden.depth >= position)
        {
            self.close_hidden();
        }
        if BLOCKS.contains(&name) {
            self.flush();
        }
    }

    fn close_implied(&mut self, name: &str) {
        let top = self.stack.last().map(|frame| frame.name.clone());
        let Some(top) = top else {
            return;
        };
        let implied = IMPLIED_ENDS
            .iter()
            .any(|(start, closes)| *start == name && closes.contains(&top.as_str()));
        let paragraph = top == "p" && BLOCKS.contains(&name) && !matches!(name, "br" | "hr");
        if implied || paragraph {
            self.end(&top);
        }
    }

    /// A browser keeps the first of two attributes with one name.
    fn style(&mut self, tag: &Tag<'_>) -> Style {
        let mut names = HashSet::new();
        let decoded: Vec<(&str, String)> = tag
            .attributes
            .iter()
            .filter(|attribute| names.insert(attribute.name.as_str()))
            .map(|attribute| (attribute.name.as_str(), decode_entities(attribute.value)))
            .collect();
        let attributes: Vec<(&str, &str)> = decoded
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let value = |name: &str| {
            attributes
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| *value)
        };
        let classes: HashSet<&str> = value("class")
            .map(|value| value.split_whitespace().collect())
            .unwrap_or_default();
        let element = Element {
            tag: &tag.name,
            id: value("id"),
            classes: &classes,
            attributes: &attributes,
        };
        let mut style = if self.css_budget == 0 {
            Style::default()
        } else {
            match self.sheet.style_of(&element, &mut self.css_budget) {
                Some(style) => style,
                None => {
                    self.css_budget = 0;
                    self.sink.incomplete(
                        self.base,
                        "The page has more style rules for its elements than the scan tests, so the scan did not test the rest.".to_owned(),
                    );
                    Style::default()
                }
            }
        };
        if let Some(inline) = value("style") {
            style.add(inline);
        }
        style
    }

    fn start(&mut self, tag: &Tag<'_>) {
        self.close_implied(&tag.name);
        if BLOCKS.contains(&tag.name.as_str()) {
            self.flush();
        }
        self.attributes(tag);
        if tag.name == "script" {
            self.script = executable_script(tag);
            if self.script && tag.attribute("src").is_some() {
                self.active_script(tag.start, tag.end, tag.attribute("src").unwrap_or(""));
            }
        }
        if VOID.contains(&tag.name.as_str()) {
            return;
        }
        if self.stack.len() >= MAX_DEPTH {
            if !self.too_deep {
                self.too_deep = true;
                self.sink.incomplete(
                    &self.base.sub(tag.start, tag.end),
                    format!(
                        "The elements nest more than {MAX_DEPTH} levels deep, so the scan did not read the style of the deeper elements."
                    ),
                );
            }
            return;
        }
        let style = self.style(tag);
        let own_background = style.background();
        let own_color = style.color();
        let parent = self.stack.last();
        let parent_background = parent.map_or(Shade::Known(Rgb::WHITE), |frame| frame.background);
        let background = match (own_background, parent_background) {
            (Some(Shade::Known(color)), Shade::Known(under)) => Shade::Known(color.over(under)),
            (Some(shade), _) => shade,
            (None, inherited) => inherited,
        };
        let color = own_color
            .or(parent.map(|frame| frame.color))
            .unwrap_or(Rgb::new(0.0, 0.0, 0.0));
        *self.open.entry(tag.name.clone()).or_insert(0) += 1;
        self.stack.push(Frame {
            name: tag.name.clone(),
            background,
            color,
        });
        if self.hidden.is_some() {
            return;
        }
        let hidden_by_color = (own_color.is_some() || own_background.is_some())
            && background
                .known()
                .is_some_and(|background| color.hides_on(background));
        let decoded = |name: &str| tag.attribute(name).map(decode_entities);
        let hidden_by_markup = tag.attribute("hidden").is_some()
            || decoded("aria-hidden")
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
            || matches!(tag.name.as_str(), "template" | "noscript");
        if style.hides().is_some() || hidden_by_color || hidden_by_markup {
            self.flush();
            self.hidden = Some(Hidden {
                depth: self.stack.len() - 1,
                start: tag.start,
                end: tag.end,
                text: String::new(),
            });
        }
    }

    fn attributes(&mut self, tag: &Tag<'_>) {
        let hidden_input = tag.name == "input"
            && tag
                .attribute("type")
                .is_some_and(|kind| decode_entities(kind).trim().eq_ignore_ascii_case("hidden"));
        for attribute in &tag.attributes {
            let name = attribute.name.as_str();
            let site = self
                .base
                .sub(attribute.start, attribute.start + attribute.value.len());
            if name.len() > 2 && name.starts_with("on") && !attribute.value.trim().is_empty() {
                self.sink.push(
                    rules::HTML_ACTIVE,
                    ShieldSeverity::Medium,
                    &site,
                    attribute.value,
                    format!(
                        "The {name} attribute of a {} element runs a script.",
                        tag.name
                    ),
                );
            }
            let rule = if tag.name == "meta" && name == "content" {
                Some(rules::HTML_META)
            } else if TEXT_ATTRIBUTES.contains(&name)
                || name.starts_with("data-")
                || (hidden_input && name == "value")
            {
                Some(rules::HTML_ATTR)
            } else {
                None
            };
            if let Some(rule) = rule {
                hidden_entities(self.sink, rule, &site, attribute.value);
            }
            if URL_ATTRIBUTES.contains(&name) {
                self.url(tag, name, &site, &decode_entities(attribute.value));
            }
        }
    }

    fn url(&mut self, tag: &Tag<'_>, name: &str, site: &Site, url: &str) {
        let loads = matches!(
            (tag.name.as_str(), name),
            (
                "img" | "image" | "video" | "audio" | "source" | "iframe" | "embed" | "input",
                "src"
            ) | ("link" | "image", "href")
                | (_, "background" | "poster")
        );
        let owner = format!("{name} attribute of a {} element", tag.name);
        check_url(self.sink, site, url, &owner, loads);
    }
}

/// Returns `true` when a browser runs the script element. A browser runs a
/// script with no type, a JavaScript type or the type `module` (HTML,
/// clause 4.12.1). A data block, such as `application/ld+json`, does not run.
fn executable_script(tag: &Tag<'_>) -> bool {
    let Some(kind) = tag.attribute("type") else {
        return true;
    };
    let kind = decode_entities(kind).trim().to_ascii_lowercase();
    let essence = kind.split(';').next().unwrap_or("").trim();
    essence.is_empty()
        || essence == "module"
        || matches!(
            essence,
            "text/javascript"
                | "application/javascript"
                | "application/ecmascript"
                | "application/x-ecmascript"
                | "application/x-javascript"
                | "text/ecmascript"
                | "text/javascript1.0"
                | "text/javascript1.1"
                | "text/javascript1.2"
                | "text/javascript1.3"
                | "text/javascript1.4"
                | "text/javascript1.5"
                | "text/jscript"
                | "text/livescript"
                | "text/x-ecmascript"
                | "text/x-javascript"
        )
}
