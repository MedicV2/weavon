//! The Language Server Protocol 3.17 server (`weavon lsp`) over stdio.
//!
//! A reader thread reads the frames. It handles `$/cancelRequest` at once,
//! so a cancel reaches the [`CancelToken`] of a request that runs. The main
//! thread handles the other messages in order. The queue between the two
//! threads has a limit; when it is full, the reader thread waits. The
//! server keeps open documents in memory and publishes lint and parse
//! diagnostics after each change.
//!
//! The server reads files only in the workspace roots of `initialize`, or
//! without roots, in the folder of the document.

use std::collections::VecDeque;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use weavon_ast::slicing::SliceExt as _;

use weavon::ast::json::JsonValue;
use weavon::ast::source::{ColumnUnit, LineIndex, LspPosition, NodeRef, for_each_node};
use weavon::lint::{LintOptions, lint_document};
use weavon::pipeline::read_bytes;
use weavon::{
    CancelToken, CapabilityPolicy, CompatMode, ConfiguredNativeHost, Context, Diagnostic,
    NetworkPolicy, PolicyHost, Severity, formats,
};

use crate::preview::PreviewHandle;
use crate::rpc::{
    self, Call, FrameReader, Framing, INVALID_REQUEST, REQUEST_CANCELLED, quote as json_str,
};

pub(crate) mod references;
mod requests;

#[cfg(test)]
use references::headings;
use references::{BibEntry, Heading, bib_entries, front_matter_bibliography_names};

/// The largest number of bytes of all bibliography files of a document.
const MAX_BIB_BYTES: usize = 4 << 20;
/// The largest number of queued messages and of their bytes.
const MAX_QUEUED: usize = 64;
const MAX_QUEUED_BYTES: usize = 16 << 20;
const CROSSREF_PREFIXES: &[&str] = &["fig:", "sec:", "tbl:", "eq:", "lst:"];
fn x_options() -> impl Iterator<Item = (&'static str, &'static str)> {
    crate::cold_text::get(crate::cold_text::LSP_X_OPTIONS)
        .lines()
        .filter_map(|line| line.split_once('\t'))
}

fn unit(utf8: bool) -> ColumnUnit {
    if utf8 {
        ColumnUnit::Utf8
    } else {
        ColumnUnit::Utf16
    }
}

/// A document text with its line index, which [`Doc`] builds once for
/// each text. It changes byte offsets to LSP positions and back.
struct Lines<'a> {
    text: &'a str,
    index: &'a LineIndex,
    unit: ColumnUnit,
}

impl Lines<'_> {
    /// Returns the line and the column of a byte offset. The column counts
    /// UTF-16 code units, or bytes with the `utf-8` position encoding.
    fn position(&self, byte: usize) -> (usize, usize) {
        let at = self.index.lsp_position(self.text, byte, self.unit);
        (at.line as usize, at.character as usize)
    }

    /// Returns the byte offset of a line and a column. A column after the
    /// end of a line is the end of the line, before a `\r\n`.
    fn offset(&self, line: usize, column: usize) -> usize {
        let at = LspPosition {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            character: u32::try_from(column).unwrap_or(u32::MAX),
        };
        self.index.lsp_offset(self.text, at, self.unit)
    }

    /// Returns an LSP range.
    fn range(&self, start: usize, end: usize) -> String {
        let ((l1, c1), (l2, c2)) = (self.position(start), self.position(end));
        format!(
            r#"{{"start":{{"line":{l1},"character":{c1}}},"end":{{"line":{l2},"character":{c2}}}}}"#
        )
    }

    /// Returns an LSP text edit.
    fn edit(&self, start: usize, end: usize, new_text: &str) -> String {
        format!(
            "{{\"range\":{},\"newText\":{}}}",
            self.range(start, end),
            json_str(new_text)
        )
    }
}

fn key_char(c: char) -> bool {
    c.is_alphanumeric() || "_:.#@-+/".contains(c)
}

/// Returns the byte range of the citation, label or word at a byte offset.
fn token(text: &str, at: usize) -> (usize, usize) {
    let start = text
        .at(..at)
        .char_indices()
        .rev()
        .take_while(|&(_, c)| key_char(c))
        .last()
        .map_or(at, |(i, _)| i);
    let end = text
        .at(at..)
        .find(|c: char| !key_char(c))
        .map_or(text.len(), |i| at + i);
    let trimmed = text.at(start..end).trim_end_matches(['.', ':', ',', '-']);
    (start, start + trimmed.len())
}

/// Returns the key of a token: `@key`, `-@key` or `#label`.
fn key_of(token: &str) -> Option<&str> {
    let token = token.trim_start_matches(['-', '[']);
    token
        .strip_prefix('@')
        .or_else(|| token.strip_prefix('#'))
        .filter(|k| !k.is_empty())
}

/// Returns the file path of a `file:` URI.
fn uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    let path = if cfg!(windows) {
        let stripped = decoded.strip_prefix("//?/").unwrap_or(&decoded);
        let b = stripped.as_bytes();
        if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
            &stripped[1..]
        } else {
            stripped
        }
    } else {
        &decoded
    };
    Some(PathBuf::from(path))
}

/// Returns the `file:` URI of a path.
fn path_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let normalized = if cfg!(windows) {
        let stripped = raw
            .strip_prefix(r"\\?\UNC\")
            .map(|rest| format!("//{rest}"))
            .or_else(|| {
                raw.strip_prefix(r"\\?\")
                    .filter(|rest| {
                        let b = rest.as_bytes();
                        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
                    })
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| raw.into_owned());
        stripped.replace('\\', "/")
    } else {
        raw.into_owned()
    };
    let mut out = String::from("file://");
    if !normalized.starts_with('/') {
        out.push('/');
    }
    for (idx, byte) in normalized.bytes().enumerate() {
        let is_drive_colon =
            idx == 1 && byte == b':' && normalized.as_bytes().at(0).is_ascii_alphabetic();
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) || is_drive_colon {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

struct Doc {
    text: String,
    /// The line index of `text`.
    lines: LineIndex,
    from: Option<String>,
    diagnostics: Vec<Diagnostic>,
    /// The parse of the last text, with the source spans of its nodes.
    parsed: Parsed,
}

impl Doc {
    fn new(text: &str, from: Option<String>) -> Self {
        Doc {
            text: text.to_owned(),
            lines: LineIndex::new(text),
            from,
            diagnostics: Vec::new(),
            parsed: Parsed::default(),
        }
    }

    fn set_text(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.lines = LineIndex::new(text);
    }

    fn lines(&self, utf8: bool) -> Lines<'_> {
        Lines {
            text: &self.text,
            index: &self.lines,
            unit: unit(utf8),
        }
    }
}

/// The parts of a document that the reader found, with exact source
/// ranges. `spans` is `false` when the reader of the format records no
/// spans; then the requests use the text scans.
#[derive(Debug, Clone, Default)]
struct Parsed {
    spans: bool,
    /// The headings in document order.
    outline: Vec<Heading>,
    /// Each element identifier with the byte range of its element.
    anchors: Vec<(String, usize, usize)>,
}

impl Parsed {
    /// Collects the headings and the identifiers of a document. `shift` is
    /// the number of bytes before the reader input in the document text
    /// (a byte order mark).
    fn new(doc: &weavon::ast::Pandoc, cx: &Context, shift: usize) -> Self {
        let table = cx.span_table();
        let mut parsed = Parsed {
            spans: !table.is_empty(),
            ..Parsed::default()
        };
        if !parsed.spans {
            return parsed;
        }
        for_each_node(&doc.blocks, &mut |path, node| {
            let Some(span) = table
                .entry(path)
                .filter(|entry| entry.kind.matches(node.kind()))
                .map(|entry| entry.span)
            else {
                return true;
            };
            let (start, end) = (span.start as usize + shift, span.end as usize + shift);
            let id = match node {
                NodeRef::Block(weavon::ast::Block::Header(b)) => {
                    let (level, attr, inlines) = &**b;
                    parsed.outline.push(Heading {
                        level: usize::try_from(*level).unwrap_or(1).clamp(1, 6),
                        title: weavon_core::shared::stringify(inlines).trim().to_owned(),
                        start,
                        end,
                    });
                    &attr.id
                }
                NodeRef::Block(weavon::ast::Block::Div(b)) => &b.0.id,
                NodeRef::Block(weavon::ast::Block::Figure(b)) => &b.0.id,
                NodeRef::Block(weavon::ast::Block::Table(t)) => &t.attr.id,
                NodeRef::Block(weavon::ast::Block::CodeBlock(b)) => &b.0.id,
                NodeRef::Inline(weavon::ast::Inline::Span(b)) => &b.0.id,
                NodeRef::Inline(weavon::ast::Inline::Image(b)) => &b.0.id,
                NodeRef::Inline(weavon::ast::Inline::Code(b)) => &b.0.id,
                _ => return true,
            };
            if !id.is_empty() {
                parsed.anchors.push((id.to_string(), start, end));
            }
            true
        });
        parsed
    }

    /// Returns the byte range of the element with an identifier.
    fn anchor(&self, id: &str) -> Option<(usize, usize)> {
        self.anchors
            .iter()
            .find(|(key, _, _)| key == id)
            .map(|(_, start, end)| (*start, *end))
    }
}

/// A message that waits for the main thread, with the ids of its requests.
struct Queued {
    bytes: Vec<u8>,
    ids: Vec<String>,
}

/// The state that the reader thread shares with the main thread.
#[derive(Default)]
struct Shared {
    frames: VecDeque<Queued>,
    /// The number of bytes in `frames`.
    bytes: usize,
    done: bool,
    /// The ids of queued requests with a cancel.
    cancelled: Vec<String>,
    /// The request that runs.
    current: Option<(String, CancelToken)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Returns the id of a `$/cancelRequest`, or else the ids of the requests
/// of a message, as compact JSON.
fn scan(frame: &[u8]) -> (Option<String>, Vec<String>) {
    let Ok(tape) = rpc::parse(frame) else {
        return (None, Vec::new());
    };
    let root = tape.root();
    let id = |value: JsonValue<'_>| {
        value.lookup("method")?;
        value.lookup("id").map(|id| id.to_compact_json())
    };
    if root.lookup("method").and_then(|m| m.as_str()) == Some("$/cancelRequest") {
        let cancel = root.lookup("params").and_then(|p| p.lookup("id"));
        return (cancel.map(|id| id.to_compact_json()), Vec::new());
    }
    let ids = if root.is_array() {
        root.items().filter_map(id).collect()
    } else {
        id(root).into_iter().collect()
    };
    (None, ids)
}

type Fail = (i64, String);

struct Lsp<'p> {
    docs: Vec<(String, Doc)>,
    utf8: bool,
    shutdown: bool,
    preview: Option<&'p PreviewHandle>,
    /// The canonical workspace roots of `initialize`.
    roots: Vec<PathBuf>,
}

/// Serves LSP on a byte stream with `Content-Length` framing until `exit`
/// or the end of the input. Returns the exit code: 0 after `shutdown`,
/// else 1.
///
/// # Errors
///
/// A write error of the output.
pub fn serve_lsp(
    input: Box<dyn Read + Send>,
    out: &mut dyn Write,
    preview: Option<&PreviewHandle>,
) -> io::Result<i32> {
    let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
    let reader_shared = Arc::clone(&shared);
    let _ = crate::spawn_boxed(
        None,
        None,
        Box::new(move || {
            let (state, ready) = &*reader_shared;
            let mut input = BufReader::new(input);
            let mut reader = FrameReader::new(&mut input, Some(Framing::Headers));
            while let Ok(Some(frame)) = reader.read_frame() {
                let (cancel, ids) = scan(&frame);
                let mut state = lock(state);
                match cancel {
                    Some(id) => match &state.current {
                        Some((current, token)) if *current == id => token.cancel(),
                        _ if !state.cancelled.contains(&id)
                            && state.frames.iter().any(|q| q.ids.contains(&id)) =>
                        {
                            state.cancelled.push(id);
                        }
                        _ => {}
                    },
                    None => {
                        while !state.frames.is_empty()
                            && (state.frames.len() >= MAX_QUEUED
                                || state.bytes + frame.len() > MAX_QUEUED_BYTES)
                        {
                            state = ready.wait(state).unwrap_or_else(|e| e.into_inner());
                        }
                        state.bytes += frame.len();
                        state.frames.push_back(Queued { bytes: frame, ids });
                    }
                }
                ready.notify_all();
            }
            lock(state).done = true;
            ready.notify_all();
        }),
    )?;
    let mut lsp = Lsp {
        docs: Vec::new(),
        utf8: false,
        shutdown: false,
        preview,
        roots: Vec::new(),
    };
    let (state, ready) = &*shared;
    loop {
        let (frame, frame_ids) = {
            let mut guard = lock(state);
            while guard.frames.is_empty() && !guard.done {
                guard = ready.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            let Some(queued) = guard.frames.pop_front() else {
                break;
            };
            guard.bytes -= queued.bytes.len();
            ready.notify_all();
            (queued.bytes, queued.ids)
        };
        let mut notices = Vec::new();
        let mut exit = false;
        let reply = rpc::dispatch(&frame, None, rpc::MAX_BATCH_RESPONSE_BYTES, &mut |call| {
            if call.method == "exit" {
                exit = true;
                return None;
            }
            let Some(_) = call.id else {
                lsp.notify(call, &mut notices);
                return None;
            };
            let id = call.id_json();
            let token = CancelToken::new();
            {
                let mut state = lock(state);
                if let Some(at) = state.cancelled.iter().position(|p| *p == id) {
                    state.cancelled.swap_remove(at);
                    return Some(rpc::error(&id, REQUEST_CANCELLED, "cancelled"));
                }
                state.current = Some((id.clone(), token.clone()));
            }
            let result = if lsp.shutdown {
                Err((INVALID_REQUEST, "the server is shut down".to_owned()))
            } else {
                lsp.request(call, &token)
            };
            lock(state).current = None;
            Some(match result {
                _ if token.is_cancelled() => rpc::error(&id, REQUEST_CANCELLED, "cancelled"),
                Ok(result) => rpc::response(&id, &result),
                Err((code, message)) => rpc::error(&id, code, &message),
            })
        });
        if !frame_ids.is_empty() {
            let mut guard = lock(state);
            for id in &frame_ids {
                if !guard.frames.iter().any(|q| q.ids.contains(id)) {
                    guard.cancelled.retain(|c| c != id);
                }
            }
        }
        for message in notices.iter().chain(reply.as_ref()) {
            rpc::write_frame(out, Framing::Headers, message)?;
        }
        if exit {
            break;
        }
    }
    Ok(if lsp.shutdown { 0 } else { 1 })
}

/// Serves LSP on standard input and standard output.
///
/// # Errors
///
/// See [`serve_lsp`].
pub fn run_lsp_stdio(preview: Option<&PreviewHandle>) -> io::Result<i32> {
    serve_lsp(Box::new(io::stdin()), &mut io::stdout().lock(), preview)
}

fn str_at<'t>(value: Option<JsonValue<'t>>, path: &[&str]) -> Option<&'t str> {
    path.iter()
        .try_fold(value?, |v, key| v.lookup(key))?
        .as_str()
}

fn num_at(value: Option<JsonValue<'_>>, path: &[&str]) -> usize {
    path.iter()
        .try_fold(value, |v, key| v?.lookup(key).map(Some))
        .flatten()
        .and_then(|v| v.as_u64())
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}

impl Lsp<'_> {
    fn doc(&self, uri: &str) -> Option<&Doc> {
        self.docs.iter().find(|(u, _)| u == uri).map(|(_, d)| d)
    }

    fn doc_mut(&mut self, uri: &str) -> Option<&mut Doc> {
        self.docs.iter_mut().find(|(u, _)| u == uri).map(|(_, d)| d)
    }

    /// Returns the folders in which the server reads files for a document:
    /// the workspace roots, or else the canonical folder of the document.
    fn roots(&self, uri: &str) -> Vec<PathBuf> {
        if !self.roots.is_empty() {
            return self.roots.clone();
        }
        uri_path(uri)
            .and_then(|path| std::fs::canonicalize(path.parent()?).ok())
            .into_iter()
            .collect()
    }

    /// Returns the canonical path of the regular file `name`, relative to
    /// the folder of the document `uri`, when the file is in a root of
    /// [`Lsp::roots`]. A symbolic link that points out of the roots, `..`
    /// and an absolute path out of the roots give `None`.
    fn jail(&self, uri: &str, name: &str) -> Option<PathBuf> {
        let dir = uri_path(uri)?.parent()?.to_path_buf();
        let path = std::fs::canonicalize(dir.join(name)).ok()?;
        (self.roots(uri).iter().any(|root| path.starts_with(root))
            && std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()))
        .then_some(path)
    }

    /// Returns a context whose host reads files only in [`Lsp::roots`].
    fn context(&self, token: Option<&CancelToken>, uri: &str) -> Context {
        let mut policy = CapabilityPolicy::deny_all();
        policy.sandboxed = false;
        for root in self.roots(uri) {
            policy = policy.allow_read_root(root.to_string_lossy());
        }
        let host = PolicyHost::new(ConfiguredNativeHost::new(NetworkPolicy::Disabled), policy);
        let mut context = Context::new(Box::new(host));
        context.set_compat_mode(CompatMode::Native);
        context.set_cancel_token(token.cloned());
        context.set_deadline(Instant::now().checked_add(Duration::from_secs(10)));
        context
    }

    fn notify(&mut self, call: Call<'_>, notices: &mut Vec<String>) {
        let Some(uri) = str_at(call.params, &["textDocument", "uri"]) else {
            return;
        };
        weavon_ast::match_name! { call.method,
            "textDocument/didOpen" => {
                let text = str_at(call.params, &["textDocument", "text"]).unwrap_or_default();
                let language =
                    str_at(call.params, &["textDocument", "languageId"]).unwrap_or_default();
                let from = match language {
                    "markdown" | "pandoc" | "quarto" | "rmarkdown" => Some("markdown"),
                    _ if formats::reader_with_mode(language, CompatMode::Native).is_some() => {
                        Some(language)
                    }
                    _ if uri.ends_with(".md") => Some("markdown"),
                    _ => None,
                };
                let doc = Doc::new(text, from.map(str::to_owned));
                self.docs.retain(|(u, _)| u != uri);
                self.docs.push((uri.to_owned(), doc));
            },
            "textDocument/didChange" => {
                // Full sync: the last change holds the whole text.
                let text = call
                    .param("contentChanges")
                    .and_then(|changes| changes.items().last())
                    .and_then(|change| change.lookup("text")?.as_str());
                if let (Some(doc), Some(text)) = (self.doc_mut(uri), text) {
                    doc.set_text(text);
                }
            },
            "textDocument/didSave" => {},
            "textDocument/didClose" => {
                self.docs.retain(|(u, _)| u != uri);
                notices.push(rpc::notification(
                    "textDocument/publishDiagnostics",
                    &format!("{{\"uri\":{},\"diagnostics\":[]}}", json_str(uri)),
                ));
                return;
            },
            _ => return,
        }
        notices.push(self.diagnose(uri));
        if let (Some(preview), Some(doc)) = (self.preview, self.doc(uri)) {
            preview.update(
                &uri_path(uri).unwrap_or_default().to_string_lossy(),
                &doc.text,
            );
        }
    }

    /// Reads the bibliography files of the front matter, in the roots, with
    /// at most [`MAX_BIB_BYTES`] bytes in all.
    fn bibliography(
        &self,
        uri: &str,
        cancel: Option<&CancelToken>,
    ) -> Vec<(PathBuf, Vec<BibEntry>)> {
        let text = self.doc(uri).map_or("", |d| d.text.as_str());
        let names = front_matter_bibliography_names(text);
        let mut budget = MAX_BIB_BYTES;
        let mut out = Vec::new();
        for name in names {
            if budget == 0 || cancel.is_some_and(CancelToken::is_cancelled) {
                break;
            }
            let Some(path) = self.jail(uri, &name) else {
                continue;
            };
            let mut bytes = Vec::new();
            let read = std::fs::File::open(&path).and_then(|file| {
                if !file.metadata()?.is_file() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                file.take(budget as u64).read_to_end(&mut bytes)
            });
            if read.is_ok() {
                budget -= bytes.len();
                out.push((path, bib_entries(&String::from_utf8_lossy(&bytes))));
            }
        }
        out
    }

    fn diagnose(&mut self, uri: &str) -> String {
        let bib = self.bibliography(uri, None);
        let mut cx = self.context(None, uri);
        // The reader records the source span of each node, for exact
        // ranges of the diagnostics, the outline and the definitions.
        cx.set_track_source_spans(true);
        let path = uri_path(uri);
        let utf8 = self.utf8;
        let Some(doc) = self.doc_mut(uri) else {
            return String::new();
        };
        doc.parsed = Parsed::default();
        // The reader gets the text without a byte order mark.
        let shift = if doc.text.starts_with('\u{feff}') {
            3
        } else {
            0
        };
        let name = path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        doc.diagnostics = match read_bytes(
            doc.text.as_bytes(),
            &name,
            doc.from.as_deref(),
            false,
            false,
            &mut cx,
        ) {
            Ok(read) => {
                let options = LintOptions {
                    base_dir: path
                        .as_ref()
                        .and_then(|p| p.parent())
                        .map(|p| p.to_string_lossy().into_owned()),
                    check_local_files: path.is_some(),
                    known_citations: (!bib.is_empty()).then(|| {
                        let mut keys = std::collections::BTreeSet::new();
                        for (_, entries) in &bib {
                            for e in entries {
                                keys.insert(e.key.clone());
                            }
                        }
                        keys
                    }),
                    ..LintOptions::default()
                };
                doc.parsed = Parsed::new(&read.document, &cx, shift);
                let source = doc.text.at(shift..);
                let mut all = cx.diagnostics().to_vec();
                all.extend(lint_document(
                    &read.document,
                    Some(source),
                    &options,
                    &mut cx,
                ));
                if shift > 0 {
                    for diagnostic in &mut all {
                        if let Some(span) = diagnostic.primary.as_mut() {
                            span.start += 3;
                            span.end += 3;
                        }
                    }
                }
                all
            }
            Err(error) => {
                let message = error.to_string();
                let mut diag = Diagnostic::error("E_PARSE", message.clone());
                if let Some(span) = parse_error_span(&message, &doc.text, shift) {
                    diag = diag.with_span(span);
                }
                vec![diag]
            }
        };
        let lines = doc.lines(utf8);
        let items: Vec<String> = doc
            .diagnostics
            .iter()
            .map(|d| diagnostic(d, &lines))
            .collect();
        let params = format!(
            "{{\"uri\":{},\"diagnostics\":[{}]}}",
            json_str(uri),
            items.join(",")
        );
        rpc::notification("textDocument/publishDiagnostics", &params)
    }
}

fn parse_error_span(message: &str, text: &str, shift: usize) -> Option<weavon::ByteSpan> {
    let (line, col) = weavon::lint::parse_error_line_col(message)?;
    let target_line = line.saturating_sub(1) as usize;
    let target_col = col.saturating_sub(1) as usize;
    let body = text.get(shift..)?;
    let mut offset = shift;
    for (idx, raw_line) in body.split_inclusive('\n').enumerate() {
        if idx == target_line {
            let line_body = raw_line.trim_end_matches(['\r', '\n']);
            let col_byte = line_body
                .char_indices()
                .nth(target_col)
                .map_or(line_body.len(), |(b, _)| b);
            let start = offset + col_byte;
            let end = line_body
                .at(col_byte..)
                .chars()
                .next()
                .map_or(start, |c| start + c.len_utf8());
            return Some(weavon::ByteSpan::new(
                weavon::FileId(0),
                u32::try_from(start).ok()?,
                u32::try_from(end).ok()?,
            ));
        }
        offset += raw_line.len();
    }
    let eof = u32::try_from(offset).ok()?;
    Some(weavon::ByteSpan::new(weavon::FileId(0), eof, eof))
}

fn diagnostic(d: &Diagnostic, lines: &Lines<'_>) -> String {
    let (start, end) = d
        .primary
        .map_or((0, 0), |s| (s.start as usize, s.end as usize));
    let severity = match d.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
        Severity::Info => 3,
        Severity::Hint => 4,
    };
    format!(
        r#"{{"range":{},"severity":{severity},"code":{},"source":"weavon","message":{}}}"#,
        lines.range(start, end),
        json_str(&d.code),
        json_str(&d.message)
    )
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn finds_headings_outside_code_and_front_matter() {
        let text = "---\ntitle: x\n# no\n---\n# One {#sec:one}\n\n```\n# code\n```\nTwo\n---\n### Three ###\n";
        let found: Vec<(usize, String)> = headings(text)
            .into_iter()
            .map(|h| (h.level, h.title))
            .collect();
        assert_eq!(
            found,
            [(1, "One".into()), (2, "Two".into()), (3, "Three".into())]
        );
    }

    #[test]
    fn converts_positions_in_both_encodings() {
        let text = "a\n😀b\n";
        let doc = Doc::new(text, None);
        let (utf16, utf8) = (doc.lines(false), doc.lines(true));
        assert_eq!(utf16.position(7), (1, 3));
        assert_eq!(utf8.position(7), (1, 5));
        assert_eq!(utf16.offset(1, 2), 6);
        assert_eq!(utf8.offset(1, 4), 6);
        assert_eq!(utf16.offset(9, 0), text.len());
    }

    fn lsp_with(uri: &str, text: &str) -> Lsp<'static> {
        Lsp {
            docs: vec![(uri.to_owned(), Doc::new(text, Some("markdown".into())))],
            utf8: false,
            shutdown: false,
            preview: None,
            roots: Vec::new(),
        }
    }

    #[test]
    fn file_reads_stay_in_the_workspace() {
        let base = std::env::temp_dir().join(format!("weavon-lsp-jail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let docs = base.join("work/docs");
        std::fs::create_dir_all(&docs).unwrap();
        let base = std::fs::canonicalize(&base).unwrap();
        let docs = base.join("work/docs");
        std::fs::write(base.join("secret.bib"), "@book{secret, title={S}}\n").unwrap();
        std::fs::write(base.join("work/shared.bib"), "@book{shared, title={W}}\n").unwrap();
        std::fs::write(docs.join("refs.bib"), "@book{mine, title={M}}\n").unwrap();
        let uri = path_uri(&docs.join("doc.md"));
        let mut lsp = lsp_with(
            &uri,
            "---\nbibliography:\n- refs.bib\n- ../shared.bib\n- ../../secret.bib\n---\n",
        );
        assert!(lsp.jail(&uri, "refs.bib").is_some());
        assert!(lsp.jail(&uri, "../../secret.bib").is_none());
        assert!(
            lsp.jail(&uri, &base.join("secret.bib").to_string_lossy())
                .is_none()
        );
        assert!(
            lsp.jail(&uri, ".").is_none(),
            "a folder is not a regular file"
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("secret.bib"), docs.join("link.bib")).unwrap();
            assert!(lsp.jail(&uri, "link.bib").is_none());
        }
        let keys = |lsp: &Lsp<'_>| -> Vec<String> {
            lsp.bibliography(&uri, None)
                .into_iter()
                .flat_map(|(_, entries)| entries.into_iter().map(|e| e.key))
                .collect()
        };
        assert_eq!(keys(&lsp), ["mine"]);
        // A workspace root above the document permits its files.
        lsp.roots = vec![base.join("work")];
        assert_eq!(keys(&lsp), ["mine", "shared"]);
        let include = Doc::new("!include ../../secret.bib\n", None);
        let definition = lsp.definition(&uri, &include.lines(false), 2, &CancelToken::new());
        assert!(definition.is_empty());
        // A cancelled request reads no file.
        let cancelled = CancelToken::new();
        cancelled.cancel();
        assert!(lsp.bibliography(&uri, Some(&cancelled)).is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn bibliographies_share_one_byte_budget() {
        let dir = std::env::temp_dir().join(format!("weavon-lsp-bib-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let filler = "%".repeat(3 << 20);
        std::fs::write(
            dir.join("a.bib"),
            format!("@book{{a, title={{A}}}}\n{filler}"),
        )
        .unwrap();
        std::fs::write(
            dir.join("b.bib"),
            format!("{filler}\n@book{{b, title={{B}}}}\n"),
        )
        .unwrap();
        let uri = path_uri(&dir.join("doc.md"));
        let lsp = lsp_with(&uri, "---\nbibliography:\n- a.bib\n- b.bib\n---\n");
        let bib = lsp.bibliography(&uri, None);
        let keys: Vec<&str> = bib
            .iter()
            .flat_map(|(_, e)| e.iter().map(|e| e.key.as_str()))
            .collect();
        assert_eq!(keys, ["a"], "the entry after the budget is not read");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scans_cancel_ids_and_request_ids() {
        assert_eq!(
            scan(br#"{"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":"x"}}"#),
            (Some(r#""x""#.to_owned()), Vec::new())
        );
        assert_eq!(
            scan(br#"[{"jsonrpc":"2.0","id":1,"method":"a"},{"jsonrpc":"2.0","method":"n"},{"jsonrpc":"2.0","id":2,"result":0}]"#),
            (None, vec!["1".to_owned()])
        );
    }

    #[test]
    fn a_cancel_for_a_request_that_is_not_queued_is_dropped() {
        let frame = |message: &str| format!("Content-Length: {}\r\n\r\n{message}", message.len());
        let mut input = String::new();
        for id in 0..2000 {
            input.push_str(&frame(&format!(
                r#"{{"jsonrpc":"2.0","method":"$/cancelRequest","params":{{"id":{id}}}}}"#
            )));
        }
        input.push_str(&frame(r#"{"jsonrpc":"2.0","id":5,"method":"shutdown"}"#));
        input.push_str(&frame(r#"{"jsonrpc":"2.0","method":"exit"}"#));
        let mut out = Vec::new();
        let code = serve_lsp(
            Box::new(io::Cursor::new(input.into_bytes())),
            &mut out,
            None,
        )
        .unwrap();
        assert_eq!(code, 0);
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.ends_with(r#"{"jsonrpc":"2.0","id":5,"result":null}"#),
            "{out}"
        );
    }

    #[test]
    fn reads_bib_entries_tokens_and_uris() {
        let bib = "@string{x = \"y\"}\n@article{smith2020,\n  author = {Smith, Ann},\n  title = {A {Big} Study},\n  year = 2020\n}\n";
        let entries = bib_entries(bib);
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].key.as_str(), entries[0].line), ("smith2020", 1));
        assert_eq!(entries[0].title, "A Big Study");
        assert_eq!(entries[0].year, "2020");
        let text = "See [-@smith2020, p. 4] and @fig:cat.";
        let (s, e) = token(text, 12);
        assert_eq!(key_of(&text[s..e]), Some("smith2020"));
        let (s, e) = token(text, 32);
        assert_eq!(key_of(&text[s..e]), Some("fig:cat"));
        let path = uri_path("file:///tmp/a%20b/c.md").unwrap();
        assert_eq!(path, PathBuf::from("/tmp/a b/c.md"));
        assert_eq!(path_uri(&path), "file:///tmp/a%20b/c.md");
    }

    /// Runs the server on messages and returns its output.
    fn session(messages: &[String]) -> String {
        let frame = |message: &str| format!("Content-Length: {}\r\n\r\n{message}", message.len());
        let mut input: String = messages.iter().map(|m| frame(m)).collect();
        input.push_str(&frame(r#"{"jsonrpc":"2.0","id":99,"method":"shutdown"}"#));
        input.push_str(&frame(r#"{"jsonrpc":"2.0","method":"exit"}"#));
        let mut out = Vec::new();
        serve_lsp(
            Box::new(io::Cursor::new(input.into_bytes())),
            &mut out,
            None,
        )
        .unwrap();
        String::from_utf8(out).unwrap()
    }

    fn open(uri: &str, language: &str, text: &str) -> String {
        format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{uri}","languageId":"{language}","version":1,"text":{}}}}}}}"#,
            json_str(text)
        )
    }

    fn request(id: u32, method: &str, uri: &str, line: u32, character: u32) -> String {
        format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":{line},"character":{character}}}}}}}"#
        )
    }

    /// Returns the result of the response with an id.
    fn result(out: &str, id: u32) -> String {
        let marker = format!(r#""id":{id},"result":"#);
        let start = out.find(&marker).map_or(0, |at| at + marker.len());
        let end = out[start..]
            .find("Content-Length")
            .map_or(out.len(), |at| start + at);
        out[start..end].trim_end_matches('}').to_owned()
    }

    #[test]
    fn the_outline_and_definitions_of_latex_come_from_source_spans() {
        let uri = "untitled:doc.tex";
        let text = "\\section{Intro}\\label{sec:a}\n\nText.\n\n\\subsection{Çà}\\label{sec:b}\n\nSee \\ref{sec:b}.\n";
        let out = session(&[
            open(uri, "latex", text),
            request(1, "textDocument/documentSymbol", uri, 0, 0),
            request(2, "textDocument/definition", uri, 6, 12),
        ]);
        let symbols = result(&out, 1);
        assert!(symbols.contains(r#""name":"Intro""#), "{symbols}");
        assert!(symbols.contains(r#""name":"Çà""#), "{symbols}");
        // The heading `\subsection{Çà}\label{sec:b}` is line 4; its
        // selection range ends after the label (28 UTF-16 units).
        assert!(
            symbols.contains(r#""selectionRange":{"start":{"line":4,"character":0},"end":{"line":4,"character":28}}"#),
            "{symbols}"
        );
        let definition = result(&out, 2);
        assert!(
            definition.contains(
                r#""range":{"start":{"line":4,"character":0},"end":{"line":4,"character":28}}"#
            ),
            "{definition}"
        );
    }

    #[test]
    fn the_outline_of_a_latex_document_environment_has_each_section() {
        let uri = "untitled:doc.tex";
        let text =
            "\\documentclass{article}\\begin{document}\\section{One}\\section{Two}\\end{document}";
        let out = session(&[
            open(uri, "latex", text),
            request(1, "textDocument/documentSymbol", uri, 0, 0),
        ]);
        let symbols = result(&out, 1);
        // `\section{One}` is at columns 39 to 52 and `\section{Two}` at 52 to 65.
        for (name, start, end) in [("One", 39, 52), ("Two", 52, 65)] {
            let range = format!(
                r##""name":"{name}","kind":15,"detail":"#","range":{{"start":{{"line":0,"character":{start}}},"end":{{"line":0,"character":"##
            );
            assert!(symbols.contains(&range), "{symbols}");
            let selection = format!(
                r#""selectionRange":{{"start":{{"line":0,"character":{start}}},"end":{{"line":0,"character":{end}}}}}"#
            );
            assert!(symbols.contains(&selection), "{symbols}");
        }
    }

    #[test]
    fn lint_diagnostics_have_the_exact_range_of_their_node() {
        let uri = "untitled:doc.md";
        // The heading text `Three` is also on line 2, so a text search
        // gives the wrong place.
        let text = "# One\n\nThree 😀 words.\n\n### Three\n";
        let out = session(&[open(uri, "markdown", text)]);
        let at = out
            .find(r#""code":"W001""#)
            .unwrap_or_else(|| panic!("{out}"));
        let before = &out[..at];
        let range = &before[before.rfind(r#""range":"#).unwrap_or(0)..];
        assert!(
            range.starts_with(
                r#""range":{"start":{"line":4,"character":0},"end":{"line":4,"character":9}}"#
            ),
            "{out}"
        );
    }

    #[test]
    fn the_quick_fix_of_a_fragment_link_replaces_only_the_destination() {
        let uri = "untitled:doc.md";
        let text = "# Intro\n\nSee [Read](#intrp).\n";
        let action = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"textDocument/codeAction","params":{{"textDocument":{{"uri":"{uri}"}},"range":{{"start":{{"line":2,"character":0}},"end":{{"line":2,"character":19}}}},"context":{{"diagnostics":[]}}}}}}"#
        );
        let out = session(&[open(uri, "markdown", text), action]);
        let fix = result(&out, 1);
        assert!(
            fix.contains(&format!(
                r##""changes":{{"{uri}":[{{"range":{{"start":{{"line":2,"character":11}},"end":{{"line":2,"character":17}}}},"newText":"#intro"}}]}}"##
            )),
            "{fix}"
        );
    }

    #[test]
    fn hover_shows_the_element_of_an_identifier() {
        let uri = "untitled:doc.html";
        let text = "<h1 id=\"top\">Top</h1>\n<p><a href=\"#top\">up</a></p>\n";
        let out = session(&[
            open(uri, "html", text),
            request(1, "textDocument/hover", uri, 1, 14),
        ]);
        let hover = result(&out, 1);
        assert!(
            hover.contains(r#"**top**\n\n<h1 id=\"top\">Top</h1>"#),
            "{hover}"
        );
    }

    #[test]
    fn inline_yaml_bibliography_list_matches_block_list() {
        let dir =
            std::env::temp_dir().join(format!("weavon-lsp-inline-bib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.bib"),
            "@book{alpha, author={Ada}, year={2020}, title={Alpha}}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("b.bib"),
            "\n\n@article{beta, author={Bob}, year={2021}, title={Beta}}\n",
        )
        .unwrap();
        let doc_path = dir.join("doc.md");
        let uri = path_uri(&doc_path);
        let root_uri = path_uri(&dir);
        let init = format!(
            r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"rootUri":"{root_uri}"}}}}"#
        );
        let inline_doc = "---\nbibliography: [a.bib, \"b.bib\"]\n---\n\nSee [@alpha; @beta].\n";
        let block_doc = "---\nbibliography:\n  - a.bib\n  - b.bib\n---\n\nSee [@alpha; @beta].\n";
        let run_case = |text: &str| {
            let line = u32::try_from(text.lines().count() - 1).unwrap();
            let beta_col =
                u32::try_from(text.lines().last().unwrap().find("@beta").unwrap() + 1).unwrap();
            session(&[
                init.clone(),
                open(&uri, "markdown", text),
                request(1, "textDocument/definition", &uri, line, beta_col),
                request(2, "textDocument/hover", &uri, line, beta_col),
            ])
        };
        let inline_out = run_case(inline_doc);
        let block_out = run_case(block_doc);
        assert_eq!(result(&inline_out, 1), result(&block_out, 1));
        let expected_hover =
            r#""contents":{"kind":"markdown","value":"**@beta**: Bob (2021). *Beta*"}"#;
        assert!(
            result(&inline_out, 2).contains(expected_hover),
            "{inline_out}"
        );
        assert!(
            result(&block_out, 2).contains(expected_hover),
            "{block_out}"
        );
        assert!(result(&inline_out, 1).contains("b.bib"), "{inline_out}");
        assert!(
            result(&inline_out, 1).contains(r#""line":2"#),
            "{inline_out}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bib_entries_unfinished_entry_does_not_panic() {
        let entries = bib_entries("@a{\n@b,x");
        assert!(entries.is_empty());
        let valid = bib_entries("@a{\n@article{k,\n  title={Hi}\n}");
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].key, "k");
    }

    #[test]
    fn bib_parse_error_publishes_real_line_and_column() {
        let uri = "file:///tmp/broken.bib";
        let broken = "@article{ok,\n  author = {Ada}\n}\n\n@book{bad,\n  title = {\n";
        let out = session(&[open(uri, "bibtex", broken)]);
        assert!(out.contains(r#""code":"E_PARSE""#), "{out}");
        assert!(
            !out.contains(r#""start":{"line":0,"character":0},"end":{"line":0,"character":0}"#),
            "expected non-zero line/column on .bib parse error: {out}"
        );
    }
}
