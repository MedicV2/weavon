//! The document linter (`weavon lint`, ADR 34 item 9).
//!
//! The linter checks the document tree, so it works for each input format.
//! The rules are:
//!
//! | Code   | Check                                                  |
//! |--------|--------------------------------------------------------|
//! | `W001` | A heading level is skipped, for example H1 then H3.    |
//! | `W002` | An image has no alternative text.                      |
//! | `W003` | A link has no text.                                    |
//! | `W004` | Two elements have the same identifier.                 |
//! | `W005` | A `#fragment` link has no target.                      |
//! | `W006` | A relative link or image points to a missing file.     |
//! | `W007` | A table has no header row.                             |
//! | `W008` | A cross-reference (`@fig:x`) has no target.            |
//! | `W009` | A citation key is not in the bibliography.             |
//! | `W010` | YAML front matter has a number such as `3.10` that YAML reads as `3.1`. |
//!
//! [`weavon_core::render_sarif`] writes the result as SARIF 2.1.0.

mod markup;
mod rules;

use std::collections::BTreeSet;
use std::convert::Infallible;

use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::source::{NodeKind, NodeRef, SourceSpan, for_each_node};
use weavon_ast::{Attr, Block, Caption, Inline, MathType, Pandoc};
use weavon_core::diagnostics::SARIF_SCHEMA;
use weavon_core::{
    ByteSpan, Context, Diagnostic, FileId, ProgressEvent, SourceMap, SpanTable, Stage,
};

use crate::util::stringify;

use rules::Linter;

/// Metadata for each built-in lint rule: `(code, short_description, help)`.
pub const KNOWN_RULES: &[(&str, &str, &str)] = &[
    (
        "W001",
        "Heading level skipped",
        "Heading levels should increment by one without skipping levels (for example H1 followed by H3).",
    ),
    (
        "W002",
        "Image missing alternative text",
        "Provide descriptive alternative text for images so screen readers and fallback renderers convey their meaning.",
    ),
    (
        "W003",
        "Empty or non-descriptive link text",
        "Use concise, descriptive link text instead of empty text or generic phrases like 'click here' or 'read more'.",
    ),
    (
        "W004",
        "Duplicate element identifier",
        "Assign a unique identifier to each heading or element so internal links and anchors resolve unambiguously.",
    ),
    (
        "W005",
        "Broken internal fragment link",
        "Ensure every '#fragment' link targets an existing heading or element identifier in the document.",
    ),
    (
        "W006",
        "Missing local link or image target",
        "Verify that relative local file paths exist relative to the document directory.",
    ),
    (
        "W007",
        "Table missing header row",
        "Include a header row in tables so readers and assistive technology can identify columns.",
    ),
    (
        "W008",
        "Unresolved cross-reference",
        "Ensure every cross-reference (for example '@fig:label') matches an element with the corresponding '{#label}' identifier.",
    ),
    (
        "W009",
        "Citation key not in bibliography",
        "Add the missing citation key to the bibliography or correct the key spelling.",
    ),
    (
        "W010",
        "Unquoted YAML decimal with trailing zero",
        "Quote YAML scalars such as '3.10' so YAML parsers keep the trailing zero instead of parsing a float.",
    ),
];

/// Returns `true` when `code` is a known built-in lint rule (`W001`..=`W010`).
pub fn is_known_rule(code: &str) -> bool {
    KNOWN_RULES.iter().any(|(id, _, _)| *id == code)
}

/// The level of a lint rule in the `lint.rules` map of `weavon.yaml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleLevel {
    /// The rule does not run.
    Off,
    /// Each finding is a warning. This is the default level.
    Warning,
    /// Each finding is an error.
    Error,
}

/// Returns `(short_description, help)` for a lint or parse diagnostic code.
pub fn rule_metadata(code: &str) -> Option<(&'static str, &'static str)> {
    if let Some((_, short, help)) = KNOWN_RULES.iter().find(|(id, _, _)| *id == code) {
        return Some((*short, *help));
    }
    match code {
        "E_PARSE" => Some((
            "Document parse error",
            "Fix the syntax error in the document source or YAML front matter.",
        )),
        "E_BIBLIOGRAPHY" => Some((
            "Bibliography cannot be read",
            "Fix the path or the syntax of the bibliography file. W009 does not run until every bibliography of the document can be read.",
        )),
        _ => None,
    }
}

/// Extracts a 1-based `(line, column)` location from a parser error message
/// such as `(line 3, column 12)` or `line 4, column 2` or `line 4:`.
///
/// Uses the last `line N` occurrence so a filename containing `line 9.bib`
/// earlier in the message does not hijack the reported line number.
pub fn parse_error_line_col(message: &str) -> Option<(u32, u32)> {
    let bytes = message.as_bytes();
    let mut pos = 0;
    let mut found = None;
    while let Some(rel) = message.at(pos..).to_ascii_lowercase().find("line ") {
        let start = pos + rel + 5;
        let rest = message.at(start..);
        let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits_len > 0
            && let Ok(line) = rest.at(..digits_len).parse::<u32>()
            && line > 0
        {
            let after_line = rest.at(digits_len..);
            let trimmed =
                after_line.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
            let lower = trimmed.to_ascii_lowercase();
            let col = if let Some(col_rest) = lower
                .strip_prefix("column ")
                .or_else(|| lower.strip_prefix("col "))
            {
                let offset = trimmed.len() - col_rest.len();
                let col_str = trimmed.at(offset..);
                let col_digits = col_str.bytes().take_while(u8::is_ascii_digit).count();
                col_str
                    .at(..col_digits)
                    .parse::<u32>()
                    .ok()
                    .filter(|&c| c > 0)
            } else {
                None
            };
            found = Some((line, col.unwrap_or(1)));
        }
        pos = start.min(bytes.len());
    }
    found
}

/// Renders lint diagnostics as SARIF 2.1.0 with populated `shortDescription`
/// and `help` metadata on every rule descriptor.
pub fn render_lint_sarif(
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    tool_version: &str,
) -> String {
    let mut codes: Vec<&str> = diagnostics.iter().map(|d| d.code.as_str()).collect();
    codes.sort_cold();
    codes.dedup();

    let mut out = String::from(r#"{"$schema":"#);
    push_json_str(&mut out, SARIF_SCHEMA);
    out.push_str(r#","version":"2.1.0","runs":[{"tool":{"driver":{"name":"weavon","version":"#);
    push_json_str(&mut out, tool_version);
    out.push_str(r#","rules":["#);
    for (idx, code) in codes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(r#"{"id":"#);
        push_json_str(&mut out, code);
        if let Some((short, help)) = rule_metadata(code) {
            out.push_str(r#","shortDescription":{"text":"#);
            push_json_str(&mut out, short);
            out.push_str(r#"},"help":{"text":"#);
            push_json_str(&mut out, help);
            out.push('}');
        }
        out.push('}');
    }
    out.push_str(r#"]}},"columnKind":"unicodeCodePoints","results":["#);
    for (idx, diag) in diagnostics.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let rule_index = codes.binary_search(&diag.code.as_str()).unwrap_or_default();
        out.push_str(r#"{"ruleId":"#);
        push_json_str(&mut out, &diag.code);
        out.push_str(r#","ruleIndex":"#);
        crate::util::push_u64(&mut out, rule_index as u64);
        out.push_str(r#","level":"#);
        push_json_str(&mut out, diag.severity.sarif_level());
        out.push_str(r#","message":{"text":"#);
        push_json_str(&mut out, &diag.message);
        out.push_str(r#"},"locations":["#);
        if let Some(range) = diag.primary.and_then(|s| sources.lookup_range(s)) {
            push_sarif_location(&mut out, &range, None);
        }
        out.push(']');
        let related: Vec<_> = diag
            .secondary
            .iter()
            .filter_map(|labeled| {
                sources
                    .lookup_range(labeled.span)
                    .map(|range| (range, labeled.label.as_str()))
            })
            .collect();
        if !related.is_empty() {
            out.push_str(r#","relatedLocations":["#);
            for (r_idx, (range, label)) in related.iter().enumerate() {
                if r_idx > 0 {
                    out.push(',');
                }
                push_sarif_location(&mut out, range, Some(label));
            }
            out.push(']');
        }
        if diag.help.is_some() || diag.suggestion.is_some() {
            out.push_str(r#","properties":{"#);
            let mut first = true;
            if let Some(help) = &diag.help {
                out.push_str(r#""help":"#);
                push_json_str(&mut out, help);
                first = false;
            }
            if let Some(suggestion) = &diag.suggestion {
                if !first {
                    out.push(',');
                }
                out.push_str(r#""suggestion":"#);
                push_json_str(&mut out, suggestion);
            }
            out.push('}');
        }
        out.push('}');
    }
    out.push_str("]}]}\n");
    out
}

fn push_sarif_location(out: &mut String, range: &weavon_core::SourceRange, message: Option<&str>) {
    out.push_str(r#"{"physicalLocation":{"artifactLocation":{"uri":"#);
    push_json_str(out, &sarif_file_uri(&range.file_name));
    out.push_str(r#"},"region":{"startLine":"#);
    crate::util::push_u64(out, range.start.line as u64);
    out.push_str(r#","startColumn":"#);
    crate::util::push_u64(out, range.start.col as u64);
    out.push_str(r#","endLine":"#);
    crate::util::push_u64(out, range.end.line as u64);
    out.push_str(r#","endColumn":"#);
    crate::util::push_u64(out, range.end.col as u64);
    out.push_str("}}");
    if let Some(msg) = message {
        out.push_str(r#","message":{"text":"#);
        push_json_str(out, msg);
        out.push('}');
    }
    out.push('}');
}

fn sarif_file_uri(name: &str) -> String {
    if name.is_empty() || name == "<stdin>" {
        return "stdin".to_owned();
    }
    crate::util::file_uri_ref(name)
}

fn push_json_str(out: &mut String, text: &str) {
    crate::util::push_json_str(out, text);
}

/// The settings of [`lint_document`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LintOptions {
    /// The folder for relative file links (`W006`). `None` uses the working
    /// folder of the host.
    pub base_dir: Option<String>,
    /// Checks that relative file links point to files (`W006`).
    pub check_local_files: bool,
    /// The known citation keys (`W009`). `None` turns the rule off.
    pub known_citations: Option<BTreeSet<String>>,
    /// Additional element identifiers defined in sibling documents or book
    /// chapters, accepted by fragment links (`W005`) and cross-references
    /// (`W008`).
    pub known_targets: BTreeSet<String>,
    /// The rule codes to skip, for example `W007`.
    pub disabled_rules: BTreeSet<String>,
}

/// Collects all element identifiers defined in `doc`, including explicit and
/// auto-generated `Attr.id` values, `{#tbl:...}` table caption labels, and
/// `{#eq:...}` display equation labels.
pub fn collect_document_ids(doc: &Pandoc) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for_each_node(&doc.blocks, &mut |_, node| {
        match node {
            NodeRef::Block(block) => match block {
                Block::CodeBlock(b) if !b.0.id.is_empty() => {
                    ids.insert(b.0.id.to_string());
                }
                Block::Header(b) if !b.1.id.is_empty() => {
                    ids.insert(b.1.id.to_string());
                }
                Block::Table(table) => {
                    if !table.attr.id.is_empty() {
                        ids.insert(table.attr.id.to_string());
                    } else if let Some(cap_id) = caption_label(&table.caption, "tbl:") {
                        ids.insert(cap_id.to_owned());
                    }
                }
                Block::Figure(b) if !b.0.id.is_empty() => {
                    ids.insert(b.0.id.to_string());
                }
                Block::Div(b) if !b.0.id.is_empty() => {
                    ids.insert(b.0.id.to_string());
                }
                Block::Para(inlines) | Block::Plain(inlines) => {
                    ids.extend(equation_labels(inlines));
                }
                _ => {}
            },
            NodeRef::Inline(inline) => match inline {
                Inline::Span(b) if !b.0.id.is_empty() => {
                    ids.insert(b.0.id.to_string());
                }
                Inline::Link(b) if !b.0.id.is_empty() => {
                    ids.insert(b.0.id.to_string());
                }
                Inline::Image(b) if !b.0.id.is_empty() => {
                    ids.insert(b.0.id.to_string());
                }
                Inline::Code(b) if !b.0.id.is_empty() => {
                    ids.insert(b.0.id.to_string());
                }
                _ => {}
            },
            _ => {}
        }
        true
    });
    ids
}

/// Extracts a trailing `{#prefix...}` label from a table caption.
fn caption_label<'a>(caption: &'a Caption, prefix: &str) -> Option<&'a str> {
    let (Block::Plain(inlines) | Block::Para(inlines)) = caption.long.last()? else {
        return None;
    };
    let Inline::Str(last) = inlines.last()? else {
        return None;
    };
    last.strip_prefix("{#")
        .and_then(|rest| rest.strip_suffix('}'))
        .filter(|id| id.starts_with(prefix) && !id.contains(char::is_whitespace))
}

/// Extracts `{#eq:...}` labels trailing display equations in `inlines`.
fn equation_labels(inlines: &[Inline]) -> Vec<String> {
    let mut out = Vec::new();
    for (idx, inline) in inlines.iter().enumerate() {
        if !matches!(inline, Inline::Math(MathType::DisplayMath, _)) {
            continue;
        }
        let mut cursor = idx + 1;
        while matches!(inlines.get(cursor), Some(Inline::Space | Inline::SoftBreak)) {
            cursor += 1;
        }
        let mut text = String::new();
        while let Some(Inline::Str(part)) = inlines.get(cursor) {
            text.push_str(part);
            cursor += 1;
            if text.ends_with('}') {
                break;
            }
        }
        if let Some(id) = text.strip_prefix("{#").and_then(|s| s.strip_suffix('}'))
            && id.starts_with("eq:")
            && !id.contains(char::is_whitespace)
        {
            out.push(id.to_owned());
        }
    }
    out
}

/// Checks a document and returns the diagnostics in rule order and then
/// in document order.
///
/// `raw_source` is the source text of the document. Rule `W010` reads its
/// YAML front matter. When the source map of `context` is empty and
/// `raw_source` is given, the function adds the source to the map, so that
/// each span has a file.
///
/// The span of a finding is the exact source span of its node when the
/// reader recorded spans (see [`Context::set_track_source_spans`]). Else
/// the rules search the source for the text of the node.
pub fn lint_document(
    doc: &Pandoc,
    raw_source: Option<&str>,
    options: &LintOptions,
    context: &mut Context,
) -> Vec<Diagnostic> {
    let Ok(findings) = lint(doc, raw_source, options, context, |_| {
        Ok::<_, Infallible>(())
    });
    findings
}

/// Checks a document like [`lint_document`], but stops when the cancel
/// token of `context` is cancelled or its deadline passes.
///
/// # Errors
///
/// Returns [`weavon_core::Error::Cancelled`] after a cancel, or
/// [`weavon_core::Error::Timeout`] after the deadline.
pub fn try_lint_document(
    doc: &Pandoc,
    raw_source: Option<&str>,
    options: &LintOptions,
    context: &mut Context,
) -> weavon_core::Result<Vec<Diagnostic>> {
    lint(doc, raw_source, options, context, Context::check_deadline)
}

fn lint<E>(
    doc: &Pandoc,
    raw_source: Option<&str>,
    options: &LintOptions,
    context: &mut Context,
    check: impl Fn(&Context) -> Result<(), E>,
) -> Result<Vec<Diagnostic>, E> {
    check(context)?;
    context.report_progress(&ProgressEvent::new(Stage::Lint));
    if context.source_map().is_empty()
        && let Some(source) = raw_source
    {
        context.source_map_mut().add_file("input", source);
    }
    let source = match raw_source {
        Some(text) => Some(text.to_owned()),
        None => context
            .source_map()
            .file_content(FileId(0))
            .map(str::to_owned),
    };
    let file = if source.is_some() && !context.source_map().is_empty() {
        Some(FileId(0))
    } else {
        None
    };
    let file_name = file
        .and_then(|id| context.source_map().file_name(id))
        .map(str::to_owned);
    let mut stop = Ok(());
    let facts = collect(
        &doc.blocks,
        context.span_table(),
        context.source_map(),
        file,
        &mut || {
            stop = check(context);
            stop.is_ok()
        },
    );
    stop?;
    let mut lint = Linter::new(options, source.as_deref(), file, file_name.as_deref());
    lint.headings(&facts);
    lint.images(&facts);
    lint.empty_links(&facts);
    lint.duplicate_ids(&facts);
    lint.fragments(&facts);
    if options.check_local_files {
        lint.local_files(&facts, context);
    }
    lint.tables(&facts);
    lint.crossrefs(&facts);
    lint.citations(&facts);
    lint.front_matter();
    Ok(lint.out)
}

const CHECK_INTERVAL: u32 = 256;

/// The parts of a document that the rules check, in document order. Each
/// part has the source span of its node, when the reader recorded it.
#[derive(Default)]
struct Facts {
    headings: Vec<(i64, String, Option<ByteSpan>)>,
    /// Identifiers with the kind of their element.
    ids: Vec<(String, &'static str, Option<ByteSpan>)>,
    /// Images: alternative text and URL.
    images: Vec<(String, String, Option<ByteSpan>)>,
    /// Links: text, whether the text has an image, and URL.
    links: Vec<(String, bool, String, Option<ByteSpan>)>,
    /// The number of each table without a header row, from 1.
    headless_tables: Vec<(usize, Option<ByteSpan>)>,
    tables: usize,
    citations: Vec<(String, Option<ByteSpan>)>,
    prose_refs: Vec<String>,
    literals: Vec<ByteSpan>,
}

/// Collects the facts of a document with the recorded node spans.
fn collect(
    blocks: &[Block],
    spans: &SpanTable,
    sources: &SourceMap,
    file: Option<FileId>,
    check: &mut dyn FnMut() -> bool,
) -> Facts {
    let mut facts = Facts::default();
    let mut nodes = 0u32;
    let mut stopped = false;
    // A span is valid only for a node of the recorded kind: a later step
    // (a filter or a transclusion) can change the tree.
    let span_of = |path: &weavon_ast::source::NodePath, kind: NodeKind| {
        let entry = spans.entry(path).filter(|entry| entry.kind.matches(kind))?;
        to_byte_span(entry.span, sources, file)
    };
    for_each_node(blocks, &mut |path, node| {
        nodes = nodes.wrapping_add(1);
        stopped = stopped || (nodes.is_multiple_of(CHECK_INTERVAL) && !check());
        if stopped {
            return false;
        }
        let span = || span_of(path, node.kind());
        let id = |facts: &mut Facts, attr: &Attr, kind: &'static str| {
            if !attr.id.is_empty() {
                facts.ids.push((attr.id.to_string(), kind, span()));
            }
        };
        match node {
            NodeRef::Block(block) => match block {
                Block::CodeBlock(b) => {
                    id(&mut facts, &b.0, "code block");
                    facts.literals.extend(span());
                }
                Block::RawBlock(_) => facts.literals.extend(span()),
                Block::Header(b) => {
                    let (level, attr, inlines) = &**b;
                    id(&mut facts, attr, "heading");
                    facts.headings.push((*level, stringify(inlines), span()));
                }
                Block::Table(table) => {
                    id(&mut facts, &table.attr, "table");
                    if table.attr.id.is_empty()
                        && let Some(cap_id) = caption_label(&table.caption, "tbl:")
                    {
                        facts.ids.push((cap_id.to_owned(), "table", span()));
                    }
                    facts.tables += 1;
                    if table.head.rows.is_empty() {
                        facts.headless_tables.push((facts.tables, span()));
                    }
                }
                Block::Figure(b) => id(&mut facts, &b.0, "figure"),
                Block::Div(b) => id(&mut facts, &b.0, "div"),
                Block::Para(inlines) | Block::Plain(inlines) => {
                    for eq_id in equation_labels(inlines) {
                        facts.ids.push((eq_id, "equation", span()));
                    }
                }
                _ => {}
            },
            NodeRef::Inline(inline) => match inline {
                Inline::Cite(b) => {
                    let span = span();
                    facts
                        .citations
                        .extend(b.0.iter().map(|citation| (citation.id.to_string(), span)));
                }
                Inline::Span(b) => id(&mut facts, &b.0, "span"),
                Inline::Link(b) => {
                    let (attr, children, target) = &**b;
                    id(&mut facts, attr, "link");
                    let has_image = children
                        .iter()
                        .any(|child| matches!(child, Inline::Image(..)));
                    facts.links.push((
                        stringify(children),
                        has_image,
                        target.url.to_string(),
                        span(),
                    ));
                }
                Inline::Image(b) => {
                    let (attr, alt, target) = &**b;
                    id(&mut facts, attr, "image");
                    let span = span();
                    facts
                        .images
                        .push((stringify(alt), target.url.to_string(), span));
                    facts.literals.extend(span);
                    // The rules do not check the description of an image.
                    return false;
                }
                Inline::Code(b) => {
                    id(&mut facts, &b.0, "code");
                    facts.literals.extend(span());
                }
                Inline::RawInline(_) | Inline::Math(..) => facts.literals.extend(span()),
                Inline::Str(text) => facts.prose_refs.extend(
                    text.match_indices('@')
                        .filter_map(|(at, _)| crossref_key(text, at))
                        .map(str::to_owned),
                ),
                _ => {}
            },
            _ => {}
        }
        true
    });
    facts
}

/// The key follows the citation key syntax of the Pandoc manual.
fn crossref_key(text: &str, at: usize) -> Option<&str> {
    let mut before = text.at(..at).trim_end_matches('\\').chars().rev();
    let ends_word = match before.next() {
        None => true,
        Some('-') => before
            .next()
            .is_none_or(|c| c.is_whitespace() || "[({;".contains(c)),
        Some('\'') => !before.next().is_some_and(char::is_alphanumeric),
        Some(c) => c.is_whitespace() || "*_([{<\";“‘（【「『«".contains(c),
    };
    if !ends_word {
        return None;
    }
    let rest = text.at(at + 1..);
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut end = 0;
    let mut chars = rest.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if word(c) {
            end = index + c.len_utf8();
        } else if end == 0
            || !":.#$%&-+?<>~/".contains(c)
            || !chars.peek().is_some_and(|&(_, next)| word(next))
        {
            break;
        }
    }
    let key = rest.at(..end);
    crate::util::crossref_target(key).map(|_| key)
}

/// Maps a span of the reader input to a span of a file of the source map.
fn to_byte_span(span: SourceSpan, sources: &SourceMap, file: Option<FileId>) -> Option<ByteSpan> {
    sources
        .map_concat_range(span.start, span.end)
        .or_else(|| Some(ByteSpan::new(file?, span.start, span.end)))
}

#[cfg(test)]
mod tests;
