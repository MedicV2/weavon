//! Reads Confluence Storage Format XML.

use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;

use weavon_archive::xml::{XmlBudget, XmlElement, XmlNode, XmlOptions};
use weavon_ast::callout::CalloutKind;
use weavon_ast::{Pandoc, Text};
use weavon_core::{Context, ReaderOptions, Result};
use weavon_tagsoup::{BorrowedTokenKind, escape_into, render_close, render_open};

use crate::importers::{
    escape_html_attr, escape_html_text, is_html_void, read_html_fragment, slugify,
};

use super::MAX_XML_WALK_DEPTH;

pub(super) fn parse_storage_xml(
    xml: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let wrapped = wrap_storage_fragment(xml);
    let budget = XmlBudget::for_document(context);
    let xml_opts = XmlOptions {
        html_entities: true,
        extra_entities: None,
    };
    let html = match budget.parse(&wrapped, xml_opts) {
        Ok(doc) => {
            let mut out = String::with_capacity(xml.len());
            render_storage_children(&doc.root.children, 0, &mut out);
            out
        }
        Err(error) => {
            if let Some(refusal) = error.native_refusal("Confluence") {
                return Err(refusal);
            }
            // Lenient fallback for slightly malformed XHTML Storage Format fragments.
            storage_fallback_tagsoup(xml)
        }
    };
    read_html_fragment(&html, options, context)
}

fn wrap_storage_fragment(xml: &str) -> String {
    let mut body = xml.trim_start();
    // Strip leading `<?xml ... ?>` and `<!DOCTYPE ...>` declarations so HTML-wrapped
    // Confluence Storage Format fragments parse cleanly inside a namespace root.
    loop {
        if body
            .get(..5)
            .is_some_and(|head| head.eq_ignore_ascii_case("<?xml"))
            && let Some((_, tail)) = body.split_once("?>")
        {
            body = tail.trim_start();
            continue;
        }
        if body
            .get(..9)
            .is_some_and(|head| head.eq_ignore_ascii_case("<!doctype"))
            && let Some((_, tail)) = body.split_once('>')
        {
            body = tail.trim_start();
            continue;
        }
        break;
    }
    let normalized = self_close_html_void_tags(body);
    crate::util::cat3(
        r#"<confluence-root xmlns:ac="urn:atlassian:ac" xmlns:ri="urn:atlassian:ri" xmlns:at="urn:atlassian:at">"#,
        &normalized,
        "</confluence-root>",
    )
}

/// Self-closes unclosed HTML5 void tags (such as `<meta ...>`, `<br>`, `<hr>`, `<img>`)
/// outside CDATA sections and comments so HTML documents embedding `<ac:*>` macros parse
/// cleanly as XML.
fn self_close_html_void_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = input.at(i..);
        if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>").map_or(rest.len(), |pos| pos + 3);
            out.push_str(rest.at(..end));
            i += end;
            continue;
        }
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(rest.len(), |pos| pos + 3);
            out.push_str(rest.at(..end));
            i += end;
            continue;
        }
        if bytes[i] == b'<' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
            let name_start = i + 1;
            let mut name_end = name_start;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric()
                    || matches!(bytes[name_end], b'-' | b':' | b'_'))
            {
                name_end += 1;
            }
            let tag_name = input.at(name_start..name_end);
            // Scan to matching `>` respecting quoted attribute values and stopping at an unquoted `<`.
            let mut j = name_end;
            let mut quote: Option<(u8, usize)> = None;
            while j < bytes.len() {
                let b = bytes[j];
                match quote {
                    Some((q, _)) if b == q => quote = None,
                    Some(_) => {}
                    None if b == b'"' || b == b'\'' => quote = Some((b, j)),
                    None if b == b'>' || b == b'<' => break,
                    None => {}
                }
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'>' {
                let raw_tag = input.at(i..=j);
                let lower = tag_name.to_ascii_lowercase();
                let already_closed = input.at(name_end..j).trim_end().ends_with('/');
                if is_xhtml_void(&lower) && !already_closed {
                    out.push_str(input.at(i..j));
                    out.push_str(" />");
                } else {
                    out.push_str(raw_tag);
                }
                i = j + 1;
                continue;
            }
            if j < bytes.len() && bytes[j] == b'<' {
                out.push_str(input.at(i..j));
                i = j;
                continue;
            }
            if let Some((_, quote_pos)) = quote {
                out.push_str(input.at(i..=quote_pos));
                i = quote_pos + 1;
                continue;
            }
            out.push_str(rest);
            break;
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn render_storage_children(nodes: &[XmlNode], depth: usize, out: &mut String) {
    if depth >= MAX_XML_WALK_DEPTH {
        return;
    }
    for node in nodes {
        match node {
            XmlNode::Text(t) => out.push_str(&escape_html_text(t)),
            XmlNode::Element(el) => render_storage_element(el, depth + 1, out),
        }
    }
}

fn render_storage_element(el: &XmlElement, depth: usize, out: &mut String) {
    if depth >= MAX_XML_WALK_DEPTH {
        return;
    }
    let prefix = el.name.prefix.as_deref().unwrap_or("");
    let local = el.name.local.as_str();

    if prefix.eq_ignore_ascii_case("ac") {
        weavon_ast::match_name! { local,
            "structured-macro" | "macro" => {
                render_structured_macro(el, depth, out);
                return;
            },
            "task-list" => {
                out.push_str(r#"<ul class="task-list">"#);
                for child in &el.children {
                    if let XmlNode::Element(task) = child
                        && task.name.local == "task"
                    {
                        render_ac_task(task, depth + 1, out);
                    }
                }
                out.push_str("</ul>");
                return;
            },
            "task" => {
                out.push_str(r#"<ul class="task-list">"#);
                render_ac_task(el, depth + 1, out);
                out.push_str("</ul>");
                return;
            },
            "link" => {
                render_ac_link(el, depth, out);
                return;
            },
            "image" => {
                render_ac_image(el, out);
                return;
            },
            "layout" | "layout-section" | "layout-cell" | "rich-text-body" => {
                render_storage_children(&el.children, depth + 1, out);
                return;
            },
            "emoticon" => {
                if let Some(name) = xml_attr(el, "name") {
                    out.push_str(emoticon_text(name));
                }
                return;
            },
            _ => {
                render_storage_children(&el.children, depth + 1, out);
                return;
            }
        }
    }

    if prefix.eq_ignore_ascii_case("ri") {
        // Standalone `<ri:*>` outside `<ac:link>` / `<ac:image>`.
        if local == "attachment"
            && let Some(file) = xml_attr(el, "filename")
        {
            let href = safe_attachment_href(file);
            crate::util::push_parts(
                out,
                &[
                    r#"<a href=""#,
                    &escape_html_attr(&href),
                    r#"">"#,
                    &escape_html_text(file),
                    "</a>",
                ],
            );
        } else if local == "page"
            && let Some(title) = xml_attr(el, "content-title")
        {
            let href = crate::util::cat2(&slugify(title), ".html");
            crate::util::push_parts(
                out,
                &[
                    r#"<a href=""#,
                    &escape_html_attr(&href),
                    r#"">"#,
                    &escape_html_text(title),
                    "</a>",
                ],
            );
        } else if local == "user"
            && let Some(ident) = user_mention_ident(el)
        {
            push_user_mention(out, ident);
        }
        return;
    }

    if local == "confluence-root" {
        render_storage_children(&el.children, depth + 1, out);
        return;
    }

    // Standard XHTML element pass-through.
    let lower = local.to_ascii_lowercase();
    out.push('<');
    out.push_str(&lower);
    for (k, v) in &el.attrs {
        if k.prefix.is_some() {
            continue;
        }
        let k_lower = k.local.to_ascii_lowercase();
        if k_lower == "style" {
            continue;
        }
        out.push(' ');
        out.push_str(&k_lower);
        out.push_str("=\"");
        out.push_str(&escape_html_attr(v));
        out.push('"');
    }
    if is_xhtml_void(&lower) && el.children.is_empty() {
        out.push_str(" />");
        return;
    }
    out.push('>');
    if lower == "time"
        && xml_text_content(el).trim().is_empty()
        && let Some(dt) = xml_attr(el, "datetime")
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        out.push_str(&escape_html_text(dt));
    } else {
        render_storage_children(&el.children, depth + 1, out);
    }
    out.push_str("</");
    out.push_str(&lower);
    out.push('>');
}

fn render_structured_macro(el: &XmlElement, depth: usize, out: &mut String) {
    let macro_name = xml_attr(el, "name").unwrap_or("").to_ascii_lowercase();
    let mut params: HashMap<String, String> = HashMap::new();
    let mut rich_body: Option<&XmlElement> = None;
    let mut plain_body: Option<String> = None;

    for child in &el.children {
        if let XmlNode::Element(ch) = child {
            weavon_ast::match_name! { ch.name.local.as_str(),
                "parameter" => {
                    if let Some(pname) = xml_attr(ch, "name") {
                        params.insert(pname.to_ascii_lowercase(), xml_text_content(ch));
                    }
                },
                "rich-text-body" => rich_body = Some(ch),
                "plain-text-body" => plain_body = Some(xml_text_content(ch)),
                _ => {}
            }
        }
    }

    weavon_ast::match_name! { macro_name.as_str(),
        "info" | "note" | "warning" | "tip" | "caution" | "important" | "error" => {
            let kind = confluence_macro_to_callout_kind(&macro_name);
            let title = params
                .get("title")
                .map(|t| t.trim())
                .filter(|t| !t.is_empty());
            push_callout_open(out, kind.as_str(), title);
            if let Some(body) = rich_body {
                render_storage_children(&body.children, depth + 1, out);
            } else if let Some(text) = plain_body {
                crate::util::push_parts(out, &["<p>", &escape_html_text(&text), "</p>"]);
            }
            out.push_str("</div>");
        },
        "code" | "noformat" => {
            let lang = params
                .get("language")
                .map(|l| normalize_code_lang(l))
                .filter(|l| !l.is_empty());
            let code_text = plain_body
                .or_else(|| rich_body.map(xml_text_content))
                .unwrap_or_default();
            out.push_str("<pre>");
            push_code_open(out, lang.as_deref());
            crate::util::push_parts(out, &[&escape_html_text(&code_text), "</code></pre>"]);
        },
        "expand" => {
            let title = params
                .get("title")
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
                .unwrap_or("Details");
            crate::util::push_parts(
                out,
                &[
                    r#"<div class="expand" title=""#,
                    &escape_html_attr(title),
                    r#"">"#,
                ],
            );
            if let Some(body) = rich_body {
                render_storage_children(&body.children, depth + 1, out);
            } else if let Some(text) = plain_body {
                crate::util::push_parts(out, &["<p>", &escape_html_text(&text), "</p>"]);
            }
            out.push_str("</div>");
        },
        "toc" | "children" | "pagetree" | "recently-updated" => {
            // Navigation/TOC macros are stripped as boilerplate.
        },
        "panel" => {
            out.push_str(r#"<div class="panel""#);
            if let Some(t) = params
                .get("title")
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
            {
                crate::util::push_parts(out, &[r#" title=""#, &escape_html_attr(t), "\""]);
            }
            out.push('>');
            if let Some(body) = rich_body {
                render_storage_children(&body.children, depth + 1, out);
            }
            out.push_str("</div>");
        },
        "anchor" => {
            if let Some(name) = params.get("").or_else(|| params.get("name")) {
                let id = slugify(name);
                crate::util::push_parts(
                    out,
                    &[r#"<span id=""#, &escape_html_attr(&id), r#""></span>"#],
                );
            }
        },
        "status" => {
            if let Some(label) = params
                .get("title")
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
            {
                let colour = params
                    .get("colour")
                    .or_else(|| params.get("color"))
                    .map(|c| slugify(c))
                    .filter(|c| !c.is_empty());
                push_status_span(out, label, colour.as_deref());
            }
        },
        _ => {
            if let Some(body) = rich_body {
                render_storage_children(&body.children, depth + 1, out);
            } else if let Some(text) = plain_body {
                out.push_str("<pre><code>");
                out.push_str(&escape_html_text(&text));
                out.push_str("</code></pre>");
            }
        }
    }
}

fn render_ac_task(task: &XmlElement, depth: usize, out: &mut String) {
    let mut complete = false;
    let mut body: Option<&XmlElement> = None;
    for child in &task.children {
        if let XmlNode::Element(ch) = child {
            match ch.name.local.as_str() {
                "task-status" => {
                    let status = xml_text_content(ch);
                    complete = status.trim().eq_ignore_ascii_case("complete");
                }
                "task-body" => body = Some(ch),
                _ => {}
            }
        }
    }
    out.push_str("<li>");
    out.push_str(if complete { "☒ " } else { "☐ " });
    if let Some(body_el) = body {
        render_storage_children(&body_el.children, depth + 1, out);
    }
    out.push_str("</li>");
}

fn user_mention_ident(el: &XmlElement) -> Option<&str> {
    xml_attr(el, "username")
        .or_else(|| xml_attr(el, "userkey"))
        .or_else(|| xml_attr(el, "account-id"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn push_user_mention(out: &mut String, ident: &str) {
    if !ident.starts_with('@') {
        out.push('@');
    }
    out.push_str(&escape_html_text(ident));
}

fn render_ac_link(el: &XmlElement, depth: usize, out: &mut String) {
    let anchor = xml_attr(el, "anchor");
    let mut href = String::new();
    let mut default_label = String::new();
    let mut custom_plain: Option<String> = None;
    let mut custom_rich: Option<&XmlElement> = None;
    let mut is_user_mention = false;
    let mut user_ident: Option<String> = None;

    for child in &el.children {
        if let XmlNode::Element(ch) = child {
            weavon_ast::match_name! { ch.name.local.as_str(),
                "page" => {
                    if let Some(title) = xml_attr(ch, "content-title") {
                        href = format!("{}.html", slugify(title));
                        default_label = title.to_owned();
                    }
                },
                "attachment" => {
                    if let Some(file) = xml_attr(ch, "filename") {
                        href = safe_attachment_href(file);
                        default_label = file.to_owned();
                    }
                },
                "url" => {
                    if let Some(val) = xml_attr(ch, "value")
                        && !is_unsafe_url(val)
                    {
                        href = val.to_owned();
                        default_label = val.to_owned();
                    }
                },
                "user" => {
                    is_user_mention = true;
                    if let Some(ident) = user_mention_ident(ch) {
                        user_ident = Some(ident.to_owned());
                    }
                },
                "plain-text-link-body" => {
                    let txt = xml_text_content(ch);
                    if !txt.trim().is_empty() {
                        custom_plain = Some(txt);
                    }
                },
                "link-body" => custom_rich = Some(ch),
                _ => {}
            }
        }
    }

    if is_user_mention && href.is_empty() && anchor.is_none_or(str::is_empty) {
        if let Some(rich) = custom_rich {
            render_storage_children(&rich.children, depth + 1, out);
        } else if let Some(plain) = custom_plain {
            out.push_str(&escape_html_text(&plain));
        } else if let Some(ident) = user_ident {
            push_user_mention(out, &ident);
        }
        return;
    }

    if let Some(anc) = anchor.filter(|a| !a.is_empty()) {
        href.push('#');
        href.push_str(&slugify(anc));
        if default_label.is_empty() {
            default_label = anc.to_owned();
        }
    }
    if href.is_empty() {
        href = "#".to_owned();
    }

    crate::util::push_parts(out, &[r#"<a href=""#, &escape_html_attr(&href), r#"">"#]);
    if let Some(rich) = custom_rich {
        render_storage_children(&rich.children, depth + 1, out);
    } else if let Some(plain) = custom_plain {
        out.push_str(&escape_html_text(&plain));
    } else {
        out.push_str(&escape_html_text(&default_label));
    }
    out.push_str("</a>");
}

fn render_ac_image(el: &XmlElement, out: &mut String) {
    let mut src = String::new();
    let mut default_alt = String::new();

    for child in &el.children {
        if let XmlNode::Element(ch) = child {
            match ch.name.local.as_str() {
                "attachment" => {
                    if let Some(file) = xml_attr(ch, "filename") {
                        src = safe_attachment_href(file);
                        default_alt = file.to_owned();
                    }
                }
                "url" => {
                    if let Some(val) = xml_attr(ch, "value")
                        && !is_unsafe_url(val)
                    {
                        src = val.to_owned();
                    }
                }
                _ => {}
            }
        }
    }

    if src.is_empty() {
        return;
    }
    let alt = xml_attr(el, "alt")
        .or_else(|| xml_attr(el, "title"))
        .unwrap_or(&default_alt);
    crate::util::push_parts(
        out,
        &[
            r#"<img src=""#,
            &escape_html_attr(&src),
            r#"" alt=""#,
            &escape_html_attr(alt),
            r#"" />"#,
        ],
    );
}

#[inline(never)]
pub(super) fn push_callout_open(out: &mut String, kind_str: &str, title: Option<&str>) {
    crate::util::push_parts(
        out,
        &[
            r#"<div class="callout callout-"#,
            kind_str,
            r#"" kind=""#,
            kind_str,
            "\"",
        ],
    );
    if let Some(t) = title {
        crate::util::push_parts(out, &[r#" title=""#, &escape_html_attr(t), "\""]);
    }
    out.push('>');
}

#[inline(never)]
pub(super) fn push_code_open(out: &mut String, lang: Option<&str>) {
    match lang {
        Some(l) => crate::util::push_parts(
            out,
            &[r#"<code class="language-"#, &escape_html_attr(l), r#"">"#],
        ),
        None => out.push_str("<code>"),
    }
}

#[inline(never)]
fn push_status_span(out: &mut String, label: &str, colour: Option<&str>) {
    match colour {
        Some(c) if !c.is_empty() => crate::util::push_parts(
            out,
            &[
                r#"<span class="status status-"#,
                &escape_html_attr(c),
                r#"">"#,
                &escape_html_text(label),
                "</span>",
            ],
        ),
        _ => crate::util::push_parts(
            out,
            &[
                r#"<span class="status">"#,
                &escape_html_text(label),
                "</span>",
            ],
        ),
    }
}

fn storage_fallback_tagsoup(xml: &str) -> String {
    // Strip `<ac:...>` and `<ri:...>` wrappers gracefully while skipping `<ac:parameter>` metadata,
    // except preserving `<ac:structured-macro ac:name="status">` title/colour badges.
    #[derive(Default)]
    struct StatusMacro {
        title: String,
        colour: String,
    }
    enum MacroFrame {
        Status(StatusMacro),
        Other,
    }
    enum ParamCapture {
        Skip,
        StatusTitle,
        StatusColour,
    }
    let emit_status = |status: StatusMacro, out: &mut String| {
        let label = status.title.trim();
        if label.is_empty() {
            return;
        }
        let colour = slugify(&status.colour);
        push_status_span(out, label, Some(&colour));
    };

    let tokens = weavon_tagsoup::tokenize_borrowed(xml);
    let mut out = String::with_capacity(xml.len());
    let mut macros: Vec<MacroFrame> = Vec::new();
    let mut params: Vec<ParamCapture> = Vec::new();
    for token in &tokens.tokens {
        match &token.kind {
            BorrowedTokenKind::Text(t) => match params.last() {
                None => escape_into(t, &mut out),
                Some(ParamCapture::Skip) => {}
                Some(ParamCapture::StatusTitle) => {
                    if let Some(MacroFrame::Status(status)) = macros.last_mut() {
                        status.title.push_str(t);
                    }
                }
                Some(ParamCapture::StatusColour) => {
                    if let Some(MacroFrame::Status(status)) = macros.last_mut() {
                        status.colour.push_str(t);
                    }
                }
            },
            BorrowedTokenKind::Open(name, range) => {
                let raw_attrs = tokens.attrs.get(range.as_range()).unwrap_or(&[]);
                let ac_name = || {
                    raw_attrs
                        .iter()
                        .find(|(k, _)| {
                            k.eq_ignore_ascii_case("ac:name") || k.eq_ignore_ascii_case("name")
                        })
                        .map(|(_, v)| v.as_ref())
                };
                if name.eq_ignore_ascii_case("ac:structured-macro") {
                    if ac_name().is_some_and(|v| v.eq_ignore_ascii_case("status")) {
                        macros.push(MacroFrame::Status(StatusMacro::default()));
                    } else {
                        macros.push(MacroFrame::Other);
                    }
                    continue;
                }
                if name.eq_ignore_ascii_case("ac:parameter") {
                    let capture = if params.is_empty()
                        && matches!(macros.last(), Some(MacroFrame::Status(_)))
                    {
                        match ac_name() {
                            Some(n) if n.eq_ignore_ascii_case("title") => ParamCapture::StatusTitle,
                            Some(n)
                                if n.eq_ignore_ascii_case("colour")
                                    || n.eq_ignore_ascii_case("color") =>
                            {
                                ParamCapture::StatusColour
                            }
                            _ => ParamCapture::Skip,
                        }
                    } else {
                        ParamCapture::Skip
                    };
                    params.push(capture);
                    continue;
                }
                if !params.is_empty() || name.contains(':') {
                    continue;
                }
                let attrs: Vec<(Text, Text)> = raw_attrs
                    .iter()
                    .map(|(k, v)| {
                        (
                            weavon_core::shared::text_from(k.as_ref()),
                            weavon_core::shared::text_from(v.as_ref()),
                        )
                    })
                    .collect();
                render_open(name, &attrs, &mut out);
            }
            BorrowedTokenKind::Close(name) => {
                if name.eq_ignore_ascii_case("ac:parameter") {
                    params.pop();
                    continue;
                }
                if name.eq_ignore_ascii_case("ac:structured-macro") {
                    if let Some(MacroFrame::Status(status)) = macros.pop() {
                        emit_status(status, &mut out);
                    }
                    continue;
                }
                if params.is_empty() && !name.contains(':') {
                    render_close(name, &mut out);
                }
            }
            BorrowedTokenKind::Comment(_) => {}
        }
    }
    while let Some(frame) = macros.pop() {
        if let MacroFrame::Status(status) = frame {
            emit_status(status, &mut out);
        }
    }
    out
}

fn xml_attr<'a>(el: &'a XmlElement, local: &str) -> Option<&'a str> {
    el.attrs
        .iter()
        .find(|(k, _)| k.local.eq_ignore_ascii_case(local))
        .map(|(_, v)| v.as_str())
}

fn xml_text_content(el: &XmlElement) -> String {
    let mut out = String::new();
    let mut stack: Vec<&XmlNode> = el.children.iter().rev().collect();
    let mut steps = 0usize;
    while let Some(node) = stack.pop() {
        steps += 1;
        if steps > 100_000 {
            break;
        }
        match node {
            XmlNode::Text(t) => out.push_str(t),
            XmlNode::Element(ch) => {
                for grand in ch.children.iter().rev() {
                    stack.push(grand);
                }
            }
        }
    }
    out
}

fn safe_attachment_href(filename: &str) -> String {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let clean: String = base
        .chars()
        .filter(|&c| c != '\0' && c != '/' && c != '\\' && c != ':')
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "attachments/file".to_owned()
    } else {
        weavon_ast::join_text!("attachments/", clean)
    }
}

fn is_unsafe_url(url: &str) -> bool {
    let compact: String = url
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    compact.starts_with("javascript:") || compact.starts_with("vbscript:")
}

pub(super) fn is_xhtml_void(lower: &str) -> bool {
    is_html_void(lower)
}

pub(super) fn confluence_macro_to_callout_kind(name: &str) -> CalloutKind {
    weavon_ast::match_name! { name,
        "info" | "information" => CalloutKind::Info,
        "note" => CalloutKind::Note,
        "warning" => CalloutKind::Warning,
        "tip" | "hint" => CalloutKind::Tip,
        "caution" => CalloutKind::Caution,
        "important" => CalloutKind::Important,
        "error" | "danger" => CalloutKind::Danger,
        other => CalloutKind::parse(other),
    }
}

pub(super) fn normalize_code_lang(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    weavon_ast::match_name! { trimmed.as_str(),
        "py" => "python".to_owned(),
        "js" => "javascript".to_owned(),
        "ts" => "typescript".to_owned(),
        "sh" | "shell" => "bash".to_owned(),
        "rs" => "rust".to_owned(),
        "yml" => "yaml".to_owned(),
        "none" | "text" | "plain" => String::new(),
        other => other
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '#'))
            .collect(),
    }
}

fn emoticon_text(name: &str) -> &'static str {
    weavon_ast::match_name! { name,
        "tick" => "✅",
        "cross" => "❌",
        "warning" => "⚠️",
        "information" => "ℹ️",
        "light-on" => "💡",
        "question" => "❓",
        _ => "",
    }
}
