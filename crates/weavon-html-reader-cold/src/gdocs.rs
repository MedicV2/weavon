//! Google Docs HTML normalization for native mode.
//!
//! Google Docs HTML exports and clipboard fragments wrap ordinary prose in
//! generated `.cN` classes, inline `style="..."` spans, `google.com/url?q=...`
//! redirect wrappers, comment superscript anchors (`#cmnt1` / `#cmnt_ref1`),
//! and random heading identifiers (`id="h.xxx"`).
//!
//! In native mode only (never in `--compat=pandoc`), `is_google_docs_html`
//! detects those markers and [`normalize_google_docs_html`] rewrites the token
//! stream into clean semantic HTML before the standard HTML reader parses it.

use std::borrow::Cow;
use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

use weavon_archive::media::decode_percent_bytes;
use weavon_ast::{Inline, Text};
use weavon_core::shared::{IdentifierSet, auto_identifier};
use weavon_core::{Extension, Extensions};
use weavon_tagsoup::{
    BorrowedTokenKind, BorrowedTokens, escape_into, render_close, render_comment, render_open,
};

/// Maximum open-element stack depth tracked during normalization.
const MAX_STACK_DEPTH: usize = 512;

/// Maximum byte length of a decoded Google redirect target URL.
const MAX_REDIRECT_URL_BYTES: usize = 8_192;

/// Vertical alignment script mode derived from Google Docs CSS `vertical-align`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    None,
    Super,
    Sub,
}

/// Semantic inline formatting derived from Google Docs CSS classes and inline styles.
///
/// Uses tri-state `Option<bool>` / `Option<Script>` fields so an inline declaration
/// such as `font-style: normal`, `font-weight: 400`, `text-decoration: none`, or
/// `vertical-align: baseline` clears an inherited class style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct InlineStyle {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    mono: Option<bool>,
    script: Option<Script>,
}

impl InlineStyle {
    fn merge(&mut self, other: Self) {
        if other.bold.is_some() {
            self.bold = other.bold;
        }
        if other.italic.is_some() {
            self.italic = other.italic;
        }
        if other.underline.is_some() {
            self.underline = other.underline;
        }
        if other.strike.is_some() {
            self.strike = other.strike;
        }
        if other.mono.is_some() {
            self.mono = other.mono;
        }
        if other.script.is_some() {
            self.script = other.script;
        }
    }

    fn semantic_tags(self) -> Vec<&'static str> {
        let mut tags = Vec::new();
        if self.bold == Some(true) {
            tags.push("strong");
        }
        if self.italic == Some(true) {
            tags.push("em");
        }
        if self.underline == Some(true) {
            tags.push("u");
        }
        if self.strike == Some(true) {
            tags.push("del");
        }
        match self.script {
            Some(Script::Super) => tags.push("sup"),
            Some(Script::Sub) => tags.push("sub"),
            Some(Script::None) | None => {}
        }
        if self.mono == Some(true) {
            tags.push("code");
        }
        tags
    }
}

/// Verifies candidate Google Docs markers against the tokenized HTML structure
/// so body text and comments cannot trigger normalization.
#[cold]
#[inline(never)]
pub fn verify_google_docs_tokens(input: &str) -> bool {
    let (tokens, _) = weavon_tagsoup::tokenize_compact(input);
    let mut in_style = false;
    let mut has_style_tag = false;
    let mut has_utf8_meta = false;
    let mut has_doc_content = false;
    let mut has_body_doc_content = false;
    let mut has_gdocs_css = false;
    let mut has_gdocs_struct = false;
    let mut has_c_class = false;
    let mut has_google_redirect = false;

    for token in &tokens.tokens {
        match token.kind() {
            weavon_tagsoup::CompactKind::Open => {
                let name = tokens.resolve(input, token.text);
                if name.eq_ignore_ascii_case("style") {
                    in_style = true;
                    has_style_tag = true;
                }
                let is_meta = name.eq_ignore_ascii_case("meta");
                let is_body = name.eq_ignore_ascii_case("body");
                for attr in tokens
                    .attrs
                    .get(token.attr_range().as_range())
                    .unwrap_or(&[])
                {
                    let key = tokens.resolve(input, attr.key);
                    let val = tokens.resolve(input, attr.value);
                    if key.eq_ignore_ascii_case("id") {
                        if val.starts_with("docs-internal-guid-") {
                            return true;
                        }
                        if is_gdocs_heading_id(val) || val.starts_with("cmnt_ref") {
                            has_gdocs_struct = true;
                        }
                    } else if key.eq_ignore_ascii_case("class") {
                        for cls in val.split_whitespace() {
                            if cls.starts_with("lst-kix_") {
                                return true;
                            }
                            if cls == "doc-content" {
                                has_doc_content = true;
                                if is_body {
                                    has_body_doc_content = true;
                                }
                            } else if cls.strip_prefix('c').is_some_and(|digits| {
                                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                            }) {
                                has_c_class = true;
                            }
                        }
                    } else if key.eq_ignore_ascii_case("href") {
                        if val.starts_with("#cmnt") {
                            has_gdocs_struct = true;
                        } else if val.contains("google.com/url?q=") {
                            has_google_redirect = true;
                        }
                    } else if is_meta
                        && key.eq_ignore_ascii_case("content")
                        && val.trim().eq_ignore_ascii_case("text/html; charset=utf-8")
                    {
                        has_utf8_meta = true;
                    }
                }
            }
            weavon_tagsoup::CompactKind::Close => {
                if tokens
                    .resolve(input, token.text)
                    .eq_ignore_ascii_case("style")
                {
                    in_style = false;
                }
            }
            weavon_tagsoup::CompactKind::Text if in_style => {
                let css = tokens.resolve(input, token.text);
                if css.contains("lst-kix_") {
                    return true;
                }
                if css.contains("doc-content") {
                    has_doc_content = true;
                }
                if css.contains(".c0{") || css.contains(".c1{") || css.contains(".c0 {") {
                    has_gdocs_css = true;
                }
            }
            weavon_tagsoup::CompactKind::Text | weavon_tagsoup::CompactKind::Comment => {}
        }
    }

    if has_style_tag
        && has_doc_content
        && (has_gdocs_css || has_c_class || has_google_redirect || has_gdocs_struct)
    {
        return true;
    }
    if has_body_doc_content && (has_c_class || has_google_redirect || has_gdocs_struct) {
        return true;
    }
    if !has_gdocs_css && !has_utf8_meta {
        return false;
    }
    if has_gdocs_struct {
        return true;
    }
    has_gdocs_css && (has_c_class || has_google_redirect)
}

/// Rewrites Google Docs HTML into clean semantic HTML before standard parsing.
///
/// The rewrite:
/// - unwraps `google.com/url?q=...` redirect links,
/// - collapses `<span style="...">` and `.cN` class wrappers into semantic
///   `<strong>`, `<em>`, `<del>`, and `<code>` elements while stripping noisy
///   empty/styling spans and `<b id="docs-internal-guid-...">` wrappers,
/// - strips Google Docs comment superscript anchors (`#cmnt1` / `#cmnt_ref1`),
/// - strips random Google Docs heading identifiers (`id="h.xxx"`) so heading
///   auto-identifiers normalize cleanly, and
/// - removes generated `cN` / `doc-content` / `lst-kix_*` classes and inline
///   `style` clutter.
#[cold]
#[inline(never)]
pub fn normalize_google_docs_html(input: &str) -> String {
    let tokens = weavon_tagsoup::tokenize_borrowed(input);
    let css_map = extract_css_styles(&tokens);
    let heading_id_map = extract_heading_id_map(&tokens);
    let mut out = String::with_capacity(input.len());

    enum StackEntry {
        /// A normal tag that was emitted verbatim.
        Emit(String),
        /// A rewritten wrapper (e.g. `<span>` or guid `<b>`) whose close tag
        /// emits these closing tags in order (empty means unwrap completely).
        CloseTags {
            source: String,
            emit: Vec<&'static str>,
        },
        /// A skipped subtree (e.g. `<style>` or comment anchor `<sup>`).
        Skip(String),
    }

    let mut stack: Vec<StackEntry> = Vec::new();
    let mut skip_depth: usize = 0;

    let mut idx = 0usize;
    while idx < tokens.tokens.len() {
        let token = tokens.tokens.at(idx);
        match &token.kind {
            BorrowedTokenKind::Text(text) => {
                if skip_depth == 0 {
                    escape_into(text, &mut out);
                }
            }
            BorrowedTokenKind::Comment(comment) => {
                if skip_depth == 0 {
                    render_comment(comment, &mut out);
                }
            }
            BorrowedTokenKind::Open(name, attr_range) => {
                let lower = name.to_ascii_lowercase();
                let attrs = tokens.attrs.get(attr_range.as_range()).unwrap_or(&[]);

                if skip_depth > 0 {
                    if !is_void_or_decl(&lower) && stack.len() < MAX_STACK_DEPTH {
                        stack.push(StackEntry::Skip(lower));
                        skip_depth += 1;
                    }
                    idx += 1;
                    continue;
                }

                if lower == "style" {
                    if stack.len() < MAX_STACK_DEPTH {
                        stack.push(StackEntry::Skip(lower));
                        skip_depth = 1;
                    }
                    idx += 1;
                    continue;
                }

                // Strip Google Docs comment anchor superscripts:
                // `<sup><a href="#cmnt1" id="cmnt_ref1">[a]</a></sup>`
                if lower == "sup" && is_comment_sup(&tokens, idx) {
                    if stack.len() < MAX_STACK_DEPTH {
                        stack.push(StackEntry::Skip(lower));
                        skip_depth = 1;
                    }
                    idx += 1;
                    continue;
                }

                // Strip bare comment reference links `<a href="#cmnt..." id="cmnt_ref...">`
                // and back-reference markers `<a href="#cmnt_ref..." id="cmnt...">`.
                if lower == "a" && is_comment_anchor_attrs(attrs) {
                    if stack.len() < MAX_STACK_DEPTH {
                        stack.push(StackEntry::Skip(lower));
                        skip_depth = 1;
                    }
                    idx += 1;
                    continue;
                }

                // Google Docs clipboard wraps whole documents in
                // `<b id="docs-internal-guid-..." style="font-weight:normal;">`.
                if lower == "b" && is_gdocs_guid_b(attrs, &css_map) {
                    if stack.len() < MAX_STACK_DEPTH {
                        stack.push(StackEntry::CloseTags {
                            source: lower,
                            emit: Vec::new(),
                        });
                    }
                    idx += 1;
                    continue;
                }

                if lower == "span" {
                    let style = resolve_inline_style(attrs, &css_map);
                    let semantic = style.semantic_tags();
                    for &tag in &semantic {
                        render_open(tag, &[], &mut out);
                    }
                    if stack.len() < MAX_STACK_DEPTH {
                        let mut close = semantic;
                        close.reverse();
                        stack.push(StackEntry::CloseTags {
                            source: lower,
                            emit: close,
                        });
                    }
                    idx += 1;
                    continue;
                }

                let cleaned = clean_element_attrs(&lower, attrs, &heading_id_map);
                render_open(name, &cleaned, &mut out);
                if !is_void_or_decl(&lower) && stack.len() < MAX_STACK_DEPTH {
                    stack.push(StackEntry::Emit(lower));
                }
            }
            BorrowedTokenKind::Close(name) => {
                let lower = name.to_ascii_lowercase();
                if let Some(pos) = stack.iter().rposition(|entry| match entry {
                    StackEntry::Emit(tag)
                    | StackEntry::CloseTags { source: tag, .. }
                    | StackEntry::Skip(tag) => tag == &lower,
                }) {
                    while stack.len() > pos {
                        if let Some(entry) = stack.pop() {
                            match entry {
                                StackEntry::Skip(_) => {
                                    skip_depth = skip_depth.saturating_sub(1);
                                }
                                StackEntry::CloseTags { emit, .. } => {
                                    if skip_depth == 0 {
                                        for tag in emit {
                                            render_close(tag, &mut out);
                                        }
                                    }
                                }
                                StackEntry::Emit(tag) => {
                                    if skip_depth == 0 {
                                        render_close(&tag, &mut out);
                                    }
                                }
                            }
                        }
                    }
                } else if skip_depth == 0 && !is_void_or_decl(&lower) {
                    render_close(name, &mut out);
                }
            }
        }
        idx += 1;
    }

    // Close any unclosed semantic wrappers cleanly.
    while let Some(entry) = stack.pop() {
        match entry {
            StackEntry::Skip(_) => {
                skip_depth = skip_depth.saturating_sub(1);
            }
            StackEntry::CloseTags { emit, .. } if skip_depth == 0 => {
                for tag in emit {
                    render_close(tag, &mut out);
                }
            }
            _ => {}
        }
    }

    out
}

/// Unwraps a Google Docs redirect URL (`https://www.google.com/url?q=...&sa=D...`).
///
/// Returns the clean target URL when the input is a Google redirect with a safe
/// `q` query parameter, otherwise returns `href` unchanged.
#[cold]
#[inline(never)]
pub fn unwrap_google_redirect(href: &str) -> Cow<'_, str> {
    let trimmed = href.trim();
    let lower = trimmed.to_ascii_lowercase();
    let is_google_redirect = lower.starts_with("https://www.google.com/url?")
        || lower.starts_with("http://www.google.com/url?")
        || lower.starts_with("https://google.com/url?")
        || lower.starts_with("http://google.com/url?")
        || lower.starts_with("//www.google.com/url?");
    if !is_google_redirect {
        return Cow::Borrowed(href);
    }
    let Some((_, query)) = trimmed.split_once('?') else {
        return Cow::Borrowed(href);
    };
    let mut target: Option<&str> = None;
    for part in query.split('&') {
        let part = part.strip_prefix("amp;").unwrap_or(part);
        if let Some(val) = part.strip_prefix("q=") {
            target = Some(val);
            break;
        }
    }
    let Some(raw) = target.filter(|v| !v.is_empty()) else {
        return Cow::Borrowed(href);
    };
    let Some(bytes) = decode_percent_bytes(raw, MAX_REDIRECT_URL_BYTES) else {
        return Cow::Borrowed(href);
    };
    let Ok(decoded) = String::from_utf8(bytes) else {
        return Cow::Borrowed(href);
    };
    let decoded_trimmed = decoded.trim();
    if decoded_trimmed.is_empty() || is_unsafe_scheme(decoded_trimmed) {
        return Cow::Borrowed(href);
    }
    Cow::Owned(decoded_trimmed.to_owned())
}

fn is_unsafe_scheme(url: &str) -> bool {
    let compact: String = url
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    compact.starts_with("javascript:")
        || compact.starts_with("vbscript:")
        || compact.starts_with("data:")
}

fn is_void_or_decl(lower: &str) -> bool {
    lower.starts_with(['!', '?'])
        || weavon_ast::is_name!(
            lower,
            "area"
                | "base"
                | "br"
                | "col"
                | "embed"
                | "hr"
                | "img"
                | "input"
                | "link"
                | "meta"
                | "param"
                | "source"
                | "track"
                | "wbr"
        )
}

fn attr_value<'a>(attrs: &'a [(Cow<'a, str>, Cow<'a, str>)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_ref())
}

fn is_comment_anchor_attrs(attrs: &[(Cow<'_, str>, Cow<'_, str>)]) -> bool {
    let id = attr_value(attrs, "id").unwrap_or("");
    let href = attr_value(attrs, "href").unwrap_or("");
    id.starts_with("cmnt_ref")
        || (id.starts_with("cmnt") && href.starts_with("#cmnt"))
        || (href.starts_with("#cmnt") && id.is_empty() && href.len() > 5)
}

fn is_comment_sup(tokens: &BorrowedTokens<'_>, sup_idx: usize) -> bool {
    let mut i = sup_idx + 1;
    while i < tokens.tokens.len() {
        match &tokens.tokens[i].kind {
            BorrowedTokenKind::Text(t) if t.trim().is_empty() => i += 1,
            BorrowedTokenKind::Open(name, range) if name.eq_ignore_ascii_case("a") => {
                let attrs = tokens.attrs.get(range.as_range()).unwrap_or(&[]);
                return is_comment_anchor_attrs(attrs);
            }
            _ => return false,
        }
    }
    false
}

fn is_gdocs_guid_b(
    attrs: &[(Cow<'_, str>, Cow<'_, str>)],
    css_map: &HashMap<String, InlineStyle>,
) -> bool {
    if attr_value(attrs, "id").is_some_and(|id| id.starts_with("docs-internal-guid-")) {
        return true;
    }
    resolve_inline_style(attrs, css_map).bold == Some(false)
}

fn resolve_inline_style(
    attrs: &[(Cow<'_, str>, Cow<'_, str>)],
    css_map: &HashMap<String, InlineStyle>,
) -> InlineStyle {
    let mut style = InlineStyle::default();
    if let Some(classes) = attr_value(attrs, "class") {
        for class in classes.split_whitespace() {
            if let Some(&class_style) = css_map.get(class) {
                style.merge(class_style);
            }
        }
    }
    if let Some(inline_css) = attr_value(attrs, "style") {
        style.merge(parse_declarations(inline_css));
    }
    style
}

fn extract_css_styles(tokens: &BorrowedTokens<'_>) -> HashMap<String, InlineStyle> {
    let mut map = HashMap::new();
    let mut in_style = false;
    let mut css_buf = String::new();
    for token in &tokens.tokens {
        match &token.kind {
            BorrowedTokenKind::Open(name, _) if name.eq_ignore_ascii_case("style") => {
                in_style = true;
                css_buf.clear();
            }
            BorrowedTokenKind::Close(name) if name.eq_ignore_ascii_case("style") => {
                in_style = false;
                parse_css_rules(&css_buf, &mut map);
                css_buf.clear();
            }
            BorrowedTokenKind::Text(text) if in_style => {
                css_buf.push_str(text);
            }
            _ => {}
        }
    }
    if in_style && !css_buf.is_empty() {
        parse_css_rules(&css_buf, &mut map);
    }
    map
}

fn parse_css_rules(css: &str, out: &mut HashMap<String, InlineStyle>) {
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let selectors = rest.at(..open).trim();
        let after_open = rest.at(open + 1..);
        let Some(close) = after_open.find('}') else {
            break;
        };
        let decls = after_open.at(..close);
        let style = parse_declarations(decls);
        if style != InlineStyle::default() {
            for sel in selectors.split(',') {
                let sel = sel.trim();
                // Handle `.c0`, `span.c0`, etc.
                if let Some(class_name) = sel.strip_prefix('.')
                    && is_simple_class_ident(class_name)
                {
                    out.entry(class_name.to_owned())
                        .and_modify(|existing| existing.merge(style))
                        .or_insert(style);
                } else if let Some(class_name) = sel.strip_prefix("span.")
                    && is_simple_class_ident(class_name)
                {
                    out.entry(class_name.to_owned())
                        .and_modify(|existing| existing.merge(style))
                        .or_insert(style);
                }
            }
        }
        rest = after_open.at(close + 1..);
    }
}

fn is_simple_class_ident(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn parse_declarations(decls: &str) -> InlineStyle {
    let mut style = InlineStyle::default();
    for decl in decls.split(';') {
        let Some((raw_prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let prop = raw_prop.trim().to_ascii_lowercase();
        let val = raw_val
            .trim()
            .trim_end_matches("!important")
            .trim()
            .to_ascii_lowercase();
        match prop.as_str() {
            "font-weight" => {
                if weavon_ast::is_name!(
                    val.as_str(),
                    "bold" | "bolder" | "600" | "700" | "800" | "900"
                ) {
                    style.bold = Some(true);
                } else if weavon_ast::is_name!(
                    val.as_str(),
                    "normal" | "lighter" | "100" | "200" | "300" | "400" | "500"
                ) {
                    style.bold = Some(false);
                }
            }
            "font-style" => {
                if val == "italic" || val == "oblique" {
                    style.italic = Some(true);
                } else if val == "normal" {
                    style.italic = Some(false);
                }
            }
            "text-decoration" | "text-decoration-line" => {
                let mut has_strike = false;
                let mut has_underline = false;
                let mut has_keyword = false;
                for tok in val.split_whitespace() {
                    weavon_ast::match_name! { tok,
                        "line-through" => {
                            has_strike = true;
                            has_keyword = true;
                        },
                        "underline" => {
                            has_underline = true;
                            has_keyword = true;
                        },
                        "none" | "overline" => {
                            has_keyword = true;
                        },
                        _ => {}
                    }
                }
                if has_keyword {
                    style.strike = Some(has_strike);
                    style.underline = Some(has_underline);
                }
            }
            "vertical-align" => {
                if val == "super" {
                    style.script = Some(Script::Super);
                } else if val == "sub" {
                    style.script = Some(Script::Sub);
                } else if weavon_ast::is_name!(
                    val.as_str(),
                    "baseline"
                        | "normal"
                        | "middle"
                        | "top"
                        | "bottom"
                        | "text-top"
                        | "text-bottom"
                ) {
                    style.script = Some(Script::None);
                }
            }
            "font-family" if !val.is_empty() => {
                style.mono = Some(is_monospace_font_family(&val));
            }
            _ => {}
        }
    }
    style
}

fn is_monospace_font_family(val_lower: &str) -> bool {
    const MONO_FAMILIES: &[&str] = &[
        "courier",
        "roboto mono",
        "consolas",
        "source code",
        "fira code",
        "inconsolata",
        "jetbrains mono",
        "menlo",
        "monaco",
        "monospace",
        "dejavu sans mono",
        "ubuntu mono",
        "ibm plex mono",
    ];
    MONO_FAMILIES.iter().any(|fam| val_lower.contains(fam))
}

fn is_gdocs_noise_class(class: &str) -> bool {
    if let Some(digits) = class.strip_prefix('c')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    class == "doc-content"
        || class.starts_with("lst-kix_")
        || class.starts_with("li-bullet-")
        || class == "subtitle"
        || class == "title"
}

fn is_gdocs_heading_id(id: &str) -> bool {
    id.starts_with("h.")
        && id.len() > 2
        && id
            .at(2..)
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_heading_tag(lower: &str) -> bool {
    weavon_ast::is_name!(lower, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn extract_heading_id_map(tokens: &BorrowedTokens<'_>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut ids = IdentifierSet::new();
    let auto_ext = Extensions::from_list(&[Extension::AutoIdentifiers]);
    let mut skip_stack: Vec<String> = Vec::new();
    let mut idx = 0usize;

    while idx < tokens.tokens.len() {
        match &tokens.tokens[idx].kind {
            BorrowedTokenKind::Open(name, range) => {
                let lower = name.to_ascii_lowercase();
                let attrs = tokens.attrs.get(range.as_range()).unwrap_or(&[]);
                if !skip_stack.is_empty() {
                    if !is_void_or_decl(&lower) && skip_stack.len() < MAX_STACK_DEPTH {
                        skip_stack.push(lower);
                    }
                    idx += 1;
                    continue;
                }
                if lower == "style"
                    || (lower == "sup" && is_comment_sup(tokens, idx))
                    || (lower == "a" && is_comment_anchor_attrs(attrs))
                {
                    skip_stack.push(lower);
                    idx += 1;
                    continue;
                }
                if is_heading_tag(&lower) {
                    let raw_id = attr_value(attrs, "id");
                    if let Some(explicit) = raw_id
                        && !explicit.is_empty()
                        && !is_gdocs_heading_id(explicit)
                        && !explicit.starts_with("docs-internal-guid-")
                    {
                        ids.register(explicit);
                    } else {
                        let text = collect_heading_text(tokens, idx, &lower);
                        let inlines = plain_text_inlines(&text);
                        let base = auto_identifier(&inlines, auto_ext);
                        let slug = ids.unique(&base);
                        if let Some(gdocs_id) = raw_id
                            && is_gdocs_heading_id(gdocs_id)
                        {
                            map.insert(gdocs_id.to_owned(), slug.into_string());
                        }
                    }
                }
            }
            BorrowedTokenKind::Close(name) => {
                let lower = name.to_ascii_lowercase();
                if let Some(pos) = skip_stack.iter().rposition(|tag| tag == &lower) {
                    skip_stack.truncate(pos);
                }
            }
            BorrowedTokenKind::Text(_) | BorrowedTokenKind::Comment(_) => {}
        }
        idx += 1;
    }
    map
}

fn collect_heading_text(tokens: &BorrowedTokens<'_>, start: usize, heading_tag: &str) -> String {
    let mut text = String::new();
    let mut skip_stack: Vec<String> = Vec::new();
    let mut i = start + 1;
    while i < tokens.tokens.len() {
        match &tokens.tokens[i].kind {
            BorrowedTokenKind::Open(name, range) => {
                let lower = name.to_ascii_lowercase();
                let attrs = tokens.attrs.get(range.as_range()).unwrap_or(&[]);
                if !skip_stack.is_empty() {
                    if !is_void_or_decl(&lower) && skip_stack.len() < MAX_STACK_DEPTH {
                        skip_stack.push(lower);
                    }
                    i += 1;
                    continue;
                }
                if is_heading_tag(&lower) {
                    break;
                }
                if lower == "style"
                    || (lower == "sup" && is_comment_sup(tokens, i))
                    || (lower == "a" && is_comment_anchor_attrs(attrs))
                {
                    skip_stack.push(lower);
                }
            }
            BorrowedTokenKind::Close(name) => {
                let lower = name.to_ascii_lowercase();
                if let Some(pos) = skip_stack.iter().rposition(|tag| tag == &lower) {
                    skip_stack.truncate(pos);
                } else if lower == heading_tag {
                    break;
                }
            }
            BorrowedTokenKind::Text(t) if skip_stack.is_empty() => {
                text.push_str(t);
            }
            _ => {}
        }
        i += 1;
    }
    text
}

fn plain_text_inlines(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for word in text.split_whitespace() {
        if !inlines.is_empty() {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str(text_from(word)));
    }
    inlines
}

fn clean_element_attrs(
    tag_lower: &str,
    attrs: &[(Cow<'_, str>, Cow<'_, str>)],
    heading_id_map: &HashMap<String, String>,
) -> Vec<(Text, Text)> {
    let mut out = Vec::with_capacity(attrs.len());
    for (k, v) in attrs {
        let key_lower = k.to_ascii_lowercase();
        if key_lower == "style" {
            continue;
        }
        if key_lower == "class" {
            let kept: Vec<&str> = v
                .split_whitespace()
                .filter(|cls| !is_gdocs_noise_class(cls))
                .collect();
            if !kept.is_empty() {
                out.push((text_from("class"), Text::from(kept.join(" "))));
            }
            continue;
        }
        if key_lower == "id" {
            if (is_heading_tag(tag_lower) && is_gdocs_heading_id(v))
                || v.starts_with("docs-internal-guid-")
            {
                continue;
            }
            out.push((text_from("id"), text_from(v.as_ref())));
            continue;
        }
        if key_lower == "href" && tag_lower == "a" {
            let unwrapped = unwrap_google_redirect(v);
            let final_href = if let Some(target_id) = unwrapped.strip_prefix('#')
                && let Some(slug) = heading_id_map.get(target_id)
            {
                Cow::Owned(weavon_ast::join_text!("#", slug))
            } else {
                unwrapped
            };
            out.push((text_from("href"), text_from(final_href.as_ref())));
            continue;
        }
        out.push((text_from(k.as_ref()), text_from(v.as_ref())));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_superscript_subscript_and_underline_styles() {
        let html = concat!(
            r#"<html><head><style type="text/css">"#,
            r#".c0{text-decoration:none;vertical-align:baseline}"#,
            r#".c1{vertical-align:super}"#,
            r#".c2{vertical-align:sub}"#,
            r#".c3{text-decoration:underline}"#,
            r#".c4{text-decoration:underline line-through}"#,
            r#".c5{text-decoration:line-through}"#,
            r#"</style></head><body class="doc-content"><p>"#,
            r#"x<span class="c1">2</span> + H<span class="c2">2</span>O "#,
            r#"<span class="c3">under</span> "#,
            r#"<span class="c3" style="text-decoration:none">plain</span> "#,
            r#"<span class="c4">both</span> "#,
            r#"<span class="c5" style="text-decoration:underline">swap</span> "#,
            r#"<span class="c1" style="vertical-align:baseline">reset</span> "#,
            r#"<span style="vertical-align:super;font-family:'Courier New'">k</span>"#,
            r#"</p></body></html>"#,
        );
        let out = normalize_google_docs_html(html);
        assert!(out.contains("x<sup>2</sup>"), "{out}");
        assert!(out.contains("H<sub>2</sub>O"), "{out}");
        assert!(out.contains("<u>under</u>"), "{out}");
        assert!(
            out.contains(" plain ") && !out.contains("<u>plain</u>"),
            "text-decoration:none must clear class underline: {out}"
        );
        assert!(out.contains("<u><del>both</del></u>"), "{out}");
        assert!(
            out.contains("<u>swap</u>") && !out.contains("<del>swap</del>"),
            "text-decoration:underline must clear class line-through: {out}"
        );
        assert!(
            out.contains(" reset ") && !out.contains("<sup>reset</sup>"),
            "vertical-align:baseline must clear class super: {out}"
        );
        assert!(
            out.contains("<sup><code>k</code></sup>"),
            "code must stay innermost inside sup: {out}"
        );
    }
}
