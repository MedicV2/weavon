use crate::shield::rules::{self, Rule};
use crate::shield::stages::Stage;
use crate::shield::{ShieldSeverity, Sink, Site};

use super::css::Style;
use super::{VisibleBlock, Words, check_url, decode_entities, hidden_entities, markdown};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Html,
    Markdown,
}

pub(crate) trait Cascade: Sized {
    type Paint: Copy;

    fn page(sheets: Option<&Self>, sink: &mut Sink<'_>, text: &str, base: &Site) -> Self;

    fn style_of(
        &mut self,
        sheets: Option<&Self>,
        sink: &mut Sink<'_>,
        base: &Site,
        tag: &Tag<'_>,
    ) -> Style;

    fn paint(
        sink: &mut Sink<'_>,
        base: &Site,
        style: &Style,
        parent: Option<Self::Paint>,
    ) -> Painted<Self::Paint>;
}

pub(crate) struct Painted<P> {
    pub(crate) paint: P,
    pub(crate) hidden_by_color: bool,
}

pub(crate) struct NoCascade;

impl Cascade for NoCascade {
    type Paint = ();

    fn page(_: Option<&Self>, sink: &mut Sink<'_>, text: &str, base: &Site) -> Self {
        if find_ci(text, 0, "<", "style").is_some() {
            sink.missing(Stage::MarkupHtmlCss, base);
        }
        NoCascade
    }

    fn style_of(&mut self, _: Option<&Self>, _: &mut Sink<'_>, _: &Site, _: &Tag<'_>) -> Style {
        Style::default()
    }

    fn paint(sink: &mut Sink<'_>, base: &Site, style: &Style, _: Option<()>) -> Painted<()> {
        if style.paints() {
            sink.missing(Stage::MarkupHtmlCss, base);
        }
        Painted {
            paint: (),
            hidden_by_color: false,
        }
    }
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

pub(crate) struct Tag<'t> {
    pub(super) name: String,
    start: usize,
    end: usize,
    pub(super) attributes: Vec<Attribute<'t>>,
}

pub(crate) struct Attribute<'t> {
    pub(super) name: String,
    pub(super) value: &'t str,
    start: usize,
}

impl Tag<'_> {
    pub(super) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value)
    }
}

const VOID: Words = Words("base link meta img embed source track area param input col br wbr hr");
const RAW_TEXT: Words = Words("script style textarea title xmp");
const BLOCKS: Words = Words(
    "p div li ul ol h1 h2 h3 h4 h5 h6 td th tr table section article header footer nav aside blockquote pre br hr dd dt dl figure figcaption main form body html head option caption summary details address fieldset legend",
);
const TEXT_ATTRIBUTES: Words = Words(
    "title alt aria-label aria-description aria-roledescription aria-placeholder placeholder summary label longdesc srcdoc",
);
const URL_ATTRIBUTES: Words = Words("href src action formaction data xlink:href poster background");
const LOADS_SRC: Words = Words("img image video audio source iframe embed input");

pub(super) fn find_ci(text: &str, from: usize, prefix: &str, name: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len()).find(|&at| {
        let rest = bytes.get(at..).unwrap_or_default();
        rest.starts_with(prefix.as_bytes())
            && rest
                .get(prefix.len()..prefix.len() + name.len())
                .is_some_and(|word| word.eq_ignore_ascii_case(name.as_bytes()))
    })
}

struct Tokens<'t> {
    text: &'t str,
    at: usize,
    raw_until: Option<&'static str>,
}

enum Step<'t> {
    Token(Token<'t>),
    Skip,
    Done,
}

impl<'t> Tokens<'t> {
    fn find_from(&self, from: usize, needle: &str) -> Option<usize> {
        self.text
            .get(from..)?
            .find(needle)
            .map(|offset| from + offset)
    }

    fn text_to(&mut self, start: usize, end: Option<usize>) -> Step<'t> {
        let end = end.unwrap_or(self.text.len());
        self.at = end;
        Step::Token(Token::Text {
            start,
            raw: self.text.get(start..end).unwrap_or(""),
        })
    }

    fn body_until(&mut self, from: usize, close: &str) -> &'t str {
        let (body_end, end) = match self.find_from(from, close) {
            Some(at) => (at, at + close.len()),
            None => (self.text.len(), self.text.len()),
        };
        self.at = end;
        self.text.get(from..body_end).unwrap_or("")
    }

    fn step(&mut self) -> Step<'t> {
        let text = self.text;
        let start = self.at;
        if start >= text.len() {
            return Step::Done;
        }
        if let Some(name) = self.raw_until.take() {
            let end = find_ci(text, start, "</", name);
            return self.text_to(start, end);
        }
        let Some(rest) = text.get(start..) else {
            return Step::Done;
        };
        if !rest.starts_with('<') {
            let end = self.find_from(start, "<");
            return self.text_to(start, end);
        }
        if rest.starts_with("<!--") {
            let body = self.body_until(start + 4, "-->");
            return Step::Token(Token::Comment {
                start,
                end: self.at,
                body,
            });
        }
        if rest.starts_with("<![CDATA[") {
            let raw = self.body_until(start + 9, "]]>");
            return Step::Token(Token::Text {
                start: start + 9,
                raw,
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
            let end = self.find_from(start + 1, "<");
            return self.text_to(start, end);
        }
        let tag = parse_tag(text, start);
        self.at = tag.end;
        self.raw_until = RAW_TEXT.get(&tag.name);
        Step::Token(Token::Start(tag))
    }
}

fn tag_name(text: &str) -> String {
    let end = text
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_' | b'.')))
        .unwrap_or(text.len());
    text.get(..end).unwrap_or("").to_ascii_lowercase()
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

struct Frame<P> {
    name: String,
    paint: P,
}

struct Hidden {
    depth: usize,
    start: usize,
    end: usize,
    text: String,
}

const MAX_DEPTH: usize = 512;

const TOO_DEEP: &str = "The elements nest more than 512 levels deep, so the scan did not read the style of the deeper elements.";

struct Walker<'s, 'o, 'b, C: Cascade> {
    sink: &'s mut Sink<'o>,
    base: &'b Site,
    mode: Mode,
    sheets: Option<&'b C>,
    page: C,
    stack: Vec<Frame<C::Paint>>,
    hidden: Option<Hidden>,
    block: VisibleBlock,
    script: bool,
    too_deep: bool,
}

pub(crate) fn scan<C: Cascade>(
    sink: &mut Sink<'_>,
    text: &str,
    mode: Mode,
    sheets: Option<&C>,
    base: &Site,
) {
    let page = C::page(sheets, sink, text, base);
    let mut walker = Walker {
        sink,
        base,
        mode,
        sheets,
        page,
        stack: Vec::new(),
        hidden: None,
        block: VisibleBlock::default(),
        script: false,
        too_deep: false,
    };
    let mut tokens = Tokens {
        text,
        at: 0,
        raw_until: None,
    };
    loop {
        match tokens.step() {
            Step::Token(token) => walker.token(token),
            Step::Skip => {}
            Step::Done => break,
        }
    }
    walker.close_hidden();
    walker.flush();
}

impl<C: Cascade> Walker<'_, '_, '_, C> {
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
        let raw_rule = match parent {
            Some("script") => {
                if self.script && !raw.trim().is_empty() {
                    self.active_script(start, start + raw.len(), raw);
                }
                Some(rules::HTML_HIDDEN)
            }
            Some("style" | "xmp") => Some(rules::HTML_HIDDEN),
            Some("title") => Some(rules::HTML_META),
            _ => None,
        };
        if let Some(rule) = raw_rule {
            self.check_hidden(rule, start, start + raw.len(), raw);
            return;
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
        let Some(position) = self.stack.iter().rposition(|frame| frame.name == name) else {
            return;
        };
        self.stack.truncate(position);
        if self
            .hidden
            .as_ref()
            .is_some_and(|hidden| hidden.depth >= position)
        {
            self.close_hidden();
        }
        if BLOCKS.contains(name) {
            self.flush();
        }
    }

    /// HTML lets a page omit some end tags (HTML, clause 13.1.2.4).
    fn close_implied(&mut self, name: &str) {
        let Some(top) = self.stack.last().map(|frame| frame.name.clone()) else {
            return;
        };
        let (new, open) = (optional_end_group(name), optional_end_group(&top));
        let implied = new.is_some()
            && (new == open || (new == Some(EndGroup::Row) && open == Some(EndGroup::Cell)));
        let paragraph = top == "p" && BLOCKS.contains(name) && !matches!(name, "br" | "hr");
        if implied || paragraph {
            self.end(&top);
        }
    }

    fn start(&mut self, tag: &Tag<'_>) {
        self.close_implied(&tag.name);
        if BLOCKS.contains(&tag.name) {
            self.flush();
        }
        self.attributes(tag);
        if tag.name == "script" {
            self.script = may_run_script(tag);
            if self.script
                && let Some(src) = tag.attribute("src")
            {
                self.active_script(tag.start, tag.end, src);
            }
        }
        if VOID.contains(&tag.name) {
            return;
        }
        if self.stack.len() >= MAX_DEPTH {
            if !self.too_deep {
                self.too_deep = true;
                self.sink
                    .incomplete(&self.base.sub(tag.start, tag.end), TOO_DEEP.to_owned());
            }
            return;
        }
        let mut style = self.page.style_of(self.sheets, self.sink, self.base, tag);
        if let Some(inline) = tag.attribute("style") {
            style.add(&decode_entities(inline));
        }
        let parent = self.stack.last().map(|frame| frame.paint);
        let Painted {
            paint,
            hidden_by_color,
        } = C::paint(self.sink, self.base, &style, parent);
        self.stack.push(Frame {
            name: tag.name.clone(),
            paint,
        });
        if self.hidden.is_some() {
            return;
        }
        let hidden_by_markup = tag.attribute("hidden").is_some()
            || tag
                .attribute("aria-hidden")
                .is_some_and(|value| decode_entities(value).trim().eq_ignore_ascii_case("true"))
            || matches!(tag.name.as_str(), "template" | "noscript");
        if style.hides() || hidden_by_color || hidden_by_markup {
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
                        "The {name} attribute of the <{}> element runs a script.",
                        tag.name
                    ),
                );
            }
            let rule = if tag.name == "meta" && name == "content" {
                Some(rules::HTML_META)
            } else if TEXT_ATTRIBUTES.contains(name)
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
            if URL_ATTRIBUTES.contains(name) {
                self.url(tag, name, &site, &decode_entities(attribute.value));
            }
        }
    }

    fn url(&mut self, tag: &Tag<'_>, name: &str, site: &Site, url: &str) {
        let loads = match name {
            "src" => LOADS_SRC.contains(&tag.name),
            "href" => matches!(tag.name.as_str(), "link" | "image"),
            _ => matches!(name, "background" | "poster"),
        };
        let owner = format!("{name} attribute of the <{}> element", tag.name);
        check_url(self.sink, site, url, &owner, loads);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EndGroup {
    ListItem,
    Definition,
    OptionItem,
    Cell,
    Row,
}

fn optional_end_group(name: &str) -> Option<EndGroup> {
    weavon_ast::match_name! { name,
        "li" => Some(EndGroup::ListItem),
        "dt" | "dd" => Some(EndGroup::Definition),
        "option" => Some(EndGroup::OptionItem),
        "td" | "th" => Some(EndGroup::Cell),
        "tr" => Some(EndGroup::Row),
        _ => None,
    }
}

/// A browser runs a script with no type, the type `module`, or a JavaScript
/// MIME type (HTML, clause 4.12.1, and MIME Sniffing, clause 4.6). A data
/// block, such as `application/ld+json`, does not run.
fn may_run_script(tag: &Tag<'_>) -> bool {
    let Some(kind) = tag.attribute("type") else {
        return true;
    };
    let kind = decode_entities(kind).trim().to_ascii_lowercase();
    let essence = kind.split(';').next().unwrap_or("").trim();
    let javascript = |subtype: &str| {
        matches!(
            subtype.strip_prefix("x-").unwrap_or(subtype),
            "javascript" | "ecmascript"
        )
    };
    match essence.split_once('/') {
        None => matches!(essence, "" | "module"),
        Some(("application", subtype)) => javascript(subtype),
        Some(("text", subtype)) => {
            javascript(subtype)
                || matches!(subtype, "jscript" | "livescript")
                || subtype.strip_prefix("javascript1.").is_some_and(|minor| {
                    weavon_ast::is_name!(minor, "0" | "1" | "2" | "3" | "4" | "5")
                })
        }
        Some(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_DEPTH, TOO_DEEP, may_run_script, parse_tag};

    #[test]
    fn each_javascript_type_may_run() {
        let runs = |kind: &str| may_run_script(&parse_tag(&format!("<script type='{kind}'>"), 0));
        for kind in [
            "",
            "module",
            " Text/JavaScript ; charset=utf-8",
            "application/ecmascript",
            "application/javascript",
            "application/x-ecmascript",
            "application/x-javascript",
            "text/ecmascript",
            "text/javascript",
            "text/javascript1.0",
            "text/javascript1.1",
            "text/javascript1.2",
            "text/javascript1.3",
            "text/javascript1.4",
            "text/javascript1.5",
            "text/jscript",
            "text/livescript",
            "text/x-ecmascript",
            "text/x-javascript",
        ] {
            assert!(runs(kind), "{kind}");
        }
        for kind in [
            "application/ld+json",
            "text/javascript1.6",
            "application/jscript",
            "text/x-x-javascript",
            "x-javascript",
            "javascript",
            "text/javascript/x",
            "image/javascript",
        ] {
            assert!(!runs(kind), "{kind}");
        }
    }

    #[test]
    fn the_depth_note_names_the_depth_limit() {
        assert!(TOO_DEEP.contains(&format!(" {MAX_DEPTH} ")), "{TOO_DEEP}");
    }
}
