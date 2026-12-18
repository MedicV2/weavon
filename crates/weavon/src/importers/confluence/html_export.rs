//! Reads the HTML of a Confluence space or page export.

use weavon_ast::callout::CalloutKind;
use weavon_ast::{Meta, MetaValue, Pandoc, Text};
use weavon_core::{Context, ReaderOptions, Result};
use weavon_tagsoup::{BorrowedTokenKind, BorrowedTokens, escape_into, render_close, render_open};

use crate::importers::{escape_html_attr, escape_html_text, meta_inlines, read_html_fragment};

use super::storage::{
    confluence_macro_to_callout_kind, is_xhtml_void, normalize_code_lang, push_callout_open,
    push_code_open,
};

pub(super) fn parse_confluence_html(
    html: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let rewritten = rewrite_confluence_html(html);
    let mut doc = read_html_fragment(&rewritten.html, options, context)?;
    apply_confluence_meta(&rewritten, &mut doc.meta);
    Ok(doc)
}

struct RewrittenConfluenceHtml {
    html: String,
    title: Option<String>,
    author: Option<String>,
    date: Option<String>,
}

fn apply_confluence_meta(info: &RewrittenConfluenceHtml, meta: &mut Meta) {
    if let Some(title) = &info.title
        && doc_meta_missing(meta, "title")
    {
        meta.insert("title", meta_inlines(title));
    }
    if let Some(author) = &info.author
        && doc_meta_missing(meta, "author")
    {
        meta.insert("author", MetaValue::MetaList(vec![meta_inlines(author)]));
    }
    if let Some(date) = &info.date
        && doc_meta_missing(meta, "date")
    {
        meta.insert("date", meta_inlines(date));
    }
}

fn doc_meta_missing(meta: &Meta, key: &str) -> bool {
    meta.get(key).is_none()
}

fn rewrite_confluence_html(input: &str) -> RewrittenConfluenceHtml {
    let tokens = weavon_tagsoup::tokenize_borrowed(input);
    let mut rewriter = ConfluenceHtmlRewriter {
        out: String::with_capacity(input.len()),
        title: None,
        author: None,
        date: None,
        stack: Vec::new(),
        skip_depth: 0,
        in_task_list: false,
    };
    for (i, token) in tokens.tokens.iter().enumerate() {
        match &token.kind {
            BorrowedTokenKind::Text(t) => {
                if rewriter.skip_depth == 0 {
                    escape_into(t, &mut rewriter.out);
                }
            }
            BorrowedTokenKind::Comment(_) => {}
            BorrowedTokenKind::Open(name, range) => {
                let attrs = tokens.attrs.get(range.as_range()).unwrap_or(&[]);
                rewriter.open_tag(&tokens, i, name, attrs);
            }
            BorrowedTokenKind::Close(name) => rewriter.close_tag(name),
        }
    }
    RewrittenConfluenceHtml {
        html: rewriter.out,
        title: rewriter.title,
        author: rewriter.author,
        date: rewriter.date,
    }
}

enum Frame {
    Normal(String),
    CloseTags {
        source: String,
        close: Vec<&'static str>,
    },
    Unwrap(String),
    Skip(String),
}

struct ConfluenceHtmlRewriter {
    out: String,
    title: Option<String>,
    author: Option<String>,
    date: Option<String>,
    stack: Vec<Frame>,
    skip_depth: usize,
    in_task_list: bool,
}

fn opens_element(lower: &str) -> bool {
    !is_xhtml_void(lower) && !lower.starts_with(['!', '?'])
}

fn is_chrome(lower: &str, id_attr: &str, class_attr: &str) -> bool {
    matches!(lower, "style" | "script")
        || weavon_ast::is_name!(
            id_attr,
            "breadcrumb-section" | "breadcrumbs" | "footer" | "footer-logo" | "navigation"
        )
        || has_cls(class_attr, "breadcrumbs")
        || has_cls(class_attr, "footer-body")
        || has_cls(class_attr, "page-navigation")
        || has_cls(class_attr, "noprint")
        || has_cls(class_attr, "aui-icon")
        || has_cls(class_attr, "expand-control")
        || has_cls(class_attr, "codeHeader")
}

fn is_wrapper(lower: &str, id_attr: &str, class_attr: &str) -> bool {
    (lower == "div"
        && (has_cls(class_attr, "confluence-information-macro-body")
            || has_cls(class_attr, "code")
            || has_cls(class_attr, "codeContent")
            || has_cls(class_attr, "table-wrap")
            || has_cls(class_attr, "expand-content")
            || id_attr == "main-content"
            || id_attr == "main"
            || id_attr == "content"
            || id_attr == "page"))
        || (lower == "span"
            && (has_cls(class_attr, "confluence-embedded-file-wrapper") || id_attr == "title-text"))
}

impl ConfluenceHtmlRewriter {
    fn push(&mut self, frame: Frame) {
        if self.stack.len() < 512 {
            if matches!(frame, Frame::Skip(_)) {
                self.skip_depth += 1;
            }
            self.stack.push(frame);
        }
    }

    fn open_tag(
        &mut self,
        tokens: &BorrowedTokens<'_>,
        i: usize,
        name: &str,
        attrs: &[(std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>)],
    ) {
        let lower = name.to_ascii_lowercase();
        let frame = if self.skip_depth > 0 {
            opens_element(&lower).then_some(Frame::Skip(lower))
        } else {
            self.open_element(tokens, i, name, lower, attrs)
        };
        if let Some(frame) = frame {
            self.push(frame);
        }
    }

    fn open_element(
        &mut self,
        tokens: &BorrowedTokens<'_>,
        i: usize,
        name: &str,
        lower: String,
        attrs: &[(std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>)],
    ) -> Option<Frame> {
        let id_attr = find_attr(attrs, "id").unwrap_or("");
        let class_attr = find_attr(attrs, "class").unwrap_or("");

        if is_chrome(&lower, id_attr, class_attr) {
            return opens_element(&lower).then_some(Frame::Skip(lower));
        }

        // Extract author/date from `.page-metadata`, then strip chrome.
        if has_cls(class_attr, "page-metadata") {
            let meta_text = collect_elem_text(tokens, i, &lower);
            let (parsed_author, parsed_date) = parse_confluence_page_metadata(&meta_text);
            if self.author.is_none() {
                self.author = parsed_author;
            }
            if self.date.is_none() {
                self.date = parsed_date;
            }
            return Some(Frame::Skip(lower));
        }

        // Capture `#title-heading` as document title (still render as H1).
        if id_attr == "title-heading" && self.title.is_none() {
            let t = collect_elem_text(tokens, i, &lower);
            if !t.is_empty() {
                self.title = Some(t);
            }
        }

        // Confluence callout macro div:
        // `<div class="confluence-information-macro confluence-information-macro-warning">`
        if lower == "div"
            && let Some(kind) = detect_confluence_callout_class(class_attr)
        {
            let macro_title = peek_child_with_class_text(tokens, i, "div", "title");
            push_callout_open(&mut self.out, kind.as_str(), macro_title.as_deref());
            return Some(Frame::CloseTags {
                source: lower,
                close: vec!["div"],
            });
        }

        // Skip redundant `.title` paragraph inside callout macro (already moved to `title="..."`).
        if (lower == "p" || lower == "div")
            && has_cls(class_attr, "title")
            && self
                .stack
                .iter()
                .any(|f| matches!(f, Frame::CloseTags { close, .. } if close.as_slice() == ["div"]))
        {
            return Some(Frame::Skip(lower));
        }

        // Confluence expand container: `<div class="expand-container">`.
        if lower == "div" && has_cls(class_attr, "expand-container") {
            let expand_title = peek_child_with_class_text(tokens, i, "div", "expand-control-text")
                .unwrap_or_else(|| "Details".to_owned());
            crate::util::push_parts(
                &mut self.out,
                &[
                    r#"<div class="expand" title=""#,
                    &escape_html_attr(&expand_title),
                    r#"">"#,
                ],
            );
            return Some(Frame::CloseTags {
                source: lower,
                close: vec!["div"],
            });
        }

        // Confluence code block `<pre class="syntaxhighlighter-pre" data-syntaxhighlighter-params="brush: rust; ...">`.
        if lower == "pre"
            && (has_cls(class_attr, "syntaxhighlighter-pre")
                || find_attr(attrs, "data-syntaxhighlighter-params").is_some())
        {
            let lang = find_attr(attrs, "data-syntaxhighlighter-params")
                .and_then(parse_syntaxhighlighter_brush)
                .or_else(|| {
                    class_attr
                        .split_whitespace()
                        .find_map(|c| c.strip_prefix("language-"))
                        .map(normalize_code_lang)
                })
                .filter(|l| !l.is_empty());
            self.out.push_str("<pre>");
            push_code_open(&mut self.out, lang.as_deref());
            return Some(Frame::CloseTags {
                source: lower,
                close: vec!["code", "pre"],
            });
        }

        if is_wrapper(&lower, id_attr, class_attr) {
            return Some(Frame::Unwrap(lower));
        }

        // Confluence inline task lists `<ul class="inline-task-list">`.
        if lower == "ul" && has_cls(class_attr, "inline-task-list") {
            self.in_task_list = true;
            self.out.push_str(r#"<ul class="task-list">"#);
            return Some(Frame::Normal(lower));
        }

        if lower == "li" && self.in_task_list {
            self.out.push_str("<li>");
            let checked = has_cls(class_attr, "checked")
                || find_attr(attrs, "data-inline-task-checked")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true"));
            self.out.push_str(if checked { "☒ " } else { "☐ " });
            return Some(Frame::Normal(lower));
        }

        // Preserve Confluence `<time datetime="..."></time>` date lozenges when empty.
        if lower == "time"
            && let Some(dt) = find_attr(attrs, "datetime")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            && is_empty_element_next(tokens, i, "time")
        {
            let cleaned = clean_confluence_html_attrs(attrs);
            render_open(name, &cleaned, &mut self.out);
            self.out.push_str(&escape_html_text(dt));
            return Some(Frame::Normal(lower));
        }

        // Pass through with cleaned Confluence table/style noise removed.
        let cleaned = clean_confluence_html_attrs(attrs);
        render_open(name, &cleaned, &mut self.out);
        opens_element(&lower).then_some(Frame::Normal(lower))
    }

    fn close_tag(&mut self, name: &str) {
        let lower = name.to_ascii_lowercase();
        if lower == "ul" {
            self.in_task_list = false;
        }
        if let Some(pos) = self.stack.iter().rposition(|f| match f {
            Frame::Normal(t)
            | Frame::CloseTags { source: t, .. }
            | Frame::Unwrap(t)
            | Frame::Skip(t) => t == &lower,
        }) {
            while self.stack.len() > pos {
                if let Some(frame) = self.stack.pop() {
                    match frame {
                        Frame::Skip(_) => {
                            self.skip_depth = self.skip_depth.saturating_sub(1);
                        }
                        Frame::Unwrap(_) => {}
                        Frame::CloseTags { close, .. } if self.skip_depth == 0 => {
                            for tag in close {
                                render_close(tag, &mut self.out);
                            }
                        }
                        Frame::Normal(tag) if self.skip_depth == 0 => {
                            render_close(&tag, &mut self.out);
                        }
                        _ => {}
                    }
                }
            }
        } else if self.skip_depth == 0 && !is_xhtml_void(&lower) {
            render_close(name, &mut self.out);
        }
    }
}

fn find_attr<'a>(
    attrs: &'a [(std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>)],
    key: &str,
) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_ref())
}

fn has_cls(class_attr: &str, target: &str) -> bool {
    class_attr
        .split_whitespace()
        .any(|c| c.eq_ignore_ascii_case(target))
}

fn detect_confluence_callout_class(class_attr: &str) -> Option<CalloutKind> {
    if has_cls(class_attr, "confluence-information-macro") {
        for cls in class_attr.split_whitespace() {
            if let Some(suffix) = cls.strip_prefix("confluence-information-macro-") {
                return Some(confluence_macro_to_callout_kind(
                    &suffix.to_ascii_lowercase(),
                ));
            }
        }
        return Some(CalloutKind::Info);
    }
    if has_cls(class_attr, "aui-message") {
        for cls in class_attr.split_whitespace() {
            if let Some(suffix) = cls.strip_prefix("aui-message-") {
                return Some(confluence_macro_to_callout_kind(
                    &suffix.to_ascii_lowercase(),
                ));
            }
        }
        return Some(CalloutKind::Info);
    }
    None
}

fn parse_syntaxhighlighter_brush(params: &str) -> Option<String> {
    for part in params.split(';') {
        if let Some((k, v)) = part.split_once(':')
            && k.trim().eq_ignore_ascii_case("brush")
        {
            let lang = normalize_code_lang(v);
            if !lang.is_empty() {
                return Some(lang);
            }
        }
    }
    None
}

fn clean_confluence_html_attrs(
    attrs: &[(std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>)],
) -> Vec<(Text, Text)> {
    const NOISE_CLASSES: &str = "confluenceTable confluenceTh confluenceTd confluenceTr confluence-embedded-image relative-table wrapped";
    let mut out = Vec::with_capacity(attrs.len());
    for (k, v) in attrs {
        let lower = k.to_ascii_lowercase();
        if lower == "style"
            || lower.starts_with("data-confluence")
            || lower.starts_with("data-linked-resource")
        {
            continue;
        }
        if lower == "class" {
            let kept: Vec<&str> = v
                .split_whitespace()
                .filter(|cls| {
                    !NOISE_CLASSES
                        .split(' ')
                        .any(|n| n.eq_ignore_ascii_case(cls))
                })
                .collect();
            if !kept.is_empty() {
                out.push((
                    weavon_core::shared::text_from("class"),
                    weavon_core::shared::text_owned(kept.join(" ")),
                ));
            }
            continue;
        }
        out.push((
            weavon_core::shared::text_from(k.as_ref()),
            weavon_core::shared::text_from(v.as_ref()),
        ));
    }
    out
}

fn collect_elem_text(tokens: &BorrowedTokens<'_>, start: usize, tag_lower: &str) -> String {
    let mut out = String::new();
    let mut depth = 1usize;
    let mut i = start + 1;
    while depth > 0
        && let Some(tok) = tokens.tokens.get(i)
    {
        match &tok.kind {
            BorrowedTokenKind::Open(n, _) if n.eq_ignore_ascii_case(tag_lower) => depth += 1,
            BorrowedTokenKind::Close(n) if n.eq_ignore_ascii_case(tag_lower) => depth -= 1,
            BorrowedTokenKind::Text(t) => out.push_str(t),
            _ => {}
        }
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn peek_child_with_class_text(
    tokens: &BorrowedTokens<'_>,
    start: usize,
    parent_tag: &str,
    target_class: &str,
) -> Option<String> {
    let mut depth = 1usize;
    let mut i = start + 1;
    while depth > 0
        && let Some(tok) = tokens.tokens.get(i)
    {
        match &tok.kind {
            BorrowedTokenKind::Open(n, range) => {
                let attrs = tokens.attrs.get(range.as_range()).unwrap_or(&[]);
                let cls = find_attr(attrs, "class").unwrap_or("");
                if has_cls(cls, target_class) {
                    let lower = n.to_ascii_lowercase();
                    let txt = collect_elem_text(tokens, i, &lower);
                    if !txt.is_empty() {
                        return Some(txt);
                    }
                }
                if n.eq_ignore_ascii_case(parent_tag) {
                    depth += 1;
                }
            }
            BorrowedTokenKind::Close(n) if n.eq_ignore_ascii_case(parent_tag) => {
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Extracts `(author, date)` from Confluence export `.page-metadata` text,
/// such as `"Created by Alice Smith, last modified by Bob on Jan 15, 2026"`.
fn parse_confluence_page_metadata(text: &str) -> (Option<String>, Option<String>) {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = normalized.to_ascii_lowercase();

    let author = lower.find("created by ").and_then(|pos| {
        let rest = normalized.get(pos + "created by ".len()..)?;
        let rest_lower = rest.to_ascii_lowercase();
        let end = [rest_lower.find(" on "), rest.find(',')]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(rest.len());
        let name = rest.get(..end)?.trim();
        (!name.is_empty()).then(|| name.to_owned())
    });

    let date = lower
        .rfind(" on ")
        .and_then(|pos| normalized.get(pos + " on ".len()..))
        .map(|s| s.trim().trim_end_matches('.'))
        .filter(|d| !d.is_empty())
        .map(str::to_owned);

    (author, date)
}

fn is_empty_element_next(tokens: &BorrowedTokens<'_>, start: usize, tag_lower: &str) -> bool {
    let mut i = start + 1;
    while let Some(tok) = tokens.tokens.get(i) {
        match &tok.kind {
            BorrowedTokenKind::Text(t) if t.trim().is_empty() => i += 1,
            BorrowedTokenKind::Close(n) if n.eq_ignore_ascii_case(tag_lower) => return true,
            _ => return false,
        }
    }
    false
}
