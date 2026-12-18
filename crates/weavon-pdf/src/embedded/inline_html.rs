//! Inline HTML in the embedded engine.
//!
//! The layout reads the raw HTML inlines of each inline list as style
//! changes: an open tag changes the style of the inlines after it, and the
//! matching close tag restores it. The supported tags are `<sup>`, `<sub>`,
//! `<u>`, `<ins>`, `<b>`, `<strong>`, `<i>`, `<em>`, `<s>`, `<del>`,
//! `<strike>`, `<mark>`, `<small>`, `<kbd>`, `<code>` and
//! `<span style="...">`, and `<br>` is a line break. Other raw HTML gives
//! the warning `W_PDF_RAW_HTML_IGNORED`. The pass needs no copy of the
//! document.

use weavon_ast::{Attr, Text};
use weavon_core::FormatId;
use weavon_core::shared::IntoText;
use weavon_tagsoup::{TokenKind, tokenize};

/// Returns `true` for a raw format that is HTML.
pub(super) fn is_html(format: &str) -> bool {
    matches!(
        FormatId::from_name(format.to_ascii_lowercase().as_str()),
        Some(FormatId::Html | FormatId::Html4 | FormatId::Html5)
    )
}

/// The style change of a supported tag.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Tag {
    Sup,
    Sub,
    Underline,
    Bold,
    Italic,
    Strike,
    /// `<ruby>` container for East Asian phonetic annotations.
    Ruby,
    /// `<rb>` ruby base segment.
    RubyBase,
    /// `<rt>` ruby annotation text drawn above the base.
    RubyText,
    /// `<rp>` fallback parentheses hidden when ruby rendering is supported.
    RubyParen,
    /// A span with classes and a `style` attribute, for example `mark`.
    Span(Attr),
}

/// One event of raw HTML.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Event {
    /// A supported open tag, by its lowercase name.
    Open(String, Tag),
    Close(String),
    Break,
    Text(Text),
    /// A tag that the engine does not support.
    Ignored(String),
}

fn classify(name: &str, attrs: &[(Text, Text)]) -> Option<Tag> {
    let class = |name: &str| Tag::Span(Attr::new("", vec![name.into_text()], vec![]));
    Some(weavon_ast::match_name! { name,
        "sup" => Tag::Sup,
        "sub" => Tag::Sub,
        "u" | "ins" => Tag::Underline,
        "b" | "strong" => Tag::Bold,
        "i" | "em" | "cite" | "var" => Tag::Italic,
        "s" | "del" | "strike" => Tag::Strike,
        "ruby" => Tag::Ruby,
        "rb" => Tag::RubyBase,
        "rt" => Tag::RubyText,
        "rp" => Tag::RubyParen,
        "mark" => class("mark"),
        "small" => class("small"),
        "kbd" | "code" | "samp" | "tt" => class("kbd"),
        "span" => {
            let mut attr = Attr::default();
            for (key, value) in attrs {
                match key.to_ascii_lowercase().as_str() {
                    "class" => attr
                        .classes
                        .extend(value.split_whitespace().map(Text::from)),
                    "style" => attr.attributes.push(("style".into_text(), value.clone())),
                    _ => {}
                }
            }
            Tag::Span(attr)
        },
        _ => return None,
    })
}

/// Returns `true` for a tag that changes the style of the inlines after it.
pub(super) fn is_style_tag(name: &str) -> bool {
    classify(name, &[]).is_some()
}

/// Returns `true` for an element whose content a PDF never shows, such as
/// `<script>`.
pub(super) fn is_inert(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "script" | "style" | "template" | "iframe" | "svg" | "math" | "head" | "title"
    )
}

/// Returns the events of a raw HTML inline. The content of an inert
/// element gives no event.
pub(super) fn events(html: &str) -> Vec<Event> {
    let mut out = Vec::new();
    let mut inert: Option<String> = None;
    for token in tokenize(html) {
        if let Some(skipped) = &inert {
            if matches!(&token.kind, TokenKind::Close(name) if name.eq_ignore_ascii_case(skipped)) {
                inert = None;
            }
            continue;
        }
        match token.kind {
            TokenKind::Open(name, attrs) => {
                let name = name.to_ascii_lowercase().to_string();
                if is_inert(&name) {
                    inert = Some(name.clone());
                    out.push(Event::Ignored(name));
                } else if name == "br" {
                    out.push(Event::Break);
                } else if let Some(tag) = classify(&name, &attrs) {
                    out.push(Event::Open(name, tag));
                } else {
                    out.push(Event::Ignored(name));
                }
            }
            TokenKind::Close(name) => {
                let name = name.to_ascii_lowercase().to_string();
                if name == "br" {
                    continue;
                }
                if classify(&name, &[]).is_some() {
                    out.push(Event::Close(name));
                } else {
                    out.push(Event::Ignored(name));
                }
            }
            TokenKind::Text(text) => out.push(Event::Text(text)),
            TokenKind::Comment(_) => {}
        }
    }
    out
}

/// Returns the tag names of raw HTML, for the warning.
pub(super) fn tag_names(html: &str) -> Vec<String> {
    tokenize(html)
        .into_iter()
        .filter_map(|token| match token.kind {
            TokenKind::Open(name, _) => Some(name.to_ascii_lowercase().to_string()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_supported_and_ignored_tags() {
        assert_eq!(events("<sup>"), vec![Event::Open("sup".into(), Tag::Sup)]);
        assert_eq!(events("</SUP>"), vec![Event::Close("sup".into())]);
        assert_eq!(events("<br/>"), vec![Event::Break]);
        assert_eq!(events("<abbr>"), vec![Event::Ignored("abbr".into())]);
        assert_eq!(
            events("<script>alert(1)</script>x"),
            vec![Event::Ignored("script".into()), Event::Text("x".into())]
        );
        let span = events("<span style=\"color: red\" class=\"a b\">");
        let [Event::Open(name, Tag::Span(attr))] = &span[..] else {
            panic!("{span:?}");
        };
        assert_eq!(name, "span");
        assert_eq!(attr.classes.len(), 2);
        assert_eq!(attr.attributes[0].1, "color: red");
        assert!(is_html("HTML5"));
    }
}
