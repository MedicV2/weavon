//! Main content extraction: keeps the main article of a web page and removes
//! navigation, footers, side bars, scripts, and styles (ADR 34 item 6).
//!
//! The extraction works on the `weavon-tagsoup` tokens in four steps.
//!
//! 1. Build a small element tree. Each node holds the range of tokens that it
//!    covers. The tree has a depth limit and a node limit, and all walks are
//!    loops, so hostile input cannot use too much memory or stack.
//! 2. Mark boilerplate subtrees as removed.
//! 3. Score each container by its text density, its punctuation, its link
//!    text ratio, and its semantic tag, and select the best container.
//! 4. Render the tokens of the selected container, without the removed
//!    subtrees, as an HTML fragment for the normal reader.

use weavon_ast::slicing::SliceExt as _;
use weavon_core::Result;
use weavon_core::shared::IntoText;
use weavon_tagsoup::{
    BorrowedAttr, BorrowedToken, BorrowedTokenKind, BorrowedTokens, escape_into, render_close,
    render_open, render_open_borrowed,
};

fn attribute<'a>(
    attrs: &'a [(std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>)],
    name: &str,
) -> Option<&'a str> {
    attrs
        .iter()
        .find_map(|(k, v)| (k == name).then_some(v.as_ref()))
}

/// The settings of the main content extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainContentOptions {
    /// Keeps the document `<title>` as the `title` metadata when the
    /// selected content has no `<h1>`.
    pub preserve_title: bool,
    /// The smallest count of non-space characters that a container must hold
    /// to be a candidate. A page with no such container keeps its full body.
    pub min_text_len: usize,
}

impl Default for MainContentOptions {
    fn default() -> Self {
        MainContentOptions {
            preserve_title: true,
            min_text_len: 80,
        }
    }
}

/// Returns the main content of an HTML page as an HTML fragment.
///
/// The output has no boilerplate subtrees. When `preserve_title` is true and
/// the selected content has no `<h1>`, the output starts with a `<head>`
/// that holds the document `<title>`. The function is deterministic.
#[cold]
#[inline(never)]
pub fn extract_main_html(html: &str, main_opts: &MainContentOptions) -> String {
    extract(html, main_opts, &|| Ok(())).unwrap_or_default()
}

/// The largest depth of the element tree. A deeper element becomes part of
/// its deepest ancestor in the tree.
const MAX_DEPTH: usize = 512;
/// The largest count of elements in the tree. Later elements become part of
/// the element that is open.
const MAX_NODES: usize = 500_000;
/// The count of tokens between two deadline checks.
#[cfg(any(test, feature = "test-hooks"))]
pub const CHECK_EVERY: usize = 1024;
/// The count of tokens between two deadline checks.
#[cfg(not(any(test, feature = "test-hooks")))]
const CHECK_EVERY: usize = 1024;
/// The largest count of open elements that a close tag looks through.
const CLOSE_SCAN: usize = 128;
/// The smallest count of characters in a block that gives points.
const MIN_BLOCK_LEN: usize = 25;
/// The link text ratio above which a container gets a large penalty.
const LINK_HEAVY: f64 = 0.45;

/// Deadline callback.
pub type Check<'a> = &'a dyn Fn() -> Result<()>;

/// Extracts the main HTML fragment with a periodic deadline check.
#[cold]
#[inline(never)]
pub fn extract(html: &str, main_opts: &MainContentOptions, check: Check<'_>) -> Result<String> {
    check()?;
    let mut tokens = weavon_tagsoup::tokenize_borrowed(html);
    canonicalize(&mut tokens);
    let tree = Tree::build(&tokens, check)?;
    let mut analysis = tree.analyze(Level::Strict, main_opts, check)?;
    if analysis.text.copy_at(ROOT) == 0 {
        let lenient = tree.analyze(Level::Lenient, main_opts, check)?;
        if lenient.text.copy_at(ROOT) > 0 {
            analysis = lenient;
        }
    }
    let selected = tree.select(&analysis);
    Ok(tree.render(&analysis, selected, main_opts))
}

/// The index of the synthetic root node, which covers all tokens.
const ROOT: usize = 0;

struct Node {
    /// The index of the open tag. The root has none.
    open: Option<usize>,
    parent: usize,
    /// The first token of the element.
    start: usize,
    /// The token after the element.
    end: usize,
    /// The index of the close tag that ends the element.
    close: Option<usize>,
    /// Non-space characters of the text tokens directly in the element.
    chars: usize,
    /// Commas and sentence marks in the text tokens directly in the element.
    punct: usize,
}

struct Tree<'a> {
    tokens: &'a BorrowedTokens<'a>,
    nodes: Vec<Node>,
}

impl<'a> Tree<'a> {
    fn build(tokens: &'a BorrowedTokens<'a>, check: Check<'_>) -> Result<Self> {
        let slice = tokens.tokens.as_slice();
        let mut tree = Tree {
            tokens,
            nodes: vec![Node {
                open: None,
                parent: ROOT,
                start: 0,
                end: slice.len(),
                close: None,
                chars: 0,
                punct: 0,
            }],
        };
        let mut stack = vec![ROOT];
        for (index, token) in slice.iter().enumerate() {
            if index % CHECK_EVERY == 0 {
                check()?;
            }
            match &token.kind {
                BorrowedTokenKind::Open(name, _) => {
                    if name.starts_with(['!', '?']) {
                        continue;
                    }
                    tree.close_implied(name, &mut stack, index);
                    if tree.nodes.len() >= MAX_NODES || stack.len() > MAX_DEPTH {
                        continue;
                    }
                    let parent = stack.last().copied().unwrap_or(ROOT);
                    let node = tree.nodes.len();
                    let void = is_void(name);
                    let end = match slice.get(index + 1) {
                        Some(BorrowedToken {
                            kind: BorrowedTokenKind::Close(close),
                            ..
                        }) if void && close == name => index + 2,
                        _ if void => index + 1,
                        _ => slice.len(),
                    };
                    tree.nodes.push(Node {
                        open: Some(index),
                        parent,
                        start: index,
                        end,
                        close: None,
                        chars: 0,
                        punct: 0,
                    });
                    if !void {
                        stack.push(node);
                    }
                }
                BorrowedTokenKind::Close(name) => {
                    let floor = stack.len().saturating_sub(CLOSE_SCAN).max(1);
                    let found = (floor..stack.len())
                        .rev()
                        .find(|&at| tree.name(stack.copy_at(at)) == name);
                    if let Some(at) = found {
                        for &inner in &stack[at + 1..] {
                            tree.nodes[inner].end = index;
                        }
                        let node = tree.nodes.at_mut(stack.copy_at(at));
                        node.end = index + 1;
                        node.close = Some(index);
                        stack.truncate(at);
                    }
                }
                BorrowedTokenKind::Text(text) => {
                    let owner = stack.last().copied().unwrap_or(ROOT);
                    let node = tree.nodes.at_mut(owner);
                    node.chars += text.chars().filter(|c| !c.is_whitespace()).count();
                    node.punct += text
                        .chars()
                        .filter(|c| matches!(c, ',' | '.' | '!' | '?' | ';'))
                        .count();
                }
                BorrowedTokenKind::Comment(_) => {}
            }
        }
        Ok(tree)
    }

    /// Closes the open elements that an open tag ends without a close tag,
    /// for example a `<p>` before a `<div>`, or an `<li>` before an `<li>`.
    fn close_implied(&mut self, name: &str, stack: &mut Vec<usize>, index: usize) {
        let (targets, through): (&[&str], fn(&str) -> bool) = match name {
            "li" => (&["li"], |open| {
                !weavon_ast::is_name!(open, "ul" | "ol" | "menu")
            }),
            "dt" | "dd" => (&["dt", "dd"], |open| open != "dl"),
            "tr" => (&["tr", "td", "th"], |open| {
                !weavon_ast::is_name!(open, "table" | "thead" | "tbody" | "tfoot")
            }),
            "td" | "th" => (&["td", "th"], |open| !matches!(open, "tr" | "table")),
            "option" => (&["option"], |open| open != "select"),
            _ if closes_paragraph(name) => (&["p"], is_inline),
            _ => return,
        };
        loop {
            let floor = stack.len().saturating_sub(CLOSE_SCAN).max(1);
            let mut found = None;
            for at in (floor..stack.len()).rev() {
                let open = self.name(stack.copy_at(at));
                if targets.contains(&open) {
                    found = Some(at);
                    break;
                }
                if !through(open) {
                    break;
                }
            }
            let Some(at) = found else { return };
            for &inner in &stack[at..] {
                self.nodes[inner].end = index;
            }
            stack.truncate(at);
            // A new row also ends the cell and then the row before it.
            if name != "tr" {
                return;
            }
        }
    }

    fn name(&self, node: usize) -> &str {
        match self.attributes(node) {
            Some((name, _)) => name,
            None => "",
        }
    }

    fn attributes(&self, node: usize) -> Option<(&str, &[BorrowedAttr<'a>])> {
        let open = self.nodes.at(node).open?;
        match &self.tokens.tokens[open].kind {
            BorrowedTokenKind::Open(name, attr_range) => {
                Some((name, self.tokens.attrs(*attr_range)))
            }
            _ => None,
        }
    }

    fn analyze(
        &self,
        level: Level,
        main_opts: &MainContentOptions,
        check: Check<'_>,
    ) -> Result<Analysis> {
        let count = self.nodes.len();
        let mut removed = vec![false; count];
        let mut in_link = vec![false; count];
        // The nearest ancestor or self that is not an inline element.
        let mut block = vec![ROOT; count];
        // The nearest strict ancestor that is a candidate container.
        let mut container = vec![ROOT; count];
        for node in 1..count {
            if node % CHECK_EVERY == 0 {
                check()?;
            }
            let parent = self.nodes.at(node).parent;
            let (name, attributes) = self.attributes(node).unwrap_or_default();
            *removed.at_mut(node) =
                removed.copy_at(parent) || is_boilerplate(name, attributes, level);
            *in_link.at_mut(node) = in_link.copy_at(parent) || name == "a";
            *block.at_mut(node) = if is_inline(name) {
                block.copy_at(parent)
            } else {
                node
            };
            *container.at_mut(node) = if is_container(self.name(parent)) {
                parent
            } else {
                container.copy_at(parent)
            };
        }
        let mut text = vec![0; count];
        let mut links = vec![0; count];
        let mut has_h1 = vec![false; count];
        let mut block_text = vec![0; count];
        let mut block_links = vec![0; count];
        let mut block_punct = vec![0; count];
        for node in (0..count).rev() {
            if removed.copy_at(node) {
                continue;
            }
            let Node { chars, punct, .. } = self.nodes[node];
            text[node] += chars;
            let link = if in_link[node] { chars } else { 0 };
            links[node] += link;
            has_h1[node] |= self.name(node) == "h1";
            let owner = block[node];
            block_text[owner] += chars;
            block_links[owner] += link;
            block_punct[owner] += punct;
            if node != ROOT {
                let parent = self.nodes.at(node).parent;
                *text.at_mut(parent) += text.copy_at(node);
                *links.at_mut(parent) += links.copy_at(node);
                *has_h1.at_mut(parent) |= has_h1.copy_at(node);
            }
        }
        // Each block with enough text gives points to its container, and
        // half of the points to the container of that container.
        let mut points = vec![0.0_f64; count];
        for node in 0..count {
            let name = self.name(node);
            if removed.copy_at(node)
                || block_text.copy_at(node) < MIN_BLOCK_LEN
                || !(is_paragraph(name) || is_container(name))
            {
                continue;
            }
            let chars = block_text.copy_at(node) as f64;
            let ratio = block_links.copy_at(node) as f64 / chars;
            let value =
                (1.0 + block_punct.copy_at(node) as f64 + (chars / 100.0).min(3.0)) * (1.0 - ratio);
            let first = if is_container(name) {
                node
            } else {
                container.copy_at(node)
            };
            *points.at_mut(first) += value;
            if first != ROOT {
                *points.at_mut(container.copy_at(first)) += value / 2.0;
            }
        }
        let scores = (0..count)
            .map(|node| {
                let (name, attributes) = self.attributes(node).unwrap_or_default();
                if removed.copy_at(node)
                    || !is_candidate(name, attributes)
                    || text.copy_at(node) == 0
                {
                    return None;
                }
                if text.copy_at(node) < main_opts.min_text_len {
                    return None;
                }
                let ratio = links.copy_at(node) as f64 / text.copy_at(node) as f64;
                let mut score = points.copy_at(node) * (1.0 - ratio);
                if ratio > LINK_HEAVY {
                    score *= 0.2;
                }
                Some(score + bonus(name, attributes))
            })
            .collect();
        Ok(Analysis {
            removed,
            text,
            has_h1,
            scores,
        })
    }

    /// Selects the node whose content the output keeps.
    fn select(&self, analysis: &Analysis) -> usize {
        let mut best: Option<(usize, f64)> = None;
        for (node, score) in analysis.scores.iter().enumerate() {
            if let Some(score) = *score
                && score > 0.0
                && best.is_none_or(|(_, top)| score > top)
            {
                best = Some((node, score));
            }
        }
        if let Some((node, _)) = best {
            // An `<article>` ancestor is the semantic edge of the content, so
            // its heading and its byline stay with the text.
            let mut at = node;
            while at != ROOT {
                if self.name(at) == "article" {
                    return at;
                }
                at = self.nodes.at(at).parent;
            }
            return node;
        }
        (1..self.nodes.len())
            .find(|&node| self.name(node) == "body" && !analysis.removed.copy_at(node))
            .unwrap_or(ROOT)
    }

    fn render(
        &self,
        analysis: &Analysis,
        selected: usize,
        main_opts: &MainContentOptions,
    ) -> String {
        let mut out = String::new();
        let title = (main_opts.preserve_title && !analysis.has_h1.copy_at(selected))
            .then(|| self.title())
            .flatten();
        let base = (1..self.nodes.len()).find_map(|node| match self.attributes(node) {
            Some(("base", attributes)) => attribute(attributes, "href"),
            _ => None,
        });
        if title.is_some() || base.is_some() {
            out.push_str("<head>");
            if let Some(title) = &title {
                out.push_str("<title>");
                escape_into(title, &mut out);
                out.push_str("</title>");
            }
            if let Some(href) = base {
                render_open("base", &[("href".into_text(), href.into_text())], &mut out);
            }
            out.push_str("</head>");
        }
        let node = self.nodes.at(selected);
        let (from, to) = match node.open {
            Some(open) => (open + 1, node.close.unwrap_or(node.end)),
            None => (0, self.tokens.tokens.len()),
        };
        // The removed subtrees that have a kept parent, in token order.
        let mut skips = (1..self.nodes.len())
            .filter(|&node| {
                analysis.removed.copy_at(node)
                    && !analysis.removed.copy_at(self.nodes.at(node).parent)
            })
            .map(|node| (self.nodes.at(node).start, self.nodes.at(node).end))
            .peekable();
        let mut index = from;
        while index < to {
            while skips.next_if(|&(start, _)| start < index).is_some() {}
            if let Some(&(start, end)) = skips.peek()
                && start == index
            {
                index = end.max(index + 1);
                continue;
            }
            match &self.tokens.tokens[index].kind {
                BorrowedTokenKind::Open(name, _) if name.starts_with(['!', '?']) => {}
                BorrowedTokenKind::Open(name, attr_range) => {
                    render_open_borrowed(name, self.tokens.attrs(*attr_range), &mut out);
                }
                BorrowedTokenKind::Close(name) => render_close(name, &mut out),
                BorrowedTokenKind::Text(text) => escape_into(text, &mut out),
                BorrowedTokenKind::Comment(_) => {}
            }
            index += 1;
        }
        out
    }

    /// Returns the text of the first `<title>`, with its spaces collapsed.
    fn title(&self) -> Option<String> {
        let node = (1..self.nodes.len()).find(|&node| self.name(node) == "title")?;
        let Node { start, end, .. } = self.nodes[node];
        let mut words = Vec::new();
        for token in self.tokens.tokens.at(start..end) {
            if let BorrowedTokenKind::Text(text) = &token.kind {
                words.extend(text.split_whitespace());
            }
        }
        (!words.is_empty()).then(|| words.join(" "))
    }
}

struct Analysis {
    /// The nodes in removed subtrees.
    removed: Vec<bool>,
    /// The non-space characters in the kept part of each subtree.
    text: Vec<usize>,
    /// The subtrees with a kept `<h1>`.
    has_h1: Vec<bool>,
    /// The score of each candidate container.
    scores: Vec<Option<f64>>,
}

/// How much boilerplate the extraction removes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    /// Removes scripts, hidden elements, navigation, footers, side bars, and
    /// elements whose role, class, or identifier names boilerplate.
    Strict,
    /// Removes only scripts, styles, controls, and hidden elements. The
    /// extraction uses this level when the strict level keeps no text.
    Lenient,
}

fn is_boilerplate(name: &str, attributes: &[BorrowedAttr<'_>], level: Level) -> bool {
    if weavon_ast::is_name!(
        name,
        "head"
            | "title"
            | "base"
            | "meta"
            | "link"
            | "script"
            | "style"
            | "noscript"
            | "template"
            | "svg"
            | "iframe"
            | "button"
            | "input"
            | "select"
            | "textarea"
    ) || is_hidden(attributes)
    {
        return true;
    }
    if level == Level::Lenient {
        return false;
    }
    if weavon_ast::is_name!(name, "nav" | "footer" | "aside" | "form") {
        return true;
    }
    if weavon_ast::is_name!(name, "html" | "body" | "main" | "article")
        || has_positive_name(attributes)
    {
        return false;
    }
    let role = attribute(attributes, "role").unwrap_or_default();
    let negative_role = role.split_whitespace().any(|role| {
        weavon_ast::is_name!(
            role.to_ascii_lowercase().as_str(),
            "navigation" | "banner" | "contentinfo" | "complementary" | "search" | "dialog"
        )
    });
    negative_role || has_negative_name(attributes)
}

fn is_hidden(attributes: &[BorrowedAttr<'_>]) -> bool {
    if attribute(attributes, "hidden").is_some() {
        return true;
    }
    if attribute(attributes, "aria-hidden").is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        return true;
    }
    attribute(attributes, "style").is_some_and(|style| {
        let style: String = style
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        style.contains("display:none") || style.contains("visibility:hidden")
    })
}

/// The lowercase class names and identifier of an element.
fn names<'a>(attributes: &'a [BorrowedAttr<'a>]) -> impl Iterator<Item = String> + 'a {
    ["class", "id"]
        .into_iter()
        .filter_map(|key| attribute(attributes, key))
        .flat_map(str::split_whitespace)
        .map(str::to_lowercase)
}

fn has_positive_name(attributes: &[BorrowedAttr<'_>]) -> bool {
    const POSITIVE: [&str; 9] = [
        "article", "content", "main", "post", "entry", "body", "story", "markdown", "prose",
    ];
    names(attributes).any(|name| POSITIVE.iter().any(|word| name.contains(word)))
}

fn has_negative_name(attributes: &[BorrowedAttr<'_>]) -> bool {
    // A part of a name: `cookie` is in `cookiebanner`.
    const PARTS: [&str; 16] = [
        "cookie",
        "consent",
        "gdpr",
        "sidebar",
        "navbar",
        "topbar",
        "footer",
        "breadcrumb",
        "social",
        "newsletter",
        "subscribe",
        "promo",
        "advert",
        "popup",
        "comment-list",
        "related-posts",
    ];
    // A full word between `-` or `_`: `toc` is in `post-toc`, not in `stock`.
    const WORDS: [&str; 7] = ["share", "sharing", "modal", "toc", "ad", "ads", "comments"];
    names(attributes).any(|name| {
        PARTS.iter().any(|part| name.contains(part))
            || name.split(['-', '_']).any(|word| WORDS.contains(&word))
    })
}

fn bonus(name: &str, attributes: &[BorrowedAttr<'_>]) -> f64 {
    let mut bonus = 0.0;
    if name == "article" {
        bonus += 30.0;
    }
    let role_main =
        attribute(attributes, "role").is_some_and(|role| role.eq_ignore_ascii_case("main"));
    if name == "main" || role_main {
        bonus += 25.0;
    }
    if !matches!(name, "html" | "body") && has_positive_name(attributes) {
        bonus += 15.0;
    }
    bonus
}

fn is_candidate(name: &str, attributes: &[BorrowedAttr<'_>]) -> bool {
    is_container(name)
        || attribute(attributes, "role").is_some_and(|role| role.eq_ignore_ascii_case("main"))
}

fn is_container(name: &str) -> bool {
    weavon_ast::is_name!(name, "main" | "article" | "section" | "div" | "td" | "body")
}

fn is_paragraph(name: &str) -> bool {
    weavon_ast::is_name!(name, "p" | "pre" | "table" | "li" | "blockquote")
}

fn is_inline(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "a" | "abbr"
            | "b"
            | "bdi"
            | "bdo"
            | "br"
            | "cite"
            | "code"
            | "data"
            | "del"
            | "dfn"
            | "em"
            | "font"
            | "i"
            | "img"
            | "ins"
            | "kbd"
            | "label"
            | "mark"
            | "q"
            | "s"
            | "samp"
            | "small"
            | "span"
            | "strike"
            | "strong"
            | "sub"
            | "sup"
            | "time"
            | "tt"
            | "u"
            | "var"
            | "wbr"
    )
}

fn is_void(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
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

fn closes_paragraph(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "details"
            | "div"
            | "dl"
            | "fieldset"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

/// Makes the names of tags and attributes canonical on `BorrowedTokens`
/// (used by readability extraction).
fn canonicalize(tokens: &mut BorrowedTokens<'_>) {
    let lower = |text: &str| -> String {
        text.chars()
            .map(|c| {
                let mut lowered = c.to_lowercase();
                match (lowered.next(), lowered.next()) {
                    (Some(single), None) => single,
                    _ if c == '\u{130}' => 'i',
                    _ => c,
                }
            })
            .collect()
    };
    let canonical = |text: &str| text.bytes().all(|b| b < 128 && !b.is_ascii_uppercase());
    let canonical_tag = |name: &str| {
        name.bytes()
            .all(|b| b < 128 && !b.is_ascii_uppercase() && b != b':')
    };
    for token in &mut tokens.tokens {
        match &mut token.kind {
            BorrowedTokenKind::Open(name, attr_range) => {
                if let Some(declaration) = name.strip_prefix('!') {
                    if !declaration
                        .bytes()
                        .all(|b| b.is_ascii() && !b.is_ascii_lowercase())
                    {
                        *name = std::borrow::Cow::Owned(weavon_ast::join_text!(
                            "!",
                            declaration.to_uppercase()
                        ));
                    }
                } else {
                    if !canonical_tag(name) {
                        let lowered = lower(name);
                        *name = std::borrow::Cow::Owned(match lowered.rsplit_once(':') {
                            Some((_, local)) => local.to_owned(),
                            None => lowered,
                        });
                    }
                    if let Some(attrs) = tokens.attrs.get_mut(attr_range.as_range()) {
                        for (key, _) in attrs {
                            if !canonical(key) {
                                *key = std::borrow::Cow::Owned(lower(key));
                            }
                        }
                    }
                }
            }
            BorrowedTokenKind::Close(name) => {
                if !canonical_tag(name) {
                    let lowered = lower(name);
                    *name = std::borrow::Cow::Owned(match lowered.rsplit_once(':') {
                        Some((_, local)) => local.to_owned(),
                        None => lowered,
                    });
                }
            }
            BorrowedTokenKind::Text(_) | BorrowedTokenKind::Comment(_) => {}
        }
    }
}
