use std::path::PathBuf;
use weavon_ast::slicing::SliceExt as _;

use weavon::CancelToken;
use weavon::fmt::{FmtOptions, format_markdown};
use weavon_core::FormatId;

use crate::rpc::{self, Call, METHOD_NOT_FOUND, quote as json_str};

use super::references::{Heading, headings, labels};
use super::{
    CROSSREF_PREFIXES, Fail, Lines, Lsp, diagnostic, key_char, key_of, num_at, path_uri, str_at,
    token, uri_path, x_options,
};

const DIV_CLASSES: &[&str] = &[
    ".callout-note",
    ".callout-tip",
    ".callout-warning",
    ".callout-important",
    ".callout-caution",
    ".include",
];

impl Lsp<'_> {
    pub(super) fn request(&mut self, call: Call<'_>, cancel: &CancelToken) -> Result<String, Fail> {
        if call.method == "initialize" {
            self.utf8 = call
                .params
                .and_then(|p| {
                    p.lookup("capabilities")?
                        .lookup("general")?
                        .lookup("positionEncodings")
                })
                .is_some_and(|list| list.items().any(|e| e.as_str() == Some("utf-8")));
            let mut roots = Vec::new();
            let mut push_root = |path: PathBuf| {
                if let Ok(canon) = std::fs::canonicalize(path)
                    && canon.is_dir()
                {
                    roots.push(canon);
                }
            };
            if let Some(folders) = call.param("workspaceFolders") {
                for folder in folders.items() {
                    if let Some(uri) = folder.lookup("uri").and_then(|u| u.as_str())
                        && let Some(path) = uri_path(uri)
                    {
                        push_root(path);
                    }
                }
            }
            if let Some(uri) = call.param("rootUri").and_then(|u| u.as_str())
                && let Some(path) = uri_path(uri)
            {
                push_root(path);
            }
            if let Some(path) = call.param("rootPath").and_then(|p| p.as_str()) {
                push_root(PathBuf::from(path));
            }
            self.roots = roots;
            let encoding = if self.utf8 { "utf-8" } else { "utf-16" };
            return Ok(format!(
                "{{\"capabilities\":{{\"positionEncoding\":\"{}\",\"textDocumentSync\":{{\"openClose\":true,\"change\":1,\"save\":true}},\"documentSymbolProvider\":true,\"definitionProvider\":true,\"referencesProvider\":true,\"hoverProvider\":true,\"completionProvider\":{{\"triggerCharacters\":[\"@\",\":\",\"_\",\".\"]}},\"documentFormattingProvider\":true,\"codeActionProvider\":{{\"codeActionKinds\":[\"quickfix\"]}}}},\"serverInfo\":{{\"name\":\"weavon\",\"version\":\"{}\"}}}}",
                encoding,
                weavon::WEAVON_VERSION
            ));
        }
        if call.method == "shutdown" {
            self.shutdown = true;
            return Ok("null".to_owned());
        }
        let uri = str_at(call.params, &["textDocument", "uri"]).unwrap_or_default();
        let doc = self.doc(uri).ok_or((
            rpc::INVALID_PARAMS,
            weavon_data::concat2("unknown document ", uri),
        ))?;
        let lines = doc.lines(self.utf8);
        let text = lines.text;
        let at = lines.offset(
            num_at(call.params, &["position", "line"]),
            num_at(call.params, &["position", "character"]),
        );
        let items: Vec<String> = weavon_ast::match_name! { call.method,
            "textDocument/documentSymbol" => {
                // The outline of the reader works for each format; the
                // text scan is for Markdown without spans.
                let heads = if doc.parsed.spans {
                    doc.parsed.outline.clone()
                } else {
                    headings(text)
                };
                return Ok(symbols(&heads, &lines, text.len()));
            },
            "textDocument/completion" => return Ok(self.completion(uri, &lines, at, cancel)),
            "textDocument/definition" => {
                let mut out = Vec::new();
                for (target, (l1, c1, l2, c2)) in self.definition(uri, &lines, at, cancel) {
                    out.push(format!(
                        r#"{{"uri":{},"range":{{"start":{{"line":{l1},"character":{c1}}},"end":{{"line":{l2},"character":{c2}}}}}}}"#,
                        json_str(&target)
                    ));
                }
                out
            },
            "textDocument/references" => {
                let (start, end) = token(text, at);
                let key = key_of(text.at(start..end)).unwrap_or(text.at(start..end));
                let declaration = call
                    .param("context")
                    .and_then(|c| c.lookup("includeDeclaration")?.as_bool())
                    .unwrap_or(false);
                let marks: &[char] = if declaration { &['@', '#'] } else { &['@'] };
                let mut out = Vec::new();
                if !key.is_empty() {
                    for (found, _) in text.match_indices(key) {
                        if cancel.is_cancelled() {
                            break;
                        }
                        let before = text.at(..found).chars().next_back();
                        let after = text.at(found + key.len()..).chars().next();
                        if before.is_some_and(|c| marks.contains(&c))
                            && !after.is_some_and(|c| key_char(c) && !".:,".contains(c))
                        {
                            out.push(format!(
                                "{{\"uri\":{},\"range\":{}}}",
                                json_str(uri),
                                lines.range(found - 1, found + key.len())
                            ));
                        }
                    }
                }
                out
            },
            "textDocument/hover" => {
                let (start, end) = token(text, at);
                return Ok(self.hover(uri, text.at(start..end), cancel).map_or_else(
                    || "null".to_owned(),
                    |value| {
                        format!(
                            "{{\"contents\":{{\"kind\":\"markdown\",\"value\":{}}},\"range\":{}}}",
                            json_str(&value),
                            lines.range(start, end)
                        )
                    },
                ));
            },
            "textDocument/formatting" => {
                let mut cx = self.context(Some(cancel), uri);
                (doc.from.as_deref() == Some(FormatId::Markdown.as_str()))
                    .then(|| format_markdown(text, &FmtOptions::default(), &mut cx).ok())
                    .flatten()
                    .filter(|result| result.changed)
                    .map(|result| lines.edit(0, text.len(), &result.formatted))
                    .into_iter()
                    .collect()
            },
            "textDocument/codeAction" => {
                let range = call.param("range");
                let point = |key| {
                    lines.offset(
                        num_at(range, &[key, "line"]),
                        num_at(range, &[key, "character"]),
                    )
                };
                let (from, to) = (point("start"), point("end"));
                let mut out = Vec::new();
                for d in &doc.diagnostics {
                    let (Some(span), Some(fix)) = (d.primary, d.suggestion.as_deref()) else {
                        continue;
                    };
                    let (start, end) = (span.start as usize, span.end as usize);
                    if start <= to && end >= from {
                        out.push(format!(
                            r#"{{"title":{},"kind":"quickfix","isPreferred":true,"diagnostics":[{}],"edit":{{"changes":{{{}:[{}]}}}}}}"#,
                            json_str(&weavon_data::concat2("Replace with ", fix)),
                            diagnostic(d, &lines),
                            json_str(uri),
                            lines.edit(start, end, fix)
                        ));
                    }
                }
                out
            },
            method => {
                return Err((
                    METHOD_NOT_FOUND,
                    weavon_data::concat2("unknown method ", method),
                ));
            }
        };
        Ok(weavon_data::concat3("[", &(items.join(",")), "]"))
    }

    pub(super) fn definition(
        &self,
        uri: &str,
        lines: &Lines<'_>,
        at: usize,
        cancel: &CancelToken,
    ) -> Vec<(String, (usize, usize, usize, usize))> {
        let text = lines.text;
        let line_start = text.at(..at).rfind('\n').map_or(0, |i| i + 1);
        let line = text.at(line_start..text[at..].find('\n').map_or(text.len(), |i| at + i));
        let include = line
            .trim()
            .strip_prefix("!include ")
            .and_then(|rest| rest.split_whitespace().next())
            .or_else(|| {
                line.trim()
                    .strip_prefix("{{< include ")
                    .and_then(|rest| rest.split_whitespace().next())
            })
            .or_else(|| {
                line.split("file=\"")
                    .nth(1)
                    .and_then(|rest| rest.split('"').next())
            });
        if let Some(path) = include {
            return self
                .jail(uri, path)
                .map(|path| (path_uri(&path), (0, 0, 0, 0)))
                .into_iter()
                .collect();
        }
        let (start, end) = token(text, at);
        let parsed = self.doc(uri).map(|doc| &doc.parsed);
        // A bare identifier of an element is a key too, for example the
        // argument of a LaTeX `\ref`.
        let bare = text.at(start..end);
        let Some(key) = key_of(bare).or_else(|| parsed?.anchor(bare).map(|_| bare)) else {
            return Vec::new();
        };
        if let Some((found, found_end)) = parsed.and_then(|parsed| parsed.anchor(key)) {
            let (l1, c1) = lines.position(found);
            let (l2, c2) = lines.position(found_end);
            return vec![(uri.to_owned(), (l1, c1, l2, c2))];
        }
        if let Some(&(_, found)) = labels(text).iter().find(|(label, _)| *label == key) {
            let (l1, c1) = lines.position(found);
            let (l2, c2) = lines.position(found + key.len());
            return vec![(uri.to_owned(), (l1, c1, l2, c2))];
        }
        for (path, entries) in self.bibliography(uri, Some(cancel)) {
            if let Some(entry) = entries.iter().find(|e| e.key == key) {
                return vec![(path_uri(&path), (entry.line, 0, entry.line, 0))];
            }
        }
        Vec::new()
    }

    fn hover(&self, uri: &str, token: &str, cancel: &CancelToken) -> Option<String> {
        if let Some((name, summary)) =
            x_options().find(|(name, _)| token.trim_start_matches(['+', '-']) == *name)
        {
            return Some(weavon_data::concat4("**", name, "**: ", summary));
        }
        let doc = self.doc(uri)?;
        let key = key_of(token).or_else(|| doc.parsed.anchor(token).map(|_| token))?;
        let text = &doc.text;
        if let Some((found, end)) = doc.parsed.anchor(key) {
            let first = text
                .get(found..end)
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("");
            return Some(weavon_data::concat4("**", key, "**\n\n", first.trim()));
        }
        if let Some(&(_, found)) = labels(text).iter().find(|(label, _)| *label == key) {
            let start = text.at(..found).rfind('\n').map_or(0, |i| i + 1);
            let end = text
                .at(found..)
                .find('\n')
                .map_or(text.len(), |i| found + i);
            return Some(weavon_data::concat4(
                "**",
                key,
                "**\n\n",
                text.at(start..end).trim(),
            ));
        }
        self.bibliography(uri, Some(cancel))
            .into_iter()
            .flat_map(|(_, entries)| entries)
            .find(|e| e.key == key)
            .map(|e| format!("**@{}**: {} ({}). *{}*", e.key, e.author, e.year, e.title))
    }

    fn completion(&self, uri: &str, lines: &Lines<'_>, at: usize, cancel: &CancelToken) -> String {
        let text = lines.text;
        let line_start = text.at(..at).rfind('\n').map_or(0, |i| i + 1);
        let before = text.at(line_start..at);
        let word_start = before
            .char_indices()
            .rev()
            .take_while(|&(_, c)| key_char(c))
            .last()
            .map_or(before.len(), |(i, _)| i);
        let word = before.at(word_start..);
        let mut items: Vec<(String, u8, String)> = Vec::new();
        let mut replace = word.len();
        if let Some(rest) = word.rsplit('@').next().filter(|_| word.contains('@')) {
            replace = rest.len();
            let prefix = CROSSREF_PREFIXES.iter().find(|p| rest.starts_with(**p));
            for (label, _) in labels(text) {
                if label.starts_with(prefix.copied().unwrap_or(""))
                    && (prefix.is_some() || label.contains(':'))
                {
                    items.push((label.to_owned(), 18, "cross-reference".to_owned()));
                }
            }
            if prefix.is_none() {
                for (_, entries) in self.bibliography(uri, Some(cancel)) {
                    for e in entries {
                        let detail =
                            weavon_data::concat5(&(e.author), " (", &(e.year), ") ", &(e.title));
                        items.push((e.key, 18, detail));
                    }
                }
            }
        } else if word.trim_start_matches(['+', '-']).starts_with("x_") {
            replace = word.trim_start_matches(['+', '-']).len();
            items.extend(x_options().map(|(name, s)| (name.to_owned(), 10, s.to_owned())));
        } else if before.trim_start().starts_with(":::") && word.starts_with('.') {
            items.extend(
                DIV_CLASSES
                    .iter()
                    .map(|c| ((*c).to_owned(), 12, "fenced div class".to_owned())),
            );
        }
        let items: Vec<String> = items
            .iter()
            .map(|(label, kind, detail)| {
                format!(
                    r#"{{"label":{},"kind":{kind},"detail":{},"textEdit":{}}}"#,
                    json_str(label),
                    json_str(detail),
                    lines.edit(at - replace, at, label)
                )
            })
            .collect();
        format!("{{\"isIncomplete\":false,\"items\":[{}]}}", items.join(","))
    }
}

/// Returns the heading outline as nested document symbols.
fn symbols(heads: &[Heading], lines: &Lines<'_>, end: usize) -> String {
    let mut items = Vec::new();
    let mut i = 0;
    while let Some(head) = heads.get(i) {
        let next = heads[i + 1..]
            .iter()
            .position(|h| h.level <= head.level)
            .map_or(heads.len(), |n| i + 1 + n);
        let stop = heads.get(next).map_or(end, |h| h.start);
        let name = if head.title.is_empty() {
            "(empty)"
        } else {
            &head.title
        };
        items.push(format!(
            r#"{{"name":{},"kind":15,"detail":"{}","range":{},"selectionRange":{},"children":{}}}"#,
            json_str(name),
            "#".repeat(head.level),
            lines.range(head.start, stop.max(head.end)),
            lines.range(head.start, head.end),
            symbols(&heads[i + 1..next], lines, stop)
        ));
        i = next;
    }
    weavon_data::concat3("[", &(items.join(",")), "]")
}
