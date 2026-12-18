//! Mustache-style template compiler and renderer for `weavon merge`.
//!
//! Supports:
//! - Variable interpolation: `{{field}}`, `{{customer.name}}`, `{{this}}`,
//!   with escapes for the template format (see [`Escape`]), and raw
//!   interpolation with no escapes: `{{{field}}}`. Interpolation forms:
//!   `{{../field}}`, `{{@index}}`, `{{@row}}`, `{{@first}}`, `{{@last}}`,
//!   `{{@count}}`, `{{@key}}`, and built-in `{{slug}}` fallback.
//! - Filters / helpers: `{{name | slug}}`, `{{name | upper}}`, `{{name | lower}}`,
//!   `{{name | trim}}` (and helper syntax `{{slug name}}`).
//! - Conditionals: `{{#if field}}...{{else}}...{{/if}}` and
//!   `{{#unless field}}...{{else}}...{{/unless}}`.
//! - Repeating sections: `{{#each items}}...{{else}}...{{/each}}`.
//! - Comments: `{{! comment }}`, escaped braces: `\{{`, and Mustache
//!   standalone block-tag line stripping so Markdown tables and lists stay
//!   intact inside loops and conditionals.

use crate::CliResult;
use weavon::ast::slicing::SliceExt as _;
mod lexer;

use std::borrow::Cow;
use weavon::FormatId;
use weavon::ast::SortCold as _;

use super::data::{MergeRow, MergeValue, lookup_field};
use lexer::{Token, TokenKind, tokenize};

/// Maximum nesting depth of template blocks (`#if`, `#unless`, `#each`).
const MAX_TEMPLATE_DEPTH: usize = 64;
/// Maximum rendered output size per document (64 MiB) to guard against
/// exponential expansion bombs.
pub(super) const MAX_RENDERED_BYTES: usize = 64 << 20;
/// Maximum number of AST node evaluations / loop iterations allowed while
/// rendering a single document or filename, preventing CPU-exhaustion DoS
/// from deeply nested empty `#each` loops.
pub(super) const MAX_RENDER_STEPS: usize = 500_000;

/// Built-in text filters applicable to interpolated expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    Slug,
    Upper,
    Lower,
    Trim,
}

impl Filter {
    fn parse(name: &str) -> Option<Self> {
        weavon::ast::match_name! { name.trim(),
            "slug" => Some(Self::Slug),
            "upper" | "uppercase" => Some(Self::Upper),
            "lower" | "lowercase" => Some(Self::Lower),
            "trim" => Some(Self::Trim),
            _ => None,
        }
    }

    fn apply(self, text: &str) -> String {
        match self {
            Self::Slug => slugify_text(text),
            Self::Upper => text.to_uppercase(),
            Self::Lower => text.to_lowercase(),
            Self::Trim => text.trim().to_owned(),
        }
    }
}

/// A parsed path expression with optional pipe filters.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Expr {
    /// Number of `../` parent-scope hops.
    parent_hops: usize,
    /// Path segments (e.g. `["customer", "name"]`, `["@index"]`, or empty for `this`/`.`).
    segments: Vec<String>,
    /// Filters applied left-to-right to the rendered text.
    filters: Vec<Filter>,
}

impl Expr {
    fn display_name(&self) -> String {
        let mut out = String::new();
        for _ in 0..self.parent_hops {
            out.push_str("../");
        }
        if self.segments.is_empty() {
            out.push_str("this");
        } else {
            out.push_str(&self.segments.join("."));
        }
        out
    }
}

/// How `{{field}}` escapes a value, so that the data cannot add markup to
/// the document. `{{{field}}}` never escapes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Escape {
    /// No escapes, for example for `--filename`.
    #[default]
    None,
    /// A backslash before each Markdown syntax character, for example
    /// `\*x\*` for `*x*`.
    Markdown,
    /// HTML character references for `&`, `<`, `>`, `"` and `'`.
    Html,
    /// LaTeX commands for the special characters, for example `\%` for `%`.
    Latex,
}

impl Escape {
    /// Returns the escape for a template in the reader format `format`.
    pub(super) fn for_format(format: &str) -> Self {
        match FormatId::from_name(format) {
            Some(FormatId::Html | FormatId::Html4 | FormatId::Html5) => Self::Html,
            Some(FormatId::Latex) => Self::Latex,
            // These formats permit a backslash before each ASCII symbol.
            Some(
                FormatId::Markdown | FormatId::Commonmark | FormatId::CommonmarkX | FormatId::Gfm,
            ) => Self::Markdown,
            _ => Self::None,
        }
    }

    fn apply(self, text: &str, out: &mut String) {
        for ch in text.chars() {
            match (self, ch) {
                (Self::Markdown, _) if "\\`*_{}[]()<>#+-.!|~^$@&=:%".contains(ch) => {
                    out.push('\\');
                    out.push(ch);
                }
                (Self::Html, '&') => out.push_str("&amp;"),
                (Self::Html, '<') => out.push_str("&lt;"),
                (Self::Html, '>') => out.push_str("&gt;"),
                (Self::Html, '"') => out.push_str("&quot;"),
                (Self::Html, '\'') => out.push_str("&#39;"),
                (Self::Latex, '\\') => out.push_str("\\textbackslash{}"),
                (Self::Latex, '^') => out.push_str("\\textasciicircum{}"),
                (Self::Latex, '~') => out.push_str("\\textasciitilde{}"),
                (Self::Latex, '{' | '}' | '$' | '&' | '#' | '_' | '%') => {
                    out.push('\\');
                    out.push(ch);
                }
                _ => out.push(ch),
            }
        }
    }
}

/// A compiled template AST node.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Text(String),
    /// An interpolation; `true` for `{{{raw}}}`.
    Var(Expr, bool),
    If {
        cond: Expr,
        then_branch: Vec<Node>,
        else_branch: Vec<Node>,
    },
    Unless {
        cond: Expr,
        then_branch: Vec<Node>,
        else_branch: Vec<Node>,
    },
    Each {
        expr: Expr,
        body: Vec<Node>,
        else_branch: Vec<Node>,
    },
}

/// A compiled Mustache-style template reusable across worker threads.
#[derive(Debug, Clone)]
pub(super) struct CompiledTemplate {
    nodes: Vec<Node>,
    escape: Escape,
}

/// Context metadata for a single row render.
#[derive(Debug, Clone, Copy)]
pub(super) struct RowContext<'a> {
    /// The row's fields.
    pub(super) row: &'a MergeRow,
    /// Optional shared wrapper defaults consulted when `row` lacks a key.
    pub(super) defaults: Option<&'a MergeRow>,
    /// Zero-based index of this row in the dataset.
    pub(super) index: usize,
    /// Total number of rows in the dataset.
    pub(super) total: usize,
}

impl CompiledTemplate {
    /// Parses and validates `source` into a compiled template AST.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Parse`] on unclosed tags, mismatched closing blocks,
    /// invalid expressions/filters, or excessive nesting depth.
    pub(super) fn compile(source: &str, name: &str) -> CliResult<Self> {
        let tokens = tokenize(source, name)?;
        let mut cursor = 0usize;
        let nodes = parse_nodes(&tokens, &mut cursor, None, 0, name)?;
        if let Some(extra) = tokens.get(cursor) {
            return Err(crate::parse_err_fmt(format_args!(
                "weavon merge: template '{name}' line {}: unexpected tag '{}'.",
                extra.line, extra.raw
            ))
            .into());
        }
        Ok(Self {
            nodes,
            escape: Escape::None,
        })
    }

    /// Returns the template with the escape of `{{field}}`.
    pub(super) fn with_escape(mut self, escape: Escape) -> Self {
        self.escape = escape;
        self
    }

    /// Renders this template against one dataset row within `max_bytes` and
    /// `MAX_RENDER_STEPS`.
    #[cfg(test)]
    pub(super) fn render(&self, ctx: RowContext<'_>, max_bytes: usize) -> CliResult<String> {
        let (out, _) = self.render_tracking(ctx, max_bytes)?;
        Ok(out)
    }

    /// Renders this template against one dataset row within `max_bytes` and
    /// `MAX_RENDER_STEPS`, also returning any undefined `{{placeholder}}` names
    /// encountered during variable interpolation.
    pub(super) fn render_tracking(
        &self,
        ctx: RowContext<'_>,
        max_bytes: usize,
    ) -> CliResult<(String, Vec<String>)> {
        let mut frames = vec![Frame {
            value: FrameValue::Root {
                row: ctx.row,
                defaults: ctx.defaults,
            },
            index: ctx.index,
            total: ctx.total,
            key: None,
        }];
        let mut out = String::new();
        let mut remaining_steps = MAX_RENDER_STEPS;
        let mut missing = Vec::new();
        let mut state = RenderState {
            out: &mut out,
            max_bytes,
            remaining_steps: &mut remaining_steps,
            escape: self.escape,
            missing: &mut missing,
        };
        render_nodes(&self.nodes, &mut frames, ctx, &mut state)?;
        Ok((out, missing))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    If,
    Unless,
    Each,
}

impl BlockKind {
    fn tag_name(self) -> &'static str {
        match self {
            Self::If => "if",
            Self::Unless => "unless",
            Self::Each => "each",
        }
    }
}

fn parse_nodes(
    tokens: &[Token],
    cursor: &mut usize,
    stop_block: Option<BlockKind>,
    depth: usize,
    name: &str,
) -> CliResult<Vec<Node>> {
    if depth > MAX_TEMPLATE_DEPTH {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: template '{name}' exceeds maximum block nesting depth of {MAX_TEMPLATE_DEPTH}."
        )).into());
    }
    let mut nodes = Vec::new();
    while let Some(token) = tokens.get(*cursor) {
        match &token.kind {
            TokenKind::Text(text) => {
                if !text.is_empty() {
                    nodes.push(Node::Text(text.clone()));
                }
                *cursor += 1;
            }
            TokenKind::Var(raw_expr, raw) => {
                let expr = parse_expr(raw_expr, token.line, name)?;
                nodes.push(Node::Var(expr, *raw));
                *cursor += 1;
            }
            TokenKind::OpenIf(raw_expr) => {
                let open_line = token.line;
                let cond = parse_expr(raw_expr, open_line, name)?;
                *cursor += 1;
                let (then_branch, else_branch) =
                    parse_block_body(tokens, cursor, BlockKind::If, open_line, depth + 1, name)?;
                nodes.push(Node::If {
                    cond,
                    then_branch,
                    else_branch,
                });
            }
            TokenKind::OpenUnless(raw_expr) => {
                let open_line = token.line;
                let cond = parse_expr(raw_expr, open_line, name)?;
                *cursor += 1;
                let (then_branch, else_branch) = parse_block_body(
                    tokens,
                    cursor,
                    BlockKind::Unless,
                    open_line,
                    depth + 1,
                    name,
                )?;
                nodes.push(Node::Unless {
                    cond,
                    then_branch,
                    else_branch,
                });
            }
            TokenKind::OpenEach(raw_expr) => {
                let open_line = token.line;
                let expr = parse_expr(raw_expr, open_line, name)?;
                *cursor += 1;
                let (body, else_branch) =
                    parse_block_body(tokens, cursor, BlockKind::Each, open_line, depth + 1, name)?;
                nodes.push(Node::Each {
                    expr,
                    body,
                    else_branch,
                });
            }
            TokenKind::Else | TokenKind::Close(_) => {
                if stop_block.is_some() {
                    return Ok(nodes);
                }
                return Err(crate::parse_err_fmt(format_args!(
                    "weavon merge: template '{name}' line {}: unexpected '{}'.",
                    token.line, token.raw
                ))
                .into());
            }
            TokenKind::Comment => {
                *cursor += 1;
            }
        }
    }
    Ok(nodes)
}

fn parse_block_body(
    tokens: &[Token],
    cursor: &mut usize,
    kind: BlockKind,
    open_line: usize,
    depth: usize,
    name: &str,
) -> CliResult<(Vec<Node>, Vec<Node>)> {
    let primary = parse_nodes(tokens, cursor, Some(kind), depth, name)?;
    let else_branch = if matches!(tokens.get(*cursor).map(|t| &t.kind), Some(TokenKind::Else)) {
        *cursor += 1;
        parse_nodes(tokens, cursor, Some(kind), depth, name)?
    } else {
        Vec::new()
    };
    match tokens.get(*cursor) {
        Some(Token {
            kind: TokenKind::Close(close_name),
            line,
            ..
        }) if close_name == kind.tag_name() => {
            *cursor += 1;
            let _ = line;
            Ok((primary, else_branch))
        }
        Some(Token { line, raw, .. }) => Err(crate::parse_err_fmt(format_args!(
            "weavon merge: template '{name}' line {line}: expected '{{{{/{}}}}}' to close block opened on line {open_line}, found '{raw}'.",
            kind.tag_name()
        )).into()),
        None => Err(crate::parse_err_fmt(format_args!(
            "weavon merge: template '{name}' line {open_line}: unclosed '{{{{#{}}}}}' block.",
            kind.tag_name()
        )).into()),
    }
}

fn parse_expr(raw: &str, line: usize, name: &str) -> CliResult<Expr> {
    let mut parts = raw.split('|');
    let head = parts.next().unwrap_or_default().trim();
    if head.is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: template '{name}' line {line}: empty expression."
        ))
        .into());
    }

    let mut filters = Vec::new();
    // Support helper prefix syntax like `{{slug customer.name}}` or `{{upper name}}`.
    let path_str = match head.split_once(char::is_whitespace) {
        Some((first, rest)) => {
            let rest = rest.trim();
            if let Some(helper) = Filter::parse(first)
                && !rest.is_empty()
            {
                filters.push(helper);
                rest
            } else {
                return Err(crate::parse_err_fmt(format_args!(
                    "weavon merge: template '{name}' line {line}: invalid expression '{raw}'."
                ))
                .into());
            }
        }
        None => head,
    };

    for pipe in parts {
        let filter_name = pipe.trim();
        let filter = Filter::parse(filter_name).ok_or_else(|| {
            crate::parse_err_fmt(format_args!(
                    "weavon merge: template '{name}' line {line}: unknown filter '{filter_name}'. Supported: slug, upper, lower, trim."
                ))
        })?;
        filters.push(filter);
    }

    let mut parent_hops = 0usize;
    let mut rem = path_str;
    while let Some(next) = rem.strip_prefix("../") {
        parent_hops += 1;
        rem = next;
    }

    let segments = if rem == "." || rem == "this" || rem.is_empty() {
        Vec::new()
    } else {
        let rem = rem.strip_prefix("this.").unwrap_or(rem);
        let segs: Vec<String> = rem.split('.').map(str::to_owned).collect();
        if segs.iter().any(String::is_empty) {
            return Err(crate::parse_err_fmt(format_args!(
                "weavon merge: template '{name}' line {line}: invalid field path '{path_str}'."
            ))
            .into());
        }
        segs
    };

    Ok(Expr {
        parent_hops,
        segments,
        filters,
    })
}

#[derive(Clone, Copy)]
enum FrameValue<'a> {
    Root {
        row: &'a MergeRow,
        defaults: Option<&'a MergeRow>,
    },
    Value(&'a MergeValue),
}

impl<'a> FrameValue<'a> {
    fn get(&self, segment: &str) -> Option<&'a MergeValue> {
        match self {
            Self::Root { row, defaults } => lookup_field(row, *defaults, segment),
            Self::Value(val) => val.get(segment),
        }
    }
}

struct Frame<'a> {
    value: FrameValue<'a>,
    index: usize,
    total: usize,
    key: Option<&'a str>,
}

enum Resolved<'a> {
    Value(Cow<'a, MergeValue>),
    Root {
        row: &'a MergeRow,
        defaults: Option<&'a MergeRow>,
    },
}

impl Resolved<'_> {
    fn is_truthy(&self) -> bool {
        match self {
            Self::Value(val) => val.is_truthy(),
            Self::Root { row, defaults } => {
                !row.is_empty() || defaults.is_some_and(|d| !d.is_empty())
            }
        }
    }

    fn to_display_string(&self) -> String {
        match self {
            Self::Value(val) => val.to_display_string(),
            Self::Root { .. } => String::new(),
        }
    }
}

fn consume_step(remaining_steps: &mut usize) -> CliResult<()> {
    *remaining_steps = remaining_steps.checked_sub(1).ok_or_else(|| {
        crate::app_err_fmt(format_args!(
                "weavon merge: template rendering exceeded the maximum step budget of {MAX_RENDER_STEPS} operations."
            ))
    })?;
    Ok(())
}

fn eval_condition(cond: &Expr, frames: &[Frame<'_>], row_ctx: RowContext<'_>) -> bool {
    let Some(val) = resolve_expr(cond, frames, row_ctx) else {
        return false;
    };
    if cond.filters.is_empty() {
        return val.is_truthy();
    }
    let mut text = val.to_display_string();
    for &filter in &cond.filters {
        text = filter.apply(&text);
    }
    !text.is_empty()
}

/// The output of [`render_nodes`] and its limits.
struct RenderState<'s> {
    out: &'s mut String,
    max_bytes: usize,
    remaining_steps: &'s mut usize,
    escape: Escape,
    missing: &'s mut Vec<String>,
}

fn render_nodes<'a>(
    nodes: &[Node],
    frames: &mut Vec<Frame<'a>>,
    row_ctx: RowContext<'a>,
    state: &mut RenderState<'_>,
) -> CliResult<()> {
    for node in nodes {
        consume_step(state.remaining_steps)?;
        match node {
            Node::Text(text) => push_bounded(state.out, text, state.max_bytes)?,
            Node::Var(expr, raw) => {
                if let Some(val) = resolve_expr(expr, frames, row_ctx) {
                    let mut text = val.to_display_string();
                    for &filter in &expr.filters {
                        text = filter.apply(&text);
                    }
                    if !*raw && state.escape != Escape::None {
                        let mut escaped = String::with_capacity(text.len());
                        state.escape.apply(&text, &mut escaped);
                        text = escaped;
                    }
                    push_bounded(state.out, &text, state.max_bytes)?;
                } else {
                    let name = expr.display_name();
                    if !state.missing.contains(&name) {
                        state.missing.push(name);
                    }
                }
            }
            Node::If {
                cond,
                then_branch,
                else_branch,
            } => {
                if eval_condition(cond, frames, row_ctx) {
                    render_nodes(then_branch, frames, row_ctx, state)?;
                } else {
                    render_nodes(else_branch, frames, row_ctx, state)?;
                }
            }
            Node::Unless {
                cond,
                then_branch,
                else_branch,
            } => {
                if !eval_condition(cond, frames, row_ctx) {
                    render_nodes(then_branch, frames, row_ctx, state)?;
                } else {
                    render_nodes(else_branch, frames, row_ctx, state)?;
                }
            }
            Node::Each {
                expr,
                body,
                else_branch,
            } => match resolve_expr(expr, frames, row_ctx) {
                Some(Resolved::Value(Cow::Borrowed(MergeValue::List(items))))
                    if !items.is_empty() =>
                {
                    let total = items.len();
                    for (idx, item) in items.iter().enumerate() {
                        consume_step(state.remaining_steps)?;
                        frames.push(Frame {
                            value: FrameValue::Value(item),
                            index: idx,
                            total,
                            key: None,
                        });
                        let res = render_nodes(body, frames, row_ctx, state);
                        frames.pop();
                        res?;
                    }
                }
                Some(Resolved::Value(Cow::Borrowed(MergeValue::Map(entries))))
                    if !entries.is_empty() =>
                {
                    let total = entries.len();
                    for (idx, (k, v)) in entries.iter().enumerate() {
                        consume_step(state.remaining_steps)?;
                        frames.push(Frame {
                            value: FrameValue::Value(v),
                            index: idx,
                            total,
                            key: Some(k.as_str()),
                        });
                        let res = render_nodes(body, frames, row_ctx, state);
                        frames.pop();
                        res?;
                    }
                }
                Some(Resolved::Root { row, defaults }) => {
                    let mut merged: Vec<(&'a str, &'a MergeValue)> = Vec::new();
                    if let Some(defs) = defaults {
                        for (k, v) in defs {
                            merged.push((k.as_str(), v));
                        }
                    }
                    for (k, v) in row {
                        if let Some(slot) = merged.iter_mut().find(|(key, _)| *key == k.as_str()) {
                            slot.1 = v;
                        } else {
                            merged.push((k.as_str(), v));
                        }
                    }
                    merged.sort_cold_by_key(|(k, _)| *k);
                    if merged.is_empty() {
                        render_nodes(else_branch, frames, row_ctx, state)?;
                    } else {
                        let total = merged.len();
                        for (idx, (k, v)) in merged.into_iter().enumerate() {
                            consume_step(state.remaining_steps)?;
                            frames.push(Frame {
                                value: FrameValue::Value(v),
                                index: idx,
                                total,
                                key: Some(k),
                            });
                            let res = render_nodes(body, frames, row_ctx, state);
                            frames.pop();
                            res?;
                        }
                    }
                }
                _ => {
                    render_nodes(else_branch, frames, row_ctx, state)?;
                }
            },
        }
    }
    Ok(())
}

fn push_bounded(out: &mut String, piece: &str, max_bytes: usize) -> CliResult<()> {
    if out
        .len()
        .checked_add(piece.len())
        .is_none_or(|n| n > max_bytes)
    {
        return Err(crate::app_err_fmt(format_args!(
            "weavon merge: rendered document exceeds size budget of {max_bytes} bytes."
        ))
        .into());
    }
    out.push_str(piece);
    Ok(())
}

fn resolve_expr<'a>(
    expr: &Expr,
    frames: &[Frame<'a>],
    row_ctx: RowContext<'_>,
) -> Option<Resolved<'a>> {
    if frames.is_empty() {
        return None;
    }
    if expr.parent_hops > 0 {
        let target_idx = frames.len().checked_sub(1 + expr.parent_hops)?;
        let frame = frames.get(target_idx)?;
        return resolve_in_frame(frame, &expr.segments);
    }

    if expr.segments.is_empty() {
        return frames.last().map(|f| match f.value {
            FrameValue::Root { row, defaults } => Resolved::Root { row, defaults },
            FrameValue::Value(val) => Resolved::Value(Cow::Borrowed(val)),
        });
    }

    let first = expr.segments.at(0).as_str();
    if first.starts_with('@') && expr.segments.len() == 1 {
        let frame = frames.last()?;
        return resolve_meta_var(first, frame)
            .map(Cow::Owned)
            .map(Resolved::Value);
    }

    for frame in frames.iter().rev() {
        if let Some(found) = resolve_in_frame(frame, &expr.segments) {
            return Some(found);
        }
    }

    // Built-in `{{slug}}` fallback when the dataset has no explicit `slug` field.
    if expr.segments.len() == 1 && first == "slug" {
        return Some(Resolved::Value(Cow::Owned(MergeValue::String(auto_slug(
            row_ctx.row,
            row_ctx.defaults,
            row_ctx.index,
        )))));
    }

    None
}

fn resolve_in_frame<'a>(frame: &Frame<'a>, segments: &[String]) -> Option<Resolved<'a>> {
    if segments.is_empty() {
        return Some(match frame.value {
            FrameValue::Root { row, defaults } => Resolved::Root { row, defaults },
            FrameValue::Value(val) => Resolved::Value(Cow::Borrowed(val)),
        });
    }
    if segments.len() == 1 && segments[0].starts_with('@') {
        return resolve_meta_var(&segments[0], frame)
            .map(Cow::Owned)
            .map(Resolved::Value);
    }
    let mut current = frame.value.get(&segments[0])?;
    for seg in segments.at(1..) {
        current = current.get(seg)?;
    }
    Some(Resolved::Value(Cow::Borrowed(current)))
}

fn resolve_meta_var(name: &str, frame: &Frame<'_>) -> Option<MergeValue> {
    weavon::ast::match_name! { name,
        "@index" => Some(MergeValue::Number(frame.index.to_string())),
        "@row" | "@number" => Some(MergeValue::Number((frame.index + 1).to_string())),
        "@first" => Some(MergeValue::Bool(frame.index == 0)),
        "@last" => Some(MergeValue::Bool(frame.index + 1 == frame.total)),
        "@count" => Some(MergeValue::Number(frame.total.to_string())),
        "@key" => frame.key.map(|k| MergeValue::String(k.to_owned())),
        _ => None,
    }
}

/// Converts arbitrary text into a lowercase Unicode URL or filename slug.
pub(super) fn slugify_text(text: &str) -> String {
    let normalized = weavon::shared::nfc(text);
    let mut out = String::with_capacity(normalized.len());
    let mut dash = false;
    for ch in normalized.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            dash = false;
        } else if !ch.is_ascii()
            && weavon::ast::ucd::general_category_15_1(ch).is_mark()
            && !out.is_empty()
            && !dash
        {
            out.push(ch);
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// Computes a fallback slug from common title/name/id fields of a row.
fn auto_slug(row: &MergeRow, defaults: Option<&MergeRow>, index: usize) -> String {
    for key in ["title", "name", "label", "subject", "id"] {
        if let Some(val) = lookup_field(row, defaults, key).and_then(MergeValue::as_scalar_text) {
            let slug = slugify_text(&val);
            if !slug.is_empty() {
                return slug;
            }
        }
    }
    weavon::ast::join_text!("row-", index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_row() -> MergeRow {
        let mut customer = MergeRow::new();
        customer.insert("name".into(), MergeValue::String("Acme Corp!".into()));
        let mut item1 = MergeRow::new();
        item1.insert("name".into(), MergeValue::String("Widget".into()));
        item1.insert("qty".into(), MergeValue::Number("2".into()));
        let mut item2 = MergeRow::new();
        item2.insert("name".into(), MergeValue::String("Gadget".into()));
        item2.insert("qty".into(), MergeValue::Number("5".into()));

        let mut row = MergeRow::new();
        row.insert("id".into(), MergeValue::String("INV-42".into()));
        row.insert("name".into(), MergeValue::String("Ada Lovelace".into()));
        row.insert("vip".into(), MergeValue::Bool(true));
        row.insert("discount".into(), MergeValue::String(String::new()));
        row.insert("customer".into(), MergeValue::Map(customer));
        row.insert(
            "items".into(),
            MergeValue::List(vec![MergeValue::Map(item1), MergeValue::Map(item2)]),
        );
        row.insert(
            "tags".into(),
            MergeValue::List(vec![
                MergeValue::String("rush".into()),
                MergeValue::String("eu".into()),
            ]),
        );
        row
    }

    #[test]
    fn renders_nested_conditionals_loops_filters_and_markdown_table() {
        let row = sample_row();
        let src = "\
# Invoice {{id}} for {{customer.name}} ({{slug}})

{{#if vip}}
**VIP** ({{name | upper}})
{{else}}
Standard
{{/if}}
{{#unless discount}}
No discount applied.
{{/unless}}

| # | Item | Qty |
|---|------|-----|
{{#each items}}
| {{@index}} | {{name}} | {{qty}} ({{../id}}) |
{{/each}}

Tags: {{#each tags}}{{this}}{{#unless @last}}, {{/unless}}{{/each}}
Escaped: \\{{literal}}
";
        let tpl = CompiledTemplate::compile(src, "invoice.md").unwrap_or_else(|e| {
            assert!(e.to_string().is_empty(), "{e}");
            CompiledTemplate {
                nodes: Vec::new(),
                escape: Escape::None,
            }
        });
        let rendered = tpl
            .render(
                RowContext {
                    row: &row,
                    defaults: None,
                    index: 0,
                    total: 1,
                },
                MAX_RENDERED_BYTES,
            )
            .unwrap_or_default();
        assert!(rendered.contains("# Invoice INV-42 for Acme Corp! (ada-lovelace)"));
        assert!(rendered.contains("**VIP** (ADA LOVELACE)"));
        assert!(!rendered.contains("Standard"));
        assert!(rendered.contains("No discount applied."));
        assert!(rendered.contains(
            "|---|------|-----|\n| 0 | Widget | 2 (INV-42) |\n| 1 | Gadget | 5 (INV-42) |\n"
        ));
        assert!(rendered.contains("Tags: rush, eu"));
        assert!(rendered.contains("Escaped: {{literal}}"));
    }

    #[test]
    fn double_braces_escape_for_the_format_and_triple_braces_do_not() {
        let mut row = MergeRow::new();
        row.insert(
            "v".into(),
            MergeValue::String("<b>*x*</b> & 50%_{y}".into()),
        );
        let render = |escape: Escape| {
            let tpl = CompiledTemplate::compile("{{v}}|{{{v}}}|{{v | upper}}", "t")
                .map(|tpl| tpl.with_escape(escape))
                .unwrap_or_else(|e| unreachable!("{e}"));
            tpl.render(
                RowContext {
                    row: &row,
                    defaults: None,
                    index: 0,
                    total: 1,
                },
                MAX_RENDERED_BYTES,
            )
            .unwrap_or_else(|e| unreachable!("{e}"))
        };
        let raw = "<b>*x*</b> & 50%_{y}";
        assert_eq!(
            render(Escape::Markdown),
            format!(
                "\\<b\\>\\*x\\*\\</b\\> \\& 50\\%\\_\\{{y\\}}|{raw}|\\<B\\>\\*X\\*\\</B\\> \\& 50\\%\\_\\{{Y\\}}"
            )
        );
        assert_eq!(
            render(Escape::Html),
            format!(
                "&lt;b&gt;*x*&lt;/b&gt; &amp; 50%_{{y}}|{raw}|&lt;B&gt;*X*&lt;/B&gt; &amp; 50%_{{Y}}"
            )
        );
        assert_eq!(
            render(Escape::Latex),
            format!("<b>*x*</b> \\& 50\\%\\_\\{{y\\}}|{raw}|<B>*X*</B> \\& 50\\%\\_\\{{Y\\}}")
        );
        assert_eq!(
            render(Escape::None),
            format!("{raw}|{raw}|<B>*X*</B> & 50%_{{Y}}")
        );
        assert_eq!(Escape::for_format("gfm"), Escape::Markdown);
        assert_eq!(Escape::for_format("html5"), Escape::Html);
        assert_eq!(Escape::for_format("rst"), Escape::None);
    }

    #[test]
    fn applies_filters_in_if_and_unless_conditions() {
        let mut row = MergeRow::new();
        row.insert("blank".into(), MergeValue::String("   \t\n ".into()));
        row.insert("padded".into(), MergeValue::String("  Alice  ".into()));
        row.insert("punct".into(), MergeValue::String("!!!".into()));

        let tpl = CompiledTemplate::compile(
            "{{#if blank | trim}}BAD1{{else}}OK1{{/if}}|\
             {{#unless blank | trim}}OK2{{else}}BAD2{{/unless}}|\
             {{#if padded | trim}}OK3{{else}}BAD3{{/if}}|\
             {{#unless padded | trim}}BAD4{{else}}OK4{{/unless}}|\
             {{#if punct | slug}}BAD5{{else}}OK5{{/if}}",
            "cond_filters.md",
        )
        .unwrap_or_else(|e| {
            assert!(e.to_string().is_empty(), "{e}");
            CompiledTemplate {
                nodes: Vec::new(),
                escape: Escape::None,
            }
        });

        let rendered = tpl
            .render(
                RowContext {
                    row: &row,
                    defaults: None,
                    index: 0,
                    total: 1,
                },
                MAX_RENDERED_BYTES,
            )
            .unwrap_or_default();
        assert_eq!(rendered, "OK1|OK2|OK3|OK4|OK5");
    }

    #[test]
    fn nested_empty_each_loops_fail_fast_on_step_budget() {
        let mut row = MergeRow::new();
        let items: Vec<MergeValue> = (0..100)
            .map(|i| MergeValue::Number(i.to_string()))
            .collect();
        row.insert("items".into(), MergeValue::List(items));

        // 100 * 100 * 100 = 1,000,000 empty iterations > MAX_RENDER_STEPS (500,000),
        // producing 0 bytes of output so byte-budget alone would never trigger.
        let tpl = CompiledTemplate::compile(
            "{{#each items}}{{#each ../items}}{{#each ../../items}}{{/each}}{{/each}}{{/each}}",
            "bomb.md",
        )
        .unwrap_or_else(|e| {
            assert!(e.to_string().is_empty(), "{e}");
            CompiledTemplate {
                nodes: Vec::new(),
                escape: Escape::None,
            }
        });

        let err = tpl.render(
            RowContext {
                row: &row,
                defaults: None,
                index: 0,
                total: 1,
            },
            MAX_RENDERED_BYTES,
        );
        assert!(err.is_err());
        if let Err(e) = err {
            assert!(e.to_string().contains("step budget"), "{e}");
        }
    }

    #[test]
    fn consults_shared_defaults_without_cloning() {
        let mut defaults = MergeRow::new();
        defaults.insert("company".into(), MergeValue::String("Acme".into()));
        defaults.insert("currency".into(), MergeValue::String("$".into()));

        let mut row = MergeRow::new();
        row.insert("id".into(), MergeValue::String("1".into()));
        row.insert(
            "items".into(),
            MergeValue::List(vec![MergeValue::String("Widget".into())]),
        );

        let tpl = CompiledTemplate::compile(
            "{{company}}:{{#each items}}{{../currency}}{{this}}{{/each}}",
            "defaults.md",
        )
        .unwrap_or_else(|e| {
            assert!(e.to_string().is_empty(), "{e}");
            CompiledTemplate {
                nodes: Vec::new(),
                escape: Escape::None,
            }
        });
        let rendered = tpl
            .render(
                RowContext {
                    row: &row,
                    defaults: Some(&defaults),
                    index: 0,
                    total: 1,
                },
                MAX_RENDERED_BYTES,
            )
            .unwrap_or_default();
        assert_eq!(rendered, "Acme:$Widget");
    }

    #[test]
    fn rejects_unclosed_and_mismatched_blocks() {
        assert!(CompiledTemplate::compile("{{#if x}}hi", "a.md").is_err());
        assert!(CompiledTemplate::compile("{{#if x}}hi{{/each}}", "a.md").is_err());
        assert!(CompiledTemplate::compile("{{else}}", "a.md").is_err());
        assert!(CompiledTemplate::compile("{{unclosed", "a.md").is_err());
        assert!(CompiledTemplate::compile("{{name | bogus}}", "a.md").is_err());
    }

    #[test]
    fn slugify_text_preserves_unicode_and_strips_unsafe_filename_chars() {
        assert_eq!(slugify_text("한국어 보고서"), "한국어-보고서");
        assert_eq!(slugify_text("项目总结 2026"), "项目总结-2026");
        assert_eq!(slugify_text("日本語タイトル"), "日本語タイトル");
        assert_eq!(slugify_text("تقرير عربي"), "تقرير-عربي");
        assert_eq!(slugify_text("हिंदी रिपोर्ट"), "हिंदी-रिपोर्ट");
        assert_eq!(
            slugify_text("unsafe/path\\name:1?2"),
            "unsafe-path-name-1-2"
        );
        assert_eq!(slugify_text("///"), "");

        let mut row = MergeRow::new();
        row.insert("title".into(), MergeValue::String("한국어 보고서".into()));
        assert_eq!(auto_slug(&row, None, 1), "한국어-보고서");
    }
}
