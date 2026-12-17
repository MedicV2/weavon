use std::io::ErrorKind;
use std::ops::Range;
use std::path::Path;

use weavon::ast::Pandoc;
use weavon::ast::sort::SortCold as _;
use weavon::ast::source::NodePath;
use weavon::lint::lint_document;
use weavon::pipeline::read_bytes;
use weavon::rag::estimate_tokens;
use weavon::{Context, Diagnostic, SourceMap};
use weavon_core::locator::{BlockNo, Locator, Part};
use weavon_core::revision::{AnalysisId, Revision, Sha256Digest};
use weavon_core::shared::stringify_blocks;
use weavon_core::{FormatId, PathKind};

use super::handlers::{input_format, io_error, write_doc};
use super::tools::{Out, ToolError};
use super::{Args, McpServer};
use crate::rpc::quote as q;

const ANALYSIS_ID: &str = concat!("weavon-", env!("CARGO_PKG_VERSION"), "/blocks");
const DEFAULT_TOKENS: usize = 4000;
const DEFAULT_MATCHES: usize = 20;
const MAX_MATCH_TEXT: usize = 300;
const INPUT_SOURCE: &str = "-";
pub(super) const ITEMS_PER_DEADLINE_CHECK: usize = 1024;

pub(super) struct Parsed {
    revision: Revision,
    pub(super) format: String,
    pub(super) doc: Pandoc,
    text: Option<String>,
    ranges: Vec<Option<Range<usize>>>,
    sorted_starts: Vec<(usize, usize)>,
    addressable: bool,
}

impl Parsed {
    pub(super) fn address(&self, index: usize) -> Option<String> {
        let block = BlockNo::new(u32::try_from(index + 1).ok()?)?;
        let source = self.revision.source_id.as_str();
        let locator = Locator::new(source, Part::DocBlock { block }).ok()?;
        self.addressable.then(|| locator.to_string())
    }

    pub(super) fn block_at(&self, decoded_offset: usize) -> Option<usize> {
        let after = self
            .sorted_starts
            .partition_point(|&(start, _)| start <= decoded_offset);
        let (_, index) = *self.sorted_starts.get(after.checked_sub(1)?)?;
        let range = self.ranges.get(index)?.as_ref()?;
        range.contains(&decoded_offset).then_some(index)
    }

    pub(super) fn revision_json(&self) -> String {
        revision_json(&self.revision)
    }

    fn block_index(&self, part: &Part) -> Result<usize, ToolError> {
        let count = self.doc.blocks.len();
        let block = match part {
            _ if !self.addressable => {
                return Err(ToolError::option(weavon_data::concat3(
                    "a ",
                    &self.format,
                    " document has no block addresses; read it with no `address`",
                )));
            }
            Part::DocBlock { block } => block.get(),
            _ => {
                return Err(ToolError::option(
                    "`address` names a block, for example `b2`",
                ));
            }
        };
        match usize::try_from(block - 1) {
            Ok(index) if index < count => Ok(index),
            _ if count == 0 => Err(ToolError::option("the document has no blocks")),
            _ => Err(ToolError::option(format!(
                "the document has no block b{block}; its blocks are b1 to b{count}"
            ))),
        }
    }

    fn part_text(&self, index: usize, cx: &mut Context) -> Result<String, ToolError> {
        let range = self.ranges.get(index).cloned().flatten();
        if let Some(text) = self
            .text
            .as_deref()
            .zip(range)
            .and_then(|(text, range)| text.get(range))
        {
            return Ok(text.to_owned());
        }
        let block = Pandoc {
            blocks: vec![self.doc.blocks[index].clone()],
            ..Pandoc::default()
        };
        markdown(&block, cx)
    }
}

fn markdown(doc: &Pandoc, cx: &mut Context) -> Result<String, ToolError> {
    match write_doc(doc, "llm-markdown", cx)? {
        weavon::Output::Text(text) => Ok(text.into_string()),
        weavon::Output::Binary(_) => Ok(String::new()),
    }
}

fn revision(source: &str, bytes: &[u8]) -> Revision {
    Revision::new(
        source,
        Sha256Digest::of(bytes),
        AnalysisId::new(ANALYSIS_ID),
    )
}

fn revision_json(revision: &Revision) -> String {
    format!(
        r#"{{"source":{},"source_sha256":"{}","analysis_id":{}}}"#,
        q(&revision.source_id),
        revision.digest,
        q(&revision.analysis.segmentation_version)
    )
}

/// Omits a member with no value, by rule 7 of ADR 0003.
pub(super) fn comma_member(key: &str, value: Option<&str>) -> String {
    value.map_or_else(String::new, |value| format!(r#","{key}":{}"#, q(value)))
}

fn is_docx(a: Args<'_>, bytes: &[u8], path: &str) -> bool {
    input_format(a, bytes, Some(path))
        .is_ok_and(|format| FormatId::from_name(&format) == Some(FormatId::Docx))
}

fn match_json(path: &str, line: Option<usize>, text: &str, address: Option<String>) -> String {
    let text = text.trim();
    let end = (0..=MAX_MATCH_TEXT.min(text.len()))
        .rev()
        .find(|&end| text.is_char_boundary(end))
        .unwrap_or_default();
    let line = line.map_or_else(String::new, |line| format!(r#","line":{line}"#));
    format!(
        r#"{{"path":{}{line},"text":{}{}}}"#,
        q(path),
        q(&text[..end]),
        comma_member("address", address.as_deref()),
    )
}

fn locate(address: &str) -> Result<Locator, ToolError> {
    let text = if address.contains('#') {
        address.to_owned()
    } else {
        weavon_data::concat2("-#", address)
    };
    text.parse()
        .map_err(|error: weavon_core::locator::LocatorError| {
            ToolError::option(format!("the address `{address}` is not valid. {error}"))
        })
}

pub(super) fn upper_token_estimate(text: &str) -> usize {
    let mut words_and_marks = 0;
    let mut in_word = false;
    for c in text.chars() {
        let word = c.is_ascii_alphanumeric();
        words_and_marks += match c {
            _ if word => usize::from(!in_word),
            _ if c.is_whitespace() => 0,
            _ if c.is_ascii() => 1,
            _ => c.len_utf8() - 1,
        };
        in_word = word;
    }
    text.len()
        .div_ceil(4)
        .max(words_and_marks)
        .max(estimate_tokens(text))
}

#[derive(Debug, PartialEq)]
struct Capped<'t> {
    text: &'t str,
    truncated: bool,
}

fn cap_tokens(text: &str, cap: usize) -> Capped<'_> {
    if upper_token_estimate(text) <= cap {
        return Capped {
            text,
            truncated: false,
        };
    }
    let start = |end: usize| {
        let end = (0..=end)
            .rev()
            .find(|&end| text.is_char_boundary(end))
            .unwrap_or_default();
        text.get(..end).unwrap_or_default()
    };
    let (mut fits, mut over) = (
        0,
        text.len().min(cap.saturating_mul(4).saturating_add(4)) + 1,
    );
    while over - fits > 1 {
        let middle = fits + (over - fits) / 2;
        if upper_token_estimate(start(middle)) <= cap {
            fits = middle;
        } else {
            over = middle;
        }
    }
    let start = start(fits);
    let cut = match start.rfind([' ', '\n']) {
        Some(end) if !start[..end].trim_end().is_empty() => &start[..end],
        _ => start,
    };
    Capped {
        text: cut.trim_end(),
        truncated: true,
    }
}

impl McpServer {
    pub(super) fn parse(
        &self,
        path: Option<&str>,
        a: Args<'_>,
        cx: &mut Context,
    ) -> Result<Parsed, ToolError> {
        let (bytes, name) = self.source_at(path, a, cx)?;
        parse_bytes(name.as_deref(), &bytes, a, cx)
    }

    pub(super) fn read_part(&self, a: Args<'_>, cx: &mut Context) -> Result<Out, ToolError> {
        let address = a.str("address");
        let locator = address.map(locate).transpose()?;
        let named = locator
            .as_ref()
            .filter(|_| address.is_some_and(|address| address.contains('#')));
        let path = match (a.str("path"), a.str("input")) {
            (None, None) => named.map(Locator::path),
            (path, _) => path,
        };
        let parsed = self.parse(path, a, cx)?;
        if let Some(named) = named
            && Path::new(named.path()) != Path::new(&parsed.revision.source_id)
        {
            return Err(ToolError::option(weavon_data::concat3(
                "the address `",
                address.unwrap_or_default(),
                "` names another file",
            )));
        }
        let (text, address) = match &locator {
            Some(locator) => {
                let index = parsed.block_index(locator.part())?;
                (parsed.part_text(index, cx)?, parsed.address(index))
            }
            None => match &parsed.text {
                Some(text) => (text.clone(), Some(parsed.revision.source_id.clone())),
                None => (
                    markdown(&parsed.doc, cx)?,
                    Some(parsed.revision.source_id.clone()),
                ),
            },
        };
        let Capped { text, truncated } =
            cap_tokens(&text, a.num("tokens").unwrap_or(DEFAULT_TOKENS));
        Ok(Out::Members(format!(
            r#""text":{},"revision":{},"tokens":{},"truncated":{truncated}{}"#,
            q(text),
            parsed.revision_json(),
            upper_token_estimate(text),
            comma_member("address", address.as_deref()),
        )))
    }

    pub(super) fn find(&self, a: Args<'_>, cx: &mut Context) -> Result<Out, ToolError> {
        let query = a.need("query")?;
        if query.is_empty() {
            return Err(ToolError::option("argument `query` must not be empty"));
        }
        let path = a.need("path")?;
        if Path::new(path).has_root() {
            return Err(ToolError::option(
                "argument `path` must be a path in the root, not an absolute path",
            ));
        }
        let path = match path.trim_end_matches(std::path::is_separator) {
            "" => ".",
            path => path,
        };
        let limit = a.num("limit").unwrap_or(DEFAULT_MATCHES).max(1);
        let case_sensitive = a.flag("case_sensitive");
        let fold = |text: &str| {
            if case_sensitive {
                text.to_owned()
            } else {
                text.to_lowercase()
            }
        };
        let needle = fold(query);
        let max_input = cx.limits.max_input_size;
        let single = match cx.host().path_kind(&self.full_path(path)?, false) {
            Ok(PathKind::Directory) => false,
            Ok(PathKind::File) => true,
            kind => {
                let kind = match kind {
                    Ok(PathKind::Missing) => ErrorKind::NotFound,
                    Ok(_) => ErrorKind::InvalidInput,
                    Err(error) => error.kind(),
                };
                return Err(io_error(path, kind, max_input));
            }
        };
        let mut pending = vec![path.to_owned()];
        let mut matches = Vec::new();
        let mut truncated = false;
        let mut revision = String::new();
        'files: while let Some(file) = pending.pop() {
            cx.check_deadline()?;
            if !single {
                let full = self.full_path(&file)?;
                match cx.host().path_kind(&full, false) {
                    Ok(PathKind::Directory) => {
                        let Ok(mut names) = cx.host().list_directory(&full) else {
                            continue;
                        };
                        names.sort_cold();
                        for name in names.iter().rev().filter(|name| !name.starts_with('.')) {
                            pending.push(if file == "." {
                                name.to_string()
                            } else {
                                weavon_data::concat3(&file, "/", name)
                            });
                        }
                        continue;
                    }
                    Ok(PathKind::File) => {}
                    _ => continue,
                }
            }
            let bytes = match self.read_file(&file, cx) {
                Ok(bytes) => bytes,
                Err(error) if single => return Err(error),
                Err(_) => continue,
            };
            if single {
                let source = self::revision(&file, &bytes);
                revision = weavon_data::concat2(r#","revision":"#, &revision_json(&source));
            }
            let Ok(raw) = std::str::from_utf8(&bytes) else {
                if !is_docx(a, &bytes, &file) {
                    continue;
                }
                let parsed = match parse_bytes(Some(&file), &bytes, a, cx) {
                    Ok(parsed) => parsed,
                    Err(error) if single => return Err(error),
                    Err(_) => continue,
                };
                for (index, block) in parsed.doc.blocks.iter().enumerate() {
                    if index % ITEMS_PER_DEADLINE_CHECK == 0 {
                        cx.check_deadline()?;
                    }
                    let text = stringify_blocks(std::slice::from_ref(block));
                    if !fold(&text).contains(&needle) {
                        continue;
                    }
                    if matches.len() == limit {
                        truncated = true;
                        break 'files;
                    }
                    matches.push(match_json(&file, None, &text, parsed.address(index)));
                }
                continue;
            };
            if raw.contains('\0') || !fold(raw).contains(&needle) {
                continue;
            }
            let parsed = parse_bytes(Some(&file), &bytes, a, cx).ok();
            let text = parsed
                .as_ref()
                .and_then(|p| p.text.as_deref())
                .unwrap_or(raw);
            let mut offset = 0;
            for (number, line) in text.split_inclusive('\n').enumerate() {
                if number % ITEMS_PER_DEADLINE_CHECK == 0 {
                    cx.check_deadline()?;
                }
                let start = offset;
                offset += line.len();
                if !fold(line).contains(&needle) {
                    continue;
                }
                if matches.len() == limit {
                    truncated = true;
                    break 'files;
                }
                let address = parsed
                    .as_ref()
                    .and_then(|p| p.block_at(start).and_then(|index| p.address(index)));
                matches.push(match_json(&file, Some(number + 1), line, address));
            }
        }
        Ok(Out::Members(format!(
            r#""matches":[{}],"truncated":{truncated}{revision}"#,
            matches.join(",")
        )))
    }

    pub(super) fn check(&self, a: Args<'_>, cx: &mut Context) -> Result<Out, ToolError> {
        let path = a.str("path");
        let parsed = self.parse(path, a, cx)?;
        let options = self.lint_options(path);
        let diagnostics = lint_document(&parsed.doc, parsed.text.as_deref(), &options, cx);
        let findings: Vec<String> = diagnostics
            .iter()
            .map(|diagnostic| self.finding(&parsed, diagnostic, cx.source_map()))
            .collect();
        Ok(Out::Members(format!(
            r#""findings":[{}],"revision":{}"#,
            findings.join(","),
            parsed.revision_json()
        )))
    }

    fn finding(&self, parsed: &Parsed, diagnostic: &Diagnostic, sources: &SourceMap) -> String {
        let address = diagnostic
            .primary
            .and_then(|span| parsed.block_at(span.start as usize))
            .and_then(|index| parsed.address(index));
        let location = diagnostic
            .primary
            .and_then(|span| sources.lookup_range(span))
            .map(|range| {
                format!(
                    r#","location":{{"start_line":{},"start_col":{},"end_line":{},"end_col":{}}}"#,
                    range.start.line, range.start.col, range.end.line, range.end.col
                )
            });
        let fix = match (&diagnostic.help, &diagnostic.suggestion) {
            (None, None) => String::new(),
            (help, suggestion) => {
                let text = help.clone().unwrap_or_else(|| {
                    weavon_data::concat3("Use `", suggestion.as_deref().unwrap_or_default(), "`.")
                });
                let edit = match (suggestion, &location) {
                    (Some(suggestion), Some(_)) => {
                        format!(r#","kind":"edit","replace":{}"#, q(suggestion))
                    }
                    _ => String::new(),
                };
                format!(r#","fix":{{"text":{}{edit}}}"#, q(&text))
            }
        };
        format!(
            r#"{{"code":{},"severity":"{}","message":{}{}{}{fix}}}"#,
            q(&diagnostic.code),
            diagnostic.severity.as_str(),
            q(&self.redact_root(&diagnostic.message)),
            comma_member("address", address.as_deref()),
            location.unwrap_or_default(),
        )
    }
}

pub(super) fn parse_bytes(
    name: Option<&str>,
    bytes: &[u8],
    a: Args<'_>,
    cx: &mut Context,
) -> Result<Parsed, ToolError> {
    let format = input_format(a, bytes, name)?;
    let family = weavon::formats::format_spec_with_mode(&format, weavon::CompatMode::Native).name;
    let addressable = !matches!(
        FormatId::from_name(&family),
        Some(FormatId::Pdf | FormatId::Pptx | FormatId::Xlsx)
    );
    cx.span_table_mut().clear();
    cx.set_track_source_spans(true);
    let read = read_bytes(
        bytes,
        name.unwrap_or_default(),
        Some(&format),
        false,
        false,
        cx,
    )?;
    let count = read.document.blocks.len();
    let mut ranges = Vec::with_capacity(count);
    let mut sorted_starts = Vec::with_capacity(count);
    for index in 0..count {
        let path = u32::try_from(index).map(|index| NodePath::from_indices([index]));
        let range = path
            .ok()
            .and_then(|path| Some(cx.span_table().get(&path)?.range()));
        if let Some(range) = &range {
            sorted_starts.push((range.start, index));
        }
        ranges.push(range);
    }
    sorted_starts.sort_unstable();
    Ok(Parsed {
        revision: revision(name.unwrap_or(INPUT_SOURCE), bytes),
        format,
        doc: read.document,
        text: read.text,
        ranges,
        sorted_starts,
        addressable,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::mcp::{MIB, McpConfig, structured, temp_root};

    fn server(root: &std::path::Path) -> McpServer {
        McpServer::new(McpConfig {
            root: Some(root.to_path_buf()),
            max_input: MIB,
            ..McpConfig::default()
        })
        .unwrap()
    }

    fn message(root: &Value) -> &str {
        root["diagnostics"][0]["message"].as_str().unwrap()
    }

    fn matches(found: &Value) -> Vec<(&str, Option<&str>, u64)> {
        found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["path"].as_str().unwrap(),
                    m.get("address").map(|address| address.as_str().unwrap()),
                    m["line"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn find_gives_each_matching_line_with_its_block_address() {
        let root = temp_root("find");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let a = "# Pets\n\nFirst line about cats.\nSecond CATS line.\n\nDogs.\n";
        std::fs::write(root.join("a.md"), a).unwrap();
        std::fs::write(root.join("b.txt"), "cats here\n").unwrap();
        std::fs::write(root.join("crlf.md"), "# Pets\r\n\r\nSome cats.\r\n").unwrap();
        std::fs::write(root.join("sub/c.md"), "Some cats.\n").unwrap();
        std::fs::write(root.join("sub.md"), "More cats.\n").unwrap();
        std::fs::write(root.join(".hidden.md"), "cats\n").unwrap();
        std::fs::write(root.join("binary.md"), "cats\0\n").unwrap();
        std::fs::write(root.join("latin1.md"), b"cats \xe9\n").unwrap();
        let big = "cats ".repeat(usize::try_from(MIB).unwrap() / 5 + 1);
        std::fs::write(root.join("big.md"), big).unwrap();
        let server = server(&root);

        let (failed, found) = structured(&server, "find", json!({"query": "cats", "path": "."}));
        assert!(!failed, "{found}");
        assert_eq!(
            matches(&found),
            [
                ("a.md", Some("a.md#b2"), 3),
                ("a.md", Some("a.md#b2"), 4),
                ("b.txt", Some("b.txt#b1"), 1),
                ("crlf.md", Some("crlf.md#b2"), 3),
                ("sub/c.md", Some("sub/c.md#b1"), 1),
                ("sub.md", Some("sub.md#b1"), 1),
            ]
        );
        assert_eq!(found["matches"][0]["text"], "First line about cats.");
        assert_eq!(found["matches"][3]["text"], "Some cats.");
        assert_eq!(found["truncated"], false);
        assert_eq!(found["untrusted"], true);
        assert!(found.get("revision").is_none(), "{found}");

        let args = json!({"query": "CATS", "path": "a.md", "case_sensitive": true});
        let (_, one) = structured(&server, "find", args);
        assert_eq!(one["matches"].as_array().unwrap().len(), 1, "{one}");
        assert_eq!(one["matches"][0]["line"], 4);
        let digest = Sha256Digest::of(a.as_bytes()).to_string();
        assert_eq!(one["revision"]["source"], "a.md");
        assert_eq!(one["revision"]["source_sha256"], digest.as_str());

        let native = format!("sub{}", std::path::MAIN_SEPARATOR);
        for (path, limit) in [
            ("", 1),
            ("sub", 1),
            ("sub/", 1),
            (native.as_str(), 1),
            (".", 4),
        ] {
            let args = json!({"query": "cats", "path": path, "limit": limit});
            let (failed, limited) = structured(&server, "find", args);
            assert!(!failed, "{path}: {limited}");
            let found = matches(&limited);
            assert_eq!(found.len(), limit, "{path}");
            let in_sub = path.starts_with("sub");
            assert_eq!(limited["truncated"], !in_sub, "{path}");
            if in_sub {
                assert_eq!(found[0].0, "sub/c.md", "{path}");
            }
        }

        let refusals = [
            ("..", "E_IO", "permission denied"),
            ("missing", "E_IO", "does not exist"),
            ("sub/../..", "E_IO", "permission denied"),
            ("/", "E_OPTION", "not an absolute path"),
            ("///", "E_OPTION", "not an absolute path"),
            ("/etc", "E_OPTION", "not an absolute path"),
            ("big.md", "E_LIMIT", "the limit that --max-input 1 sets"),
        ];
        for (path, code, reason) in refusals {
            let (failed, refused) =
                structured(&server, "find", json!({"query": "cats", "path": path}));
            assert!(failed, "{path}: {refused}");
            assert_eq!(refused["diagnostics"][0]["code"], code, "{path}: {refused}");
            assert!(message(&refused).ends_with(reason), "{path}: {refused}");
        }
        let (failed, empty) = structured(&server, "find", json!({"query": "", "path": "."}));
        assert!(failed, "{empty}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn find_and_edit_give_the_address_of_each_of_many_blocks() {
        let root = temp_root("many-blocks");
        let blocks = 20_000;
        std::fs::write(root.join("a.md"), "x\n\n".repeat(blocks)).unwrap();
        let server = McpServer::new(McpConfig {
            root: Some(root.clone()),
            ..McpConfig::default()
        })
        .unwrap();
        let started = std::time::Instant::now();
        let args = json!({"query": "x", "path": "a.md", "limit": blocks});
        let (failed, found) = structured(&server, "find", args);
        assert!(!failed, "{:.300}", found.to_string());
        let found = matches(&found);
        assert_eq!(found.len(), blocks);
        assert_eq!(found[blocks - 1], ("a.md", Some("a.md#b20000"), 39_999));
        let args =
            json!({"path": "a.md", "old": "x", "new": "y", "replace_all": true, "dry_run": true});
        let (failed, receipt) = structured(&server, "edit", args);
        assert!(!failed, "{:.300}", receipt.to_string());
        let changes = receipt["changes"].as_array().unwrap();
        assert_eq!(changes.len(), blocks);
        assert_eq!(
            changes[blocks - 1],
            json!({"line": 39_999, "address": "a.md#b20000"})
        );
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn read_gives_one_block_or_the_document_within_the_token_cap() {
        let root = temp_root("read");
        let words = "word ".repeat(400);
        let text = format!("# Title\n\nShort block.\n\n{words}\n");
        std::fs::write(root.join("a#1.md"), &text).unwrap();
        std::fs::write(root.join("empty.md"), "").unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let crlf = "# Pets\r\n\r\nSome cats.\r\nMore cats.\r\n\r\nDogs.\r\n";
        std::fs::write(root.join("sub/crlf.md"), crlf).unwrap();
        let server = server(&root);

        let (failed, whole) = structured(&server, "read", json!({"path": "a#1.md", "tokens": 50}));
        assert!(!failed, "{whole}");
        let part = whole["text"].as_str().unwrap();
        assert!(text.starts_with(part) && part.len() < text.len(), "{part}");
        assert!(whole["tokens"].as_u64().unwrap() <= 50, "{whole}");
        assert_eq!(whole["truncated"], true);
        assert_eq!(whole["address"], "a#1.md");
        assert_eq!(whole["untrusted"], true);
        let revision = &whole["revision"];
        assert_eq!(revision["source"], "a#1.md");
        let digest = Sha256Digest::of(text.as_bytes()).to_string();
        assert_eq!(revision["source_sha256"], digest.as_str());
        assert_eq!(revision["analysis_id"], ANALYSIS_ID);

        for args in [
            json!({"path": "a#1.md", "address": "b2"}),
            json!({"address": "a%231.md#b2"}),
        ] {
            let (failed, block) = structured(&server, "read", args.clone());
            assert!(!failed, "{args}: {block}");
            assert_eq!(block["text"], "Short block.", "{args}");
            assert_eq!(block["address"], "a%231.md#b2", "{args}");
            assert_eq!(block["truncated"], false);
        }

        let native = format!("sub{}crlf.md", std::path::MAIN_SEPARATOR);
        for args in [
            json!({"address": "sub/crlf.md#b2"}),
            json!({"path": native, "address": "sub/crlf.md#b2"}),
        ] {
            let (failed, block) = structured(&server, "read", args.clone());
            assert!(!failed, "{args}: {block}");
            assert_eq!(block["text"], "Some cats.\nMore cats.", "{args}");
        }
        let (_, capped) = structured(&server, "read", json!({"path": native, "tokens": 6}));
        assert_eq!(capped["text"], "# Pets\n\nSome cats.", "{capped}");
        assert_eq!(capped["truncated"], true);

        let refusals = [
            ("a#1.md", "b0", "Block numbers count from 1"),
            ("a#1.md", "b02", "A number has no leading zero"),
            ("a#1.md", "b4", "no block b4; its blocks are b1 to b3"),
            ("a#1.md", "h1", "names a block, for example `b2`"),
            ("a#1.md", "other.md#b1", "names another file"),
            ("a#1.md", "#b1", "A locator has a path before the `#`"),
            ("a#1.md", "b1\u{7}", "A locator holds no control character"),
            (
                "a#1.md",
                "a%231.md#b1\n",
                "A locator holds no control character",
            ),
            ("empty.md", "b1", "the document has no blocks"),
        ];
        for (path, address, reason) in refusals {
            let args = json!({"path": path, "address": address});
            let (failed, refused) = structured(&server, "read", args);
            assert!(failed, "{address}: {refused}");
            assert_eq!(refused["diagnostics"][0]["code"], "E_OPTION", "{address}");
            assert!(message(&refused).ends_with(reason), "{address}: {refused}");
        }
        let (failed, refused) = structured(&server, "read", json!({"address": "#b1"}));
        assert!(failed, "{refused}");
        let (_, input) = structured(
            &server,
            "read",
            json!({"input": "A\n\nB\n", "address": "b2"}),
        );
        assert_eq!(input["text"], "B");
        assert_eq!(input["address"], "-#b2");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_pdf_has_parts_with_no_address_and_read_says_so() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let (failed, pdf) = structured(
            &server,
            "convert",
            json!({"input": "# A\n\nText.", "to": "pdf"}),
        );
        assert!(!failed, "{pdf}");
        let pdf = pdf["base64"].as_str().unwrap();
        let (failed, inspected) =
            structured(&server, "inspect", json!({"input": pdf, "from": "pdf"}));
        assert!(!failed, "{inspected}");
        let parts = inspected["parts"].as_array().unwrap();
        assert!(!parts.is_empty(), "{inspected}");
        for part in parts {
            assert!(part.get("address").is_none(), "{part}");
        }
        let args = json!({"input": pdf, "from": "pdf", "address": "b1"});
        let (failed, refused) = structured(&server, "read", args);
        assert!(failed, "{refused}");
        assert_eq!(
            message(&refused),
            "a pdf document has no block addresses; read it with no `address`"
        );
    }

    #[test]
    fn cap_tokens_keeps_a_start_of_the_text_within_the_cap() {
        let cut = |text| Capped {
            text,
            truncated: true,
        };
        let texts = [
            String::new(),
            "one two three".to_owned(),
            "word ".repeat(1000),
            "line\r\n".repeat(300),
            "é".repeat(999),
            "東京".repeat(500),
            "a,".repeat(700),
            "🙂 x".repeat(300),
            format!(" {}", "x".repeat(50)),
        ];
        for text in &texts {
            for cap in [0, 1, 3, 10, 100, 5000, usize::MAX] {
                let Capped {
                    text: start,
                    truncated,
                } = cap_tokens(text, cap);
                assert!(text.starts_with(start), "{cap}");
                assert_eq!(truncated, upper_token_estimate(text) > cap, "{cap}");
                if truncated {
                    assert!(upper_token_estimate(start) <= cap, "{cap}: {start}");
                    assert!(!start.ends_with(char::is_whitespace), "{cap}: {start}");
                } else {
                    assert_eq!(start, text);
                }
            }
        }
        assert_eq!(cap_tokens("one two three four", 3), cut("one two"));
        assert_eq!(cap_tokens("one\r\ntwo\r\nthree four", 3), cut("one\r\ntwo"));
        assert_eq!(cap_tokens("🙂a", 3), cut("🙂"));
        assert_eq!(cap_tokens("東aa", 2), cut("東"));
        let spaced = format!(" {}", "x".repeat(50));
        assert_eq!(cap_tokens(&spaced, 5), cut(&spaced[..20]));
        for (text, at_least) in [("東京都", 3), ("🙂🙂", 4), ("привет мир", 3)] {
            assert!(upper_token_estimate(text) >= at_least, "{text}");
        }
    }

    #[test]
    fn inspect_and_check_give_block_addresses() {
        let root = temp_root("inspect");
        std::fs::write(root.join("a.md"), "# A\n\nText [x](#nowhere).\n\n- item\n").unwrap();
        let server = server(&root);
        let (failed, inspected) = structured(&server, "inspect", json!({"path": "a.md"}));
        assert!(!failed, "{inspected}");
        assert_eq!(
            inspected["parts"],
            json!([
                {"address": "a.md#b1", "kind": "Header"},
                {"address": "a.md#b2", "kind": "Para"},
                {"address": "a.md#b3", "kind": "BulletList"}
            ])
        );
        assert_eq!(inspected["outline"][0]["address"], "a.md#b1");
        assert_eq!(inspected["revision"]["source"], "a.md");
        assert_eq!(inspected["untrusted"], true);

        let (failed, checked) = structured(&server, "check", json!({"path": "a.md"}));
        assert!(!failed, "{checked}");
        let finding = &checked["findings"][0];
        assert_eq!(finding["code"], "W005");
        assert_eq!(finding["address"], "a.md#b2");
        assert_eq!(finding["severity"], "warning");
        assert_eq!(checked["revision"]["source"], "a.md");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn check_finds_a_sibling_file_and_writes_an_edit_fix_only_with_a_location() {
        let root = temp_root("check-fix");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/img.png"), b"png").unwrap();
        std::fs::write(root.join("top.png"), b"png").unwrap();
        let text =
            "---\nversion: 1.10\n---\n\n# Title\n\n[x](#titel) ![a](img.png) ![b](top.png)\n";
        std::fs::write(root.join("sub/a.md"), text).unwrap();
        let server = server(&root);
        let (failed, checked) = structured(&server, "check", json!({"path": "sub/a.md"}));
        assert!(!failed, "{checked}");
        let findings = checked["findings"].as_array().unwrap();
        let codes: Vec<&str> = findings
            .iter()
            .map(|f| f["code"].as_str().unwrap())
            .collect();
        assert_eq!(
            codes.iter().filter(|code| **code == "W006").count(),
            1,
            "{checked}"
        );
        let missing = findings.iter().find(|f| f["code"] == "W006").unwrap();
        assert_eq!(
            missing["message"],
            format!(
                "the image target top.png is not a file (sub{}top.png)",
                std::path::MAIN_SEPARATOR
            )
        );
        let link = findings.iter().find(|f| f["code"] == "W005").unwrap();
        assert_eq!(link["address"], "sub/a.md#b2");
        assert_eq!(
            link["location"],
            json!({"start_line": 7, "start_col": 5, "end_line": 7, "end_col": 11})
        );
        assert_eq!(link["fix"]["kind"], "edit");
        assert_eq!(link["fix"]["replace"], "#title");
        let float = findings.iter().find(|f| f["code"] == "W010").unwrap();
        assert!(float.get("address").is_none(), "{float}");
        assert_eq!(float["location"]["start_line"], 2);
        assert_eq!(float["fix"]["replace"], "\"1.10\"");
        for finding in findings {
            assert!(
                !finding.as_object().unwrap().values().any(Value::is_null),
                "{finding}"
            );
            if finding["fix"]["kind"] == "edit" {
                assert!(finding.get("location").is_some(), "{finding}");
            }
        }
        let (failed, linted) = structured(&server, "lint", json!({"path": "sub/a.md"}));
        assert!(!failed, "{linted}");
        let w006: Vec<&Value> = linted["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["code"] == "W006")
            .collect();
        assert_eq!(w006.len(), 1, "{linted}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_finding_with_no_location_has_no_edit_fix() {
        let server = McpServer::new(McpConfig::default()).unwrap();
        let mut cx = Context::pure();
        let parsed = parse_bytes(None, b"Text.\n", crate::mcp::Args(None), &mut cx).unwrap();
        let diagnostic = Diagnostic::warning("W005", "no target").with_suggestion("#title");
        let finding: Value =
            serde_json::from_str(&server.finding(&parsed, &diagnostic, cx.source_map())).unwrap();
        assert_eq!(
            finding,
            json!({"code": "W005", "severity": "warning", "message": "no target", "fix": {"text": "Use `#title`."}})
        );
    }

    #[test]
    fn each_block_kind_has_its_name() {
        use weavon::ast::Block;
        use weavon::shared::block_kind_name;
        let blocks = [
            Block::Plain(Vec::new()),
            Block::Para(Vec::new()),
            Block::LineBlock(Vec::new()),
            Block::CodeBlock(Box::default()),
            Block::RawBlock(Box::default()),
            Block::BlockQuote(Vec::new()),
            Block::OrderedList(Box::default()),
            Block::BulletList(Vec::new()),
            Block::DefinitionList(Vec::new()),
            Block::Header(Box::default()),
            Block::HorizontalRule,
            Block::Table(Box::default()),
            Block::Figure(Box::default()),
            Block::Div(Box::default()),
        ];
        let names: Vec<&str> = blocks.iter().map(block_kind_name).collect();
        assert_eq!(
            names,
            [
                "Plain",
                "Para",
                "LineBlock",
                "CodeBlock",
                "RawBlock",
                "BlockQuote",
                "OrderedList",
                "BulletList",
                "DefinitionList",
                "Header",
                "HorizontalRule",
                "Table",
                "Figure",
                "Div"
            ]
        );
        for block in &blocks {
            let debug = format!("{:?}", weavon::ast::source::NodeKind::of_block(block));
            assert_eq!(block_kind_name(block), debug);
        }
    }
}
