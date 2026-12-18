//! The live preview server (`weavon preview`): HTTP, SSE (`/events`), and an
//! RFC 6455 WebSocket (`/ws`) on a loopback address with bidirectional
//! editor <-> preview scroll synchronization powered by [`weavon::SpanTable`].
//!
//! A watcher thread checks the modification time and the size of the input
//! and of its `x_include` files every 100 ms. After a change, the server
//! waits until one more check reads the same files and the same input (five
//! more for an empty input). Then it renders the document again with
//! source-span tracking enabled, annotates rendered HTML blocks with
//! `data-source-line` and `data-source-line-end` attributes, updates
//! `/sourcemap`, and broadcasts a `reload` event to WebSocket and SSE clients.
//!
//! Bidirectional scroll sync endpoints:
//! - `GET /sourcemap`: JSON mapping of rendered blocks to 1-based source line ranges.
//! - `POST /sync` (alias `POST /scroll`): editor -> preview sync (`{"line": N, "file": "..."}`);
//!   broadcasts `scroll` events on SSE `/events` and WebSocket `/ws`.
//! - `POST /cursor` / `GET /cursor`: preview -> editor sync (`{"line": N, "endLine": M, "source": "preview"}`);
//!   stores the latest cursor range and broadcasts `cursor` events on SSE `/events`
//!   and `/cursor/events` (and WebSocket `/ws`).
//!
//! The page at `/` is a frame for the rendered document at `/content`.
//! The HTML frame uses `sandbox="allow-same-origin"` (strictly without
//! `allow-scripts`, `allow-forms`, `allow-popups`, or `allow-top-navigation`)
//! and `/content` sends a strict content security policy (`script-src 'none';
//! object-src 'none'; base-uri 'none'; sandbox allow-same-origin`), so zero
//! JavaScript can execute inside the document while the trusted same-origin
//! preview shell can inspect `[data-source-line]` elements and drive scroll
//! synchronization. Only slides get scripts (for reveal.js), in an opaque origin.

use std::io::{self, Write as _};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use weavon::ast::json::{JsonTape, JsonWriter};
use weavon::pipeline::{PipelineOptions, convert_bytes};
use weavon::{CompatMode, ConfiguredNativeHost, Context, NetworkPolicy, Output};
use weavon_core::FormatId;
use weavon_core::shared::{Quotes, escape_html};

use crate::sse::{self, ServeHandle};
use crate::ws;

mod annotate;
mod connection;

#[cfg(test)]
use annotate::annotate_headings_fallback;
use annotate::annotate_with_source_map;

/// The output of a preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewFormat {
    /// An HTML page that updates its content in place.
    Html,
    /// A reveal.js slide show that reloads.
    Slides,
    /// A PDF from the embedded engine in a viewer frame.
    Pdf,
}

impl PreviewFormat {
    /// Reads `html`, `slides` or `pdf`.
    pub fn parse(name: &str) -> Option<Self> {
        match (FormatId::from_name(name), name) {
            (Some(FormatId::Html), _) => Some(Self::Html),
            (Some(FormatId::Revealjs), _) | (_, "slides") => Some(Self::Slides),
            (Some(FormatId::Pdf), _) => Some(Self::Pdf),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Slides => "slides",
            Self::Pdf => "pdf",
        }
    }
}

/// The settings of a preview.
#[derive(Debug, Clone)]
pub struct PreviewConfig {
    /// The file to watch. `None` waits for [`PreviewHandle::update`].
    pub input: Option<PathBuf>,
    /// The input format. `None` infers from extension or sniffs the content.
    pub from: Option<String>,
    /// The output.
    pub format: PreviewFormat,
    /// The listen address, for example `127.0.0.1:0`.
    pub addr: String,
}

/// One source-mapped rendered block exposed by `GET /sourcemap`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceMapEntry {
    /// Stable block identifier (`id` attribute when present, else `wv-block-N`).
    pub id: String,
    /// Semantic block kind (`heading`, `paragraph`, `list-item`, `blockquote`,
    /// `code-block`, `table`, `figure`, `div`).
    pub kind: &'static str,
    /// HTML element tag name (`h1`..`h6`, `p`, `li`, `blockquote`, `pre`,
    /// `table`, `figure`, `div`).
    pub tag: &'static str,
    /// 1-based starting source line.
    pub start_line: u32,
    /// 1-based ending source line.
    pub end_line: u32,
}

/// Latest cursor position reported by the preview (`POST /cursor`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CursorState {
    line: Option<u32>,
    end_line: Option<u32>,
    source: Option<String>,
    file: String,
    jump: bool,
    seq: u64,
}

/// The server sends a ping after this time without a client frame.
const WS_PING: Duration = Duration::from_secs(30);
/// The server closes a WebSocket after this time without a client frame.
const WS_IDLE: Duration = Duration::from_secs(90);
/// Keepalive comment interval for SSE subscribers.
const SSE_KEEPALIVE: Duration = Duration::from_secs(15);
/// Maximum concurrent SSE subscriber streams so long-lived event streams never
/// starve `/content`, `/sync`, `/cursor`, or `/sourcemap`.
const MAX_SSE_CLIENTS: usize = 16;
/// Maximum concurrent WebSocket subscribers so long-lived sockets cannot exhaust
/// server threads or fan-out work.
const MAX_WS_CLIENTS: usize = 16;
/// Maximum JSON body accepted by `/sync`, `/scroll`, and `/cursor`.
const MAX_SYNC_BODY_BYTES: usize = 64 << 10;
/// Maximum number of JSON values parsed in sync/cursor payloads.
const MAX_SYNC_JSON_VALUES: usize = 1024;
const SETTLE_POLLS: u32 = 1;
/// A writer that truncates a file and then writes it leaves the file empty
/// between the two calls.
const SETTLE_EMPTY_POLLS: u32 = 5;

/// The content security policy of a rendered document.
///
/// Scripts, plugins, forms, and base-URI overrides are strictly forbidden,
/// while `sandbox allow-same-origin` lets the trusted same-origin preview shell
/// read `[data-source-line]` elements and scroll the iframe without ever
/// executing document JavaScript.
const DOCUMENT_CSP: &str = "default-src 'none'; script-src 'none'; object-src 'none'; base-uri 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; sandbox allow-same-origin";
/// The policy of slides: reveal.js runs, but has no network access of its
/// own and no origin.
const SLIDES_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' https://unpkg.com; style-src 'unsafe-inline' https://unpkg.com; img-src data:; font-src data: https://unpkg.com; connect-src 'none'; sandbox allow-scripts";

#[derive(Default)]
struct Page {
    body: String,
    pdf: Vec<u8>,
    deps: Vec<PathBuf>,
    source_name: String,
    source_map: Vec<SourceMapEntry>,
}

/// A WebSocket client. The lock keeps the frames of two writers apart.
struct Client {
    stream: TcpStream,
    write: Mutex<()>,
}

impl Client {
    fn send(&self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let _guard = lock(&self.write);
        ws::write_frame(&mut &self.stream, opcode, payload)
    }
}

/// Filter selecting which SSE events a subscriber receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SseChannel {
    All,
    CursorOnly,
}

/// An SSE client stream (`/events` or `/cursor/events`).
struct SseClient {
    stream: TcpStream,
    write: Mutex<()>,
    channel: SseChannel,
}

impl SseClient {
    fn send_raw(&self, bytes: &[u8]) -> io::Result<()> {
        let _guard = lock(&self.write);
        let mut s = &self.stream;
        s.write_all(bytes)?;
        s.flush()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

struct State {
    config: PreviewConfig,
    page: Mutex<Page>,
    clients: Mutex<Vec<(u64, Arc<Client>)>>,
    sse_clients: Mutex<Vec<(u64, Arc<SseClient>)>>,
    cursor: Mutex<CursorState>,
    next_client: AtomicU64,
    version: AtomicU64,
    stop: Arc<AtomicBool>,
}

/// A running preview server. Drop or [`PreviewHandle::shutdown`] stops it.
pub struct PreviewHandle {
    serve: Option<ServeHandle>,
    state: Arc<State>,
    watcher: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for PreviewHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PreviewHandle({})", self.local_addr())
    }
}

/// Starts a preview server and renders the input one time.
///
/// # Errors
///
/// The bind error of the address.
pub fn start_preview(config: PreviewConfig) -> io::Result<PreviewHandle> {
    let listener = TcpListener::bind(&config.addr)?;
    let stop = Arc::new(AtomicBool::new(false));
    let state = Arc::new(State {
        config,
        page: Mutex::new(Page::default()),
        clients: Mutex::new(Vec::new()),
        sse_clients: Mutex::new(Vec::new()),
        cursor: Mutex::new(CursorState::default()),
        next_client: AtomicU64::new(0),
        version: AtomicU64::new(0),
        stop: Arc::clone(&stop),
    });
    let watch = state
        .config
        .input
        .clone()
        .map(|input| Watch::start(&state, input));
    let handler_state = Arc::clone(&state);
    let serve = sse::serve(
        listener,
        stop,
        Arc::new(move |stream| handler_state.connection(stream)),
    )?;
    let watcher = watch
        .map(|mut watch| {
            let state = Arc::clone(&state);
            crate::spawn_boxed(
                None,
                None,
                Box::new(move || {
                    while !state.stop.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(100));
                        watch.poll(&state);
                    }
                }),
            )
        })
        .transpose()?;
    Ok(PreviewHandle {
        serve: Some(serve),
        state,
        watcher,
    })
}

impl PreviewHandle {
    /// Returns the address on which the server listens.
    pub fn local_addr(&self) -> SocketAddr {
        self.serve.as_ref().map_or_else(
            || SocketAddr::from(([127, 0, 0, 1], 0)),
            ServeHandle::local_addr,
        )
    }

    /// Returns the page URL.
    pub fn url(&self) -> String {
        format!("http://{}/", self.local_addr())
    }

    /// Returns the number of renders after the first one.
    pub fn version(&self) -> u64 {
        self.state.version.load(Ordering::Acquire)
    }

    /// Renders `text` and sends a reload to the clients, for an editor that
    /// pushes its buffer. `name` is the file path for relative includes.
    pub fn update(&self, name: &str, text: &str) {
        let page = self.state.render(name, text.as_bytes());
        self.state.set_page(page);
        self.state.reload();
    }

    /// Stops the server and waits for its threads.
    pub fn shutdown(self) {}

    /// Waits until the server stops.
    pub fn wait(mut self) {
        if let Some(serve) = self.serve.take() {
            serve.wait();
        }
    }
}

impl Drop for PreviewHandle {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        let clients = std::mem::take(&mut *lock(&self.state.clients));
        for (_, client) in clients {
            let _ = client.stream.shutdown(Shutdown::Both);
        }
        let sse_clients = std::mem::take(&mut *lock(&self.state.sse_clients));
        for (_, client) in sse_clients {
            let _ = client.stream.shutdown(Shutdown::Both);
        }
        drop(self.serve.take());
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

type Stamp = Option<(SystemTime, u64)>;

#[derive(Default, PartialEq)]
struct Stamps {
    input: Stamp,
    deps: Vec<Stamp>,
}

fn stamp(path: &PathBuf) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn stamps(input: Stamp, state: &State) -> Stamps {
    let deps = lock(&state.page).deps.iter().map(stamp).collect();
    Stamps { input, deps }
}

fn contents(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| error.to_string())
}

struct Watch {
    input: PathBuf,
    shown: Stamps,
    seen: Stamps,
    seen_contents: Result<Vec<u8>, String>,
    quiet_polls: u32,
}

impl Watch {
    fn start(state: &State, input: PathBuf) -> Self {
        let mut watch = Watch {
            shown: Stamps::default(),
            seen: stamps(stamp(&input), state),
            seen_contents: contents(&input),
            input,
            quiet_polls: 0,
        };
        watch.show(state);
        watch
    }

    fn poll(&mut self, state: &State) {
        let now = stamps(stamp(&self.input), state);
        if now == self.seen && now == self.shown {
            return;
        }
        let read = contents(&self.input);
        if now != self.seen || read != self.seen_contents {
            (self.seen, self.seen_contents, self.quiet_polls) = (now, read, 0);
            return;
        }
        self.quiet_polls += 1;
        let settle = match &self.seen_contents {
            Ok(bytes) if bytes.is_empty() => SETTLE_EMPTY_POLLS,
            _ => SETTLE_POLLS,
        };
        if self.quiet_polls >= settle {
            self.show(state);
            state.reload();
        }
    }

    fn show(&mut self, state: &State) {
        let page = match &self.seen_contents {
            Ok(bytes) => state.render(&self.input.to_string_lossy(), bytes),
            Err(error) => error_page(&format!("{}: {error}", self.input.display())),
        };
        state.set_page(page);
        self.shown = stamps(self.seen.input, state);
    }
}

fn infer_from_extension(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    weavon_ast::match_name! { ext.as_str(),
        "md" | "markdown" | "mdown" | "mdwn" | "mkd" | "mkdn" => Some("markdown"),
        "tex" | "latex" | "ltx" => Some("latex"),
        "html" | "htm" | "xhtml" => Some("html"),
        "typ" => Some("typst"),
        "rst" => Some("rst"),
        "org" => Some("org"),
        "adoc" | "asciidoc" => Some("asciidoc"),
        "dj" => Some("djot"),
        _ => None,
    }
}

impl State {
    /// Keeps the files to watch of the last good render when a render fails.
    fn set_page(&self, mut page: Page) {
        let mut current = lock(&self.page);
        if page.pdf.is_empty() && page.deps.is_empty() {
            page.deps = std::mem::take(&mut current.deps);
        }
        *current = page;
    }

    fn render(&self, name: &str, bytes: &[u8]) -> Page {
        let mut cx = Context::new(Box::new(ConfiguredNativeHost::new(NetworkPolicy::Disabled)));
        cx.set_compat_mode(CompatMode::Native);
        cx.set_track_source_spans(true);
        cx.set_deadline(Instant::now().checked_add(Duration::from_secs(20)));
        let slides = self.config.format == PreviewFormat::Slides;
        let mut options =
            PipelineOptions::new(CompatMode::Native, if slides { "revealjs" } else { "html" });
        options.from = self
            .config
            .from
            .clone()
            .or_else(|| infer_from_extension(name).map(str::to_owned));
        options.include_root = self
            .config
            .input
            .as_deref()
            .or_else(|| (!name.is_empty()).then_some(std::path::Path::new(name)))
            .map(|path| {
                let parent = match path.parent() {
                    Some(p) if !p.as_os_str().is_empty() => p,
                    _ => std::path::Path::new("."),
                };
                std::fs::canonicalize(parent)
                    .unwrap_or_else(|_| parent.to_path_buf())
                    .to_string_lossy()
                    .into_owned()
            });
        let deps = |files: Vec<String>| files.into_iter().map(PathBuf::from).collect();
        let result = match self.config.format {
            PreviewFormat::Pdf => {
                crate::mcp::pdf(bytes, name, &options, &mut cx).map(|(pdf, files)| Page {
                    pdf,
                    deps: deps(files),
                    body: String::new(),
                    source_name: name.to_owned(),
                    source_map: Vec::new(),
                })
            }
            _ => {
                if slides
                    && let Err(error) =
                        crate::mcp::standalone(&mut options.writer_options, "revealjs", &mut cx)
                {
                    return error_page(&error.to_string());
                }
                convert_bytes(bytes, Some(name), &options, &mut cx).map(|result| {
                    let html = match result.output {
                        Output::Text(text) => text.into_string(),
                        Output::Binary(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    };
                    // Match `pipeline::decode` by stripping any UTF-8 BOM before indexing lines.
                    let stripped = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
                    let source = String::from_utf8_lossy(stripped);
                    let mut spans = cx.span_table().clone();
                    spans.retain_valid(&result.document.blocks);
                    let (body, source_map) =
                        annotate_with_source_map(&html, &result.document, &spans, &source);
                    Page {
                        body,
                        deps: deps(result.included_files),
                        pdf: Vec::new(),
                        source_name: name.to_owned(),
                        source_map,
                    }
                })
            }
        };
        result.unwrap_or_else(|error| error_page(&error.to_string()))
    }

    fn reload(&self) {
        let version = self.version.fetch_add(1, Ordering::AcqRel) + 1;
        let message = format!(
            "{{\"type\":\"reload\",\"format\":\"{}\",\"version\":{}}}",
            self.config.format.name(),
            version
        );
        self.broadcast(None, message.as_bytes());
        self.broadcast_sse("reload", &message, SseChannel::All);
    }

    /// Sends a text message to each WebSocket client but `except`, and drops
    /// the clients that fail. The writes happen outside the lock of the list.
    fn broadcast(&self, except: Option<u64>, message: &[u8]) {
        let targets: Vec<(u64, Arc<Client>)> = lock(&self.clients)
            .iter()
            .filter(|(id, _)| Some(*id) != except)
            .map(|(id, client)| (*id, Arc::clone(client)))
            .collect();
        let failed: Vec<u64> = targets
            .into_iter()
            .filter(|(_, client)| client.send(ws::TEXT, message).is_err())
            .map(|(id, client)| {
                let _ = client.stream.shutdown(Shutdown::Both);
                id
            })
            .collect();
        if !failed.is_empty() {
            lock(&self.clients).retain(|(id, _)| !failed.contains(id));
        }
    }

    /// Broadcasts one SSE event to matching subscribers, dropping closed streams.
    fn broadcast_sse(&self, event_name: &str, data: &str, channel: SseChannel) {
        let formatted = sse::event(Some(event_name), None, data);
        let targets: Vec<(u64, Arc<SseClient>)> = lock(&self.sse_clients)
            .iter()
            .filter(|(_, client)| {
                channel == SseChannel::CursorOnly || client.channel == SseChannel::All
            })
            .map(|(id, client)| (*id, Arc::clone(client)))
            .collect();
        let failed: Vec<u64> = targets
            .into_iter()
            .filter(|(_, client)| client.send_raw(formatted.as_bytes()).is_err())
            .map(|(id, client)| {
                let _ = client.stream.shutdown(Shutdown::Both);
                id
            })
            .collect();
        if !failed.is_empty() {
            lock(&self.sse_clients).retain(|(id, _)| !failed.contains(id));
        }
    }

    fn sourcemap_json(&self) -> String {
        let page = lock(&self.page);
        let version = self.version.load(Ordering::Acquire);
        let mut writer = JsonWriter::new();
        writer.object(|w| {
            w.field_str("file", &page.source_name)
                .field_u64("version", version)
                .field("blocks", |w| {
                    w.array(|w| {
                        for entry in &page.source_map {
                            w.item(|w| {
                                w.object(|w| {
                                    w.field_str("id", &entry.id)
                                        .field_str("kind", entry.kind)
                                        .field_str("tag", entry.tag)
                                        .field_u64("startLine", u64::from(entry.start_line))
                                        .field_u64("endLine", u64::from(entry.end_line));
                                });
                            });
                        }
                    });
                });
        });
        writer.into_string()
    }

    fn cursor_json(&self) -> String {
        let cursor = lock(&self.cursor);
        let default_file = if cursor.file.is_empty() {
            lock(&self.page).source_name.clone()
        } else {
            cursor.file.clone()
        };
        let mut writer = JsonWriter::new();
        writer.object(|w| {
            match cursor.line {
                Some(line) => {
                    w.field_u64("line", u64::from(line));
                }
                None => {
                    w.field_null("line");
                }
            }
            match cursor.end_line {
                Some(end_line) => {
                    w.field_u64("endLine", u64::from(end_line));
                }
                None => {
                    w.field_null("endLine");
                }
            }
            match &cursor.source {
                Some(source) => {
                    w.field_str("source", source);
                }
                None => {
                    w.field_null("source");
                }
            }
            w.field_str("file", &default_file)
                .field_bool("jump", cursor.jump)
                .field_u64("seq", cursor.seq);
        });
        writer.into_string()
    }

    fn handle_sync_post(&self, body: &[u8]) -> Result<String, String> {
        let tape = JsonTape::parse_with_max_values(body, MAX_SYNC_JSON_VALUES)
            .map_err(|err| weavon_ast::join_text!("malformed JSON: ", err))?;
        let root = tape.root();
        if !root.is_object() {
            return Err("expected a JSON object".to_owned());
        }
        let line = parse_positive_line(root.lookup("line"))
            .ok_or_else(|| "field 'line' must be a positive integer".to_owned())?;
        let end_line = match root.lookup("endLine") {
            Some(val) if !val.is_null() => {
                let parsed = parse_positive_line(Some(val))
                    .ok_or_else(|| "field 'endLine' must be a positive integer".to_owned())?;
                if parsed < line {
                    return Err("field 'endLine' must be >= 'line'".to_owned());
                }
                parsed
            }
            _ => line,
        };
        let file = match root.lookup("file") {
            Some(val) if !val.is_null() => val
                .as_str()
                .ok_or_else(|| "field 'file' must be a string".to_owned())?
                .to_owned(),
            _ => lock(&self.page).source_name.clone(),
        };

        let mut payload = JsonWriter::new();
        payload.object(|w| {
            w.field_str("type", "scroll")
                .field_u64("line", u64::from(line))
                .field_u64("endLine", u64::from(end_line))
                .field_str("file", &file);
        });
        let event_json = payload.into_string();
        self.broadcast(None, event_json.as_bytes());
        self.broadcast_sse("scroll", &event_json, SseChannel::All);

        let mut reply = JsonWriter::new();
        reply.object(|w| {
            w.field_bool("ok", true)
                .field_u64("line", u64::from(line))
                .field_u64("endLine", u64::from(end_line))
                .field_str("file", &file);
        });
        Ok(reply.into_string())
    }

    fn handle_cursor_post(&self, body: &[u8]) -> Result<String, String> {
        let tape = JsonTape::parse_with_max_values(body, MAX_SYNC_JSON_VALUES)
            .map_err(|err| weavon_ast::join_text!("malformed JSON: ", err))?;
        let root = tape.root();
        if !root.is_object() {
            return Err("expected a JSON object".to_owned());
        }
        let line = parse_positive_line(root.lookup("line"))
            .ok_or_else(|| "field 'line' must be a positive integer".to_owned())?;
        let end_line = match root.lookup("endLine") {
            Some(val) if !val.is_null() => {
                let parsed = parse_positive_line(Some(val))
                    .ok_or_else(|| "field 'endLine' must be a positive integer".to_owned())?;
                if parsed < line {
                    return Err("field 'endLine' must be >= 'line'".to_owned());
                }
                parsed
            }
            _ => line,
        };
        let source = match root.lookup("source") {
            Some(val) if !val.is_null() => val
                .as_str()
                .ok_or_else(|| "field 'source' must be a string".to_owned())?
                .to_owned(),
            _ => "preview".to_owned(),
        };
        let file = match root.lookup("file") {
            Some(val) if !val.is_null() => val
                .as_str()
                .ok_or_else(|| "field 'file' must be a string".to_owned())?
                .to_owned(),
            _ => lock(&self.page).source_name.clone(),
        };
        let jump = match root.lookup("jump") {
            Some(val) if !val.is_null() => val
                .as_bool()
                .ok_or_else(|| "field 'jump' must be a boolean".to_owned())?,
            _ => false,
        };

        let seq = {
            let mut cursor = lock(&self.cursor);
            cursor.seq = cursor.seq.saturating_add(1);
            cursor.line = Some(line);
            cursor.end_line = Some(end_line);
            cursor.source = Some(source.clone());
            cursor.file = file.clone();
            cursor.jump = jump;
            cursor.seq
        };

        let mut payload = JsonWriter::new();
        payload.object(|w| {
            w.field_str("type", "cursor")
                .field_u64("line", u64::from(line))
                .field_u64("endLine", u64::from(end_line))
                .field_str("source", &source)
                .field_str("file", &file)
                .field_bool("jump", jump)
                .field_u64("seq", seq);
        });
        let event_json = payload.into_string();
        self.broadcast(None, event_json.as_bytes());
        self.broadcast_sse("cursor", &event_json, SseChannel::CursorOnly);

        let mut reply = JsonWriter::new();
        reply.object(|w| {
            w.field_bool("ok", true)
                .field_u64("line", u64::from(line))
                .field_u64("endLine", u64::from(end_line))
                .field_str("source", &source)
                .field_str("file", &file)
                .field_bool("jump", jump)
                .field_u64("seq", seq);
        });
        Ok(reply.into_string())
    }
}

fn parse_positive_line(value: Option<weavon::ast::json::JsonValue<'_>>) -> Option<u32> {
    let raw = value?.as_number_str()?;
    // Reject floats, negative numbers, and zero.
    if raw.contains(['.', 'e', 'E', '-', '+']) {
        return None;
    }
    let n: u32 = raw.parse().ok()?;
    (n >= 1).then_some(n)
}

fn json_error(message: &str) -> String {
    let mut writer = JsonWriter::new();
    writer.object(|w| {
        w.field_str("error", message);
    });
    writer.into_string()
}

fn error_page(message: &str) -> Page {
    Page {
        body: weavon_ast::join_text!(
            "<pre class=\"wv-error\">",
            escape_html(message, Quotes::None),
            "</pre>"
        ),
        ..Page::default()
    }
}

/// Returns the page for a format: a subtle sync toolbar, a sandboxed frame for
/// the document, and the client script for live reload and bidirectional scroll
/// synchronization. The HTML frame uses `sandbox="allow-same-origin"` without
/// scripts so the trusted shell can inspect `[data-source-line]` elements while
/// the document itself can execute zero JavaScript; the slide frame permits
/// scripts in an opaque origin only.
fn shell(format: PreviewFormat) -> String {
    let frame = match format {
        PreviewFormat::Pdf => r#"<iframe id="preview-frame" src="/document.pdf"></iframe>"#,
        PreviewFormat::Slides => {
            r#"<iframe id="preview-frame" sandbox="allow-scripts" src="/content"></iframe>"#
        }
        PreviewFormat::Html => {
            r#"<iframe id="preview-frame" sandbox="allow-same-origin" src="/content"></iframe>"#
        }
    };
    let toolbar = if format == PreviewFormat::Html {
        r#"<div id="wv-toolbar" role="toolbar" aria-label="Preview sync"><button id="wv-sync-toggle" type="button" aria-pressed="true">Sync: ON</button><span id="wv-line-status">Line 1</span></div>"#
    } else {
        ""
    };
    let frame_height = if format == PreviewFormat::Html {
        "calc(100vh - 28px)"
    } else {
        "100vh"
    };
    crate::cold_text::get(crate::cold_text::PREVIEW_PAGE)
        .replace("__HEIGHT__", frame_height)
        .replace("__TOOLBAR__", toolbar)
        .replace("__FRAME__", frame)
        .replace("__FMT__", format.name())
        .replace(
            "__SCRIPT__",
            crate::cold_text::get(crate::cold_text::PREVIEW_SCRIPT),
        )
}

#[cfg(test)]
mod tests {

    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn annotates_headings_with_source_lines() {
        let (html, entries) = annotate_headings_fallback(
            "<h1 id=\"a\">A</h1>\n<p>x</p>\n<h2>B</h2><hr>",
            "# A\n\nx\n\nB\n-\n",
        );
        assert_eq!(
            html,
            "<h1 data-source-line=\"1\" data-source-line-end=\"1\" data-wv-line=\"1\" id=\"a\">A</h1>\n<p>x</p>\n<h2 data-source-line=\"5\" data-source-line-end=\"5\" data-wv-line=\"5\">B</h2><hr>"
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].start_line, 1);
        assert_eq!(entries[1].start_line, 5);
    }

    fn request_raw(addr: SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn post_json(addr: SocketAddr, path: &str, body: &str) -> String {
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        request_raw(addr, &req)
    }

    fn response_body(raw: &str) -> &str {
        raw.split_once("\r\n\r\n").map_or("", |(_, b)| b)
    }

    fn masked(opcode: u8, fin: bool, payload: &[u8]) -> Vec<u8> {
        let mask = [9, 8, 7, 6];
        let mut frame = vec![(u8::from(fin) << 7) | opcode, 0x80 | payload.len() as u8];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        frame
    }

    fn preview_with_from(from: Option<&str>, format: PreviewFormat) -> PreviewHandle {
        start_preview(PreviewConfig {
            input: None,
            from: from.map(str::to_owned),
            format,
            addr: "127.0.0.1:0".into(),
        })
        .unwrap()
    }

    fn preview(format: PreviewFormat) -> PreviewHandle {
        preview_with_from(Some("markdown"), format)
    }

    #[test]
    fn serves_pages_and_refuses_foreign_hosts() {
        let handle = preview(PreviewFormat::Html);
        handle.update(
            "",
            "# Hello\n\n<script>alert(1)</script><img src=x onerror=alert(2)>\n",
        );
        assert_eq!(handle.version(), 1);
        let addr = handle.local_addr();
        let page = request_raw(addr, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        // The page holds a same-origin no-script sandbox frame, never the document itself.
        assert!(
            page.contains(
                r#"<iframe id="preview-frame" sandbox="allow-same-origin" src="/content">"#
            ),
            "{page}"
        );
        for forbidden in [
            "allow-scripts",
            "allow-forms",
            "allow-popups",
            "allow-top-navigation",
        ] {
            assert!(
                !page.contains(forbidden),
                "HTML shell must not contain {forbidden}: {page}"
            );
        }
        assert!(!page.contains("Hello") && !page.contains("innerHTML"));
        // Client JS has echo-suppression guard, IntersectionObserver, proportional
        // interpolation, Alt/Cmd+Click jump, and toolbar sync toggle.
        assert!(page.contains("suppressUntil"), "{page}");
        assert!(page.contains("IntersectionObserver"), "{page}");
        assert!(page.contains("wv-sync-toggle"), "{page}");
        assert!(
            page.contains("altKey") && page.contains("metaKey"),
            "{page}"
        );
        assert!(page.contains("EventSource('/events')"), "{page}");

        let content = request_raw(addr, "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(
            content.contains("data-wv-line=\"1\"")
                && content.contains("data-source-line=\"1\"")
                && content.contains("data-source-line-end=\"1\"")
                && content.contains("Hello"),
            "{content}"
        );
        assert!(
            content.contains(&format!("Content-Security-Policy: {DOCUMENT_CSP}\r\n")),
            "{content}"
        );
        assert!(
            DOCUMENT_CSP.starts_with("default-src 'none';")
                && DOCUMENT_CSP.contains("script-src 'none'")
                && DOCUMENT_CSP.contains("object-src 'none'")
                && DOCUMENT_CSP.contains("base-uri 'none'")
                && DOCUMENT_CSP.contains("sandbox allow-same-origin")
                && !DOCUMENT_CSP.contains("allow-scripts"),
            "{DOCUMENT_CSP}"
        );
        assert!(
            request_raw(addr, "GET / HTTP/1.1\r\nHost: evil.example\r\n\r\n")
                .starts_with("HTTP/1.1 403")
        );
        let twice = "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1\r\nOrigin: http://127.0.0.1\r\n\r\n";
        assert!(request_raw(addr, twice).starts_with("HTTP/1.1 403"));
        handle.shutdown();
    }

    #[test]
    fn annotates_blocks_across_markdown_latex_html_and_typst_without_affecting_normal_html() {
        let md = "# Title\n\nFirst para\nsecond line.\n\n- item one\n- item two\n\n> quoted line\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n![cap](img.png)\n\n::: note\nInside div.\n:::\n";
        let handle = preview_with_from(Some("markdown"), PreviewFormat::Html);
        handle.update("doc.md", md);
        let addr = handle.local_addr();
        let content = request_raw(addr, "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        let body = response_body(&content);
        assert!(
            body.contains(r#"<h1 data-source-line="1" data-source-line-end="1""#),
            "{body}"
        );
        assert!(
            body.contains(r#"<p data-source-line="3" data-source-line-end="4">"#),
            "{body}"
        );
        assert!(
            body.contains(r#"<li data-source-line="6" data-source-line-end="6">"#),
            "{body}"
        );
        assert!(
            body.contains(r#"<li data-source-line="7" data-source-line-end="7">"#),
            "{body}"
        );
        assert!(
            body.contains(r#"<blockquote data-source-line="9" data-source-line-end="9">"#),
            "{body}"
        );
        assert!(
            body.contains(r#"<pre data-source-line="11" data-source-line-end="13""#),
            "{body}"
        );
        assert!(
            body.contains(r#"<table data-source-line="15" data-source-line-end="17""#),
            "{body}"
        );
        assert!(
            body.contains(r#"<figure data-source-line="19" data-source-line-end="19""#),
            "{body}"
        );
        assert!(
            body.contains(r#"<div data-source-line="21" data-source-line-end="23""#),
            "{body}"
        );

        let sm_raw = request_raw(addr, "GET /sourcemap HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(sm_raw.starts_with("HTTP/1.1 200"), "{sm_raw}");
        let sm: serde_json::Value = serde_json::from_str(response_body(&sm_raw)).unwrap();
        assert_eq!(sm["file"], "doc.md");
        assert!(sm["blocks"].as_array().unwrap().len() >= 9);
        handle.shutdown();

        // Normal `weavon -t html` conversion has ZERO `data-source-line` attributes!
        let mut normal_cx = Context::pure();
        normal_cx.set_compat_mode(CompatMode::Native);
        let mut opts = PipelineOptions::new(CompatMode::Native, "html");
        opts.from = Some("markdown".into());
        let normal = convert_bytes(md.as_bytes(), Some("doc.md"), &opts, &mut normal_cx).unwrap();
        let normal_html = String::from_utf8(normal.output.into_bytes()).unwrap();
        assert!(!normal_html.contains("data-source-line"), "{normal_html}");

        // LaTeX input
        let tex = "\\section{Intro}\n\nParagraph text.\n\n\\begin{quote}\nQuoted.\n\\end{quote}\n\n\\begin{verbatim}\nfn x() {}\n\\end{verbatim}\n";
        let tex_h = preview_with_from(Some("latex"), PreviewFormat::Html);
        tex_h.update("doc.tex", tex);
        let tex_body = request_raw(
            tex_h.local_addr(),
            "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert!(
            tex_body.contains(r#"<h1 data-source-line="1" data-source-line-end="1""#),
            "{tex_body}"
        );
        assert!(
            tex_body.contains(r#"<p data-source-line="3" data-source-line-end="3">"#),
            "{tex_body}"
        );
        assert!(
            tex_body.contains(r#"<blockquote data-source-line="5" data-source-line-end="7">"#),
            "{tex_body}"
        );
        assert!(
            tex_body.contains(r#"<pre data-source-line="9" data-source-line-end="11""#),
            "{tex_body}"
        );
        tex_h.shutdown();

        // HTML input
        let html_src = "<h1>Head</h1>\n<p>Body para.</p>\n<ul>\n<li>Item A</li>\n</ul>\n<blockquote><p>Q</p></blockquote>\n";
        let html_h = preview_with_from(Some("html"), PreviewFormat::Html);
        html_h.update("doc.html", html_src);
        let html_body = request_raw(
            html_h.local_addr(),
            "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert!(
            html_body.contains(r#"<h1 data-source-line="1" data-source-line-end="1""#),
            "{html_body}"
        );
        assert!(
            html_body.contains(r#"<p data-source-line="2" data-source-line-end="2">"#),
            "{html_body}"
        );
        assert!(
            html_body.contains(r#"<li data-source-line="4" data-source-line-end="4">"#),
            "{html_body}"
        );
        assert!(
            html_body.contains(r#"<blockquote data-source-line="6" data-source-line-end="6">"#),
            "{html_body}"
        );
        html_h.shutdown();

        // Typst input
        let typ_src = "= Heading\n\nTypst para.\n\n- first\n- second\n\n```rust\nlet a = 1;\n```\n";
        let typ_h = preview_with_from(Some("typst"), PreviewFormat::Html);
        typ_h.update("doc.typ", typ_src);
        let typ_body = request_raw(
            typ_h.local_addr(),
            "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert!(
            typ_body.contains(r#"<h1 data-source-line="1" data-source-line-end="1""#),
            "{typ_body}"
        );
        assert!(
            typ_body.contains(r#"<p data-source-line="3" data-source-line-end="3">"#),
            "{typ_body}"
        );
        assert!(
            typ_body.contains(r#"<li data-source-line="5" data-source-line-end="5">"#),
            "{typ_body}"
        );
        assert!(
            typ_body.contains(r#"<pre data-source-line="8" data-source-line-end="10""#),
            "{typ_body}"
        );
        typ_h.shutdown();
    }

    #[test]
    fn bidirectional_sync_and_cursor_endpoints_deliver_sse_and_reject_bad_json() {
        let handle = preview(PreviewFormat::Html);
        handle.update("notes.md", "# One\n\nLine three\nline four.\n");
        let addr = handle.local_addr();

        // Open an SSE subscriber on `/events`.
        let mut sse_stream = TcpStream::connect(addr).unwrap();
        sse_stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            sse_stream,
            "GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n"
        )
        .unwrap();

        let read_until_contains = |stream: &mut TcpStream, needle: &str| -> String {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 256];
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(n) = stream.read(&mut tmp) {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    let s = String::from_utf8_lossy(&buf);
                    if s.contains(needle) {
                        return s.into_owned();
                    }
                }
            }
            String::from_utf8_lossy(&buf).into_owned()
        };

        let connected = read_until_contains(&mut sse_stream, "event: connected");
        assert!(
            connected.starts_with("HTTP/1.1 200 OK") && connected.contains("text/event-stream"),
            "{connected}"
        );

        // Editor -> Preview: POST /sync delivers SSE `event: scroll`
        let sync_res = post_json(addr, "/sync", r#"{"line":4,"file":"notes.md"}"#);
        assert!(sync_res.starts_with("HTTP/1.1 200"), "{sync_res}");
        let sync_json: serde_json::Value = serde_json::from_str(response_body(&sync_res)).unwrap();
        assert_eq!(sync_json["ok"], true);
        assert_eq!(sync_json["line"], 4);

        let sse_scroll = read_until_contains(&mut sse_stream, "event: scroll");
        assert!(
            sse_scroll.contains("event: scroll") && sse_scroll.contains(r#""line":4"#),
            "{sse_scroll}"
        );

        // Alias POST /scroll also works
        let scroll_res = post_json(addr, "/scroll", r#"{"line":2}"#);
        assert!(scroll_res.starts_with("HTTP/1.1 200"), "{scroll_res}");

        // Preview -> Editor: POST /cursor updates GET /cursor and delivers SSE `event: cursor`
        let cursor_res = post_json(
            addr,
            "/cursor",
            r#"{"line":3,"endLine":4,"source":"preview","jump":true}"#,
        );
        assert!(cursor_res.starts_with("HTTP/1.1 200"), "{cursor_res}");
        let cursor_get = request_raw(addr, "GET /cursor HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(cursor_get.starts_with("HTTP/1.1 200"), "{cursor_get}");
        let cursor_json: serde_json::Value =
            serde_json::from_str(response_body(&cursor_get)).unwrap();
        assert_eq!(cursor_json["line"], 3);
        assert_eq!(cursor_json["endLine"], 4);
        assert_eq!(cursor_json["source"], "preview");
        assert_eq!(cursor_json["jump"], true);
        assert_eq!(cursor_json["seq"], 1);

        let sse_cursor = read_until_contains(&mut sse_stream, "event: cursor");
        assert!(
            sse_cursor.contains("event: cursor")
                && sse_cursor.contains(r#""line":3"#)
                && sse_cursor.contains(r#""endLine":4"#),
            "{sse_cursor}"
        );

        // Malformed JSON and invalid line values are rejected with 400 Bad Request
        for (path, bad) in [
            ("/sync", "{"),
            ("/sync", r#"[]"#),
            ("/sync", r#"{"line":0}"#),
            ("/sync", r#"{"line":-5}"#),
            ("/sync", r#"{"line":"3"}"#),
            ("/sync", r#"{}"#),
            ("/cursor", "not-json"),
            ("/cursor", r#"{"line":0}"#),
            ("/cursor", r#"{"line":5,"endLine":3}"#),
        ] {
            let res = post_json(addr, path, bad);
            assert!(
                res.starts_with("HTTP/1.1 400"),
                "{path} with {bad} returned: {res}"
            );
        }

        handle.shutdown();
    }

    #[test]
    fn slides_run_only_in_an_opaque_origin() {
        let page = shell(PreviewFormat::Slides);
        assert!(page.contains(r#"sandbox="allow-scripts""#));
        assert!(!page.contains("allow-same-origin"));
        assert!(
            SLIDES_CSP.contains("connect-src 'none'")
                && SLIDES_CSP.ends_with("sandbox allow-scripts")
        );
    }

    #[test]
    fn a_pdf_error_shows_in_the_frame() {
        let handle = preview(PreviewFormat::Pdf);
        handle.update("", "# Title\n\nText.\n");
        let addr = handle.local_addr();
        let pdf = request_raw(
            addr,
            "GET /document.pdf HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert!(
            pdf.starts_with("HTTP/1.1 200") && pdf.contains("%PDF"),
            "{}",
            &pdf[..pdf.len().min(200)]
        );
        handle.state.set_page(error_page("render <failed>"));
        let error = request_raw(
            addr,
            "GET /document.pdf HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert!(
            error.starts_with("HTTP/1.1 500") && error.contains("render &lt;failed&gt;"),
            "{error}"
        );
    }

    #[test]
    fn a_websocket_needs_a_valid_handshake_and_keeps_fragments_across_a_ping() {
        let handle = preview(PreviewFormat::Html);
        let addr = handle.local_addr();
        let bad = "GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: c2hvcnQ=\r\n\r\n";
        assert!(request_raw(addr, bad).starts_with("HTTP/1.1 400"));
        let no_version = "GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
        assert!(request_raw(addr, no_version).starts_with("HTTP/1.1 400"));

        let open = || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            write!(stream, "GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                assert_eq!(stream.read(&mut byte).unwrap(), 1);
                head.push(byte[0]);
            }
            assert!(head.starts_with(b"HTTP/1.1 101"));
            stream
        };
        let read_frame = |stream: &mut TcpStream| {
            let mut head = [0; 2];
            stream.read_exact(&mut head).unwrap();
            let mut payload = vec![0; usize::from(head[1] & 0x7F)];
            stream.read_exact(&mut payload).unwrap();
            (head[0] & 0x0F, payload)
        };
        let mut sender = open();
        let mut receiver = open();
        let deadline = Instant::now() + Duration::from_secs(5);
        while lock(&handle.state.clients).len() < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        let mut frames = masked(ws::TEXT, false, br#"{"type":"scroll","#);
        frames.extend(masked(ws::PING, true, b"p"));
        frames.extend(masked(0, true, br#""line":3}"#));
        sender.write_all(&frames).unwrap();
        assert_eq!(read_frame(&mut sender), (ws::PONG, b"p".to_vec()));
        assert_eq!(
            read_frame(&mut receiver),
            (ws::TEXT, br#"{"type":"scroll","line":3}"#.to_vec())
        );
        // Shutdown closes each client socket.
        handle.shutdown();
        for stream in [&mut sender, &mut receiver] {
            let mut byte = [0];
            assert_eq!(stream.read(&mut byte).unwrap_or(0), 0);
        }
    }

    #[test]
    fn websocket_relay_sanitizes_carriage_returns_in_sse_stream() {
        let handle = preview(PreviewFormat::Html);
        handle.update("doc.md", "# Title\n\nBody.\n");
        let addr = handle.local_addr();

        // Open an SSE subscriber on `/events`.
        let mut sse_stream = TcpStream::connect(addr).unwrap();
        sse_stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            sse_stream,
            "GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n"
        )
        .unwrap();
        let mut head_buf = Vec::new();
        let mut chunk = [0u8; 256];
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(n) = sse_stream.read(&mut chunk)
                && n > 0
            {
                head_buf.extend_from_slice(&chunk[..n]);
                if String::from_utf8_lossy(&head_buf).contains("event: connected") {
                    break;
                }
            }
        }
        assert!(
            String::from_utf8_lossy(&head_buf).contains("event: connected"),
            "{}",
            String::from_utf8_lossy(&head_buf)
        );

        // Open a WebSocket client and send a scroll payload containing `\r\r` SSE injection.
        let mut ws_client = TcpStream::connect(addr).unwrap();
        ws_client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(
            ws_client,
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        )
        .unwrap();
        let mut ws_head = Vec::new();
        while !ws_head.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            assert_eq!(ws_client.read(&mut b).unwrap(), 1);
            ws_head.push(b[0]);
        }
        assert!(ws_head.starts_with(b"HTTP/1.1 101"));

        let evil = br#"{"type":"scroll","line":2,"x":"a"}"#;
        let mut injected = Vec::from(&evil[..evil.len() - 2]);
        injected.extend_from_slice(b"\r\revent: forged\rdata: pwned\"}");
        let frame = masked(ws::TEXT, true, &injected);
        ws_client.write_all(&frame).unwrap();

        let mut sse_buf = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(n) = sse_stream.read(&mut chunk)
                && n > 0
            {
                sse_buf.extend_from_slice(&chunk[..n]);
                if String::from_utf8_lossy(&sse_buf).contains("pwned") {
                    break;
                }
            }
        }
        let received = String::from_utf8_lossy(&sse_buf);
        assert!(received.contains("event: scroll\ndata: "), "{received:?}");
        assert!(
            !received.contains('\r'),
            "SSE relay leaked CR: {received:?}"
        );
        assert!(
            !received.contains("\nevent: forged"),
            "SSE relay allowed forged event boundary: {received:?}"
        );
        handle.shutdown();
    }

    #[test]
    fn sse_subscriber_cap_returns_503_without_starving_http_endpoints() {
        let handle = preview(PreviewFormat::Html);
        handle.update("doc.md", "# Cap Test\n");
        let addr = handle.local_addr();

        let mut streams = Vec::with_capacity(MAX_SSE_CLIENTS);
        for _ in 0..MAX_SSE_CLIENTS {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(
                s,
                "GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n"
            )
            .unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 256];
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(n) = s.read(&mut chunk)
                    && n > 0
                {
                    buf.extend_from_slice(&chunk[..n]);
                    if String::from_utf8_lossy(&buf).contains("event: connected") {
                        break;
                    }
                }
            }
            assert!(
                String::from_utf8_lossy(&buf).contains("event: connected"),
                "subscriber did not connect"
            );
            streams.push(s);
        }

        // The next SSE connection is rejected with 503.
        let overflow = request_raw(
            addr,
            "GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n",
        );
        assert!(overflow.starts_with("HTTP/1.1 503"), "{overflow}");

        // Regular endpoints remain responsive and are never starved.
        let content = request_raw(addr, "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(content.starts_with("HTTP/1.1 200"), "{content}");
        let sync = post_json(addr, "/sync", r#"{"line":1}"#);
        assert!(sync.starts_with("HTTP/1.1 200"), "{sync}");

        drop(streams);
        handle.shutdown();
    }

    #[test]
    fn root_page_sets_clickjacking_headers_and_ws_cap_enforces_503() {
        let handle = preview(PreviewFormat::Html);
        handle.update("doc.md", "# Frame & WS Cap\n");
        let addr = handle.local_addr();

        let root = request_raw(addr, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(root.starts_with("HTTP/1.1 200"), "{root}");
        assert!(root.contains("X-Frame-Options: DENY\r\n"), "{root}");
        assert!(
            root.contains("Content-Security-Policy: frame-ancestors 'none'\r\n"),
            "{root}"
        );

        let ws_req = "GET /ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n";
        let mut sockets = Vec::with_capacity(MAX_WS_CLIENTS);
        for _ in 0..MAX_WS_CLIENTS {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s.write_all(ws_req.as_bytes()).unwrap();
            let mut head = [0u8; 256];
            let n = s.read(&mut head).unwrap();
            let text = String::from_utf8_lossy(&head[..n]);
            assert!(text.starts_with("HTTP/1.1 101"), "{text}");
            sockets.push(s);
        }

        let overflow = request_raw(addr, ws_req);
        assert!(overflow.starts_with("HTTP/1.1 503"), "{overflow}");

        let content = request_raw(addr, "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(content.starts_with("HTTP/1.1 200"), "{content}");

        drop(sockets);
        handle.shutdown();
    }

    #[test]
    fn preview_jails_x_include_to_watched_file_directory() {
        let base = std::env::temp_dir().join(format!(
            "weavon-preview-jail-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let sub = base.join("docs");
        std::fs::create_dir_all(&sub).unwrap();
        let secret = base.join("secret.md");
        std::fs::write(&secret, "TOP_SECRET_VALUE\n").unwrap();
        let doc = sub.join("main.md");
        std::fs::write(&doc, "# Main\n\n!include ../secret.md\n").unwrap();

        let handle = start_preview(PreviewConfig {
            input: Some(doc),
            from: Some("markdown+x_include".into()),
            format: PreviewFormat::Html,
            addr: "127.0.0.1:0".into(),
        })
        .unwrap();
        let content = request_raw(
            handle.local_addr(),
            "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert!(
            !content.contains("TOP_SECRET_VALUE"),
            "preview leaked file outside include_root: {content}"
        );
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&base);
    }

    fn watched(name: &str, text: &str) -> (PathBuf, PreviewHandle, Watch) {
        let dir =
            std::env::temp_dir().join(format!("weavon-preview-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doc.md");
        std::fs::write(&path, text).unwrap();
        let handle = preview(PreviewFormat::Html);
        let watch = Watch::start(&handle.state, path.clone());
        (path, handle, watch)
    }

    fn reloads(watch: &mut Watch, handle: &PreviewHandle, polls: u32) -> Vec<String> {
        (0..polls)
            .filter_map(|_| {
                let version = handle.version();
                watch.poll(&handle.state);
                (handle.version() > version).then(|| {
                    let raw = request_raw(
                        handle.local_addr(),
                        "GET /content HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
                    );
                    response_body(&raw).to_owned()
                })
            })
            .collect()
    }

    #[test]
    fn a_truncate_then_a_write_reloads_once_with_the_written_text() {
        let (path, handle, mut watch) = watched("truncate", "# Start here\n");
        let titles = [
            "Two",
            "Three is longer",
            "Four",
            "Five is the longest",
            "Six",
        ];
        for (stall, title) in (0..5).zip(titles) {
            let file = std::fs::File::create(&path).unwrap();
            let mut shown = reloads(&mut watch, &handle, stall);
            (&file)
                .write_all(format!("# {title}\n").as_bytes())
                .unwrap();
            shown.extend(reloads(&mut watch, &handle, 10));
            assert!(
                matches!(shown.as_slice(), [page] if page.contains(title)),
                "a writer that stalls for {stall} polls: {shown:?}"
            );
        }
        handle.shutdown();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_cleared_to_empty_reloads_as_an_empty_document() {
        let (path, handle, mut watch) = watched("clear", "# Start here\n");
        std::fs::write(&path, "").unwrap();
        assert_eq!(reloads(&mut watch, &handle, 10), [""]);
        handle.shutdown();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_second_edit_with_the_same_size_and_time_reloads() {
        let (path, handle, mut watch) = watched("same-stamp", "# Start here\n");
        std::fs::write(&path, "# Alpha\n").unwrap();
        let mut shown = reloads(&mut watch, &handle, 1);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        let modified = file.metadata().unwrap().modified().unwrap();
        (&file).write_all(b"# Bravo\n").unwrap();
        file.set_modified(modified).unwrap();
        shown.extend(reloads(&mut watch, &handle, 10));
        assert!(
            matches!(shown.as_slice(), [page] if page.contains("Bravo")),
            "{shown:?}"
        );
        handle.shutdown();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
