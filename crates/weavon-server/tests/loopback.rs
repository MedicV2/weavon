//! Sends requests over a loopback connection to the server.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;
#[cfg(feature = "lua")]
use std::time::Instant;

use serde_json::{Value, json};
use weavon_server::{
    CompatMode, ServerConfig, ServerHandle, ServerLimits, bind_server, bind_server_with_limits,
};

/// `run_cgi` keeps its signature of 0.3.0. A change stops the build of
/// this test.
const _: fn() -> std::io::Result<()> = weavon_server::run_cgi;
const _: fn(&weavon_server::worker::Isolation) -> std::io::Result<()> =
    weavon_server::run_cgi_with_isolation;

fn config(timeout_secs: u64) -> ServerConfig {
    ServerConfig {
        port: 0,
        bind_addr: "127.0.0.1".into(),
        timeout_secs,
        ..ServerConfig::default()
    }
}

fn server() -> ServerHandle {
    bind_server(&config(5)).unwrap()
}

fn connect(server: &ServerHandle) -> TcpStream {
    let stream = TcpStream::connect(server.local_addr()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    stream
}

struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Reply {
    /// Reads one response. A response with `Connection: close` ends at the
    /// end of the stream; another response ends after `Content-Length` bytes,
    /// so that a persistent connection can carry a next request.
    fn read(stream: impl BufRead) -> Self {
        Self::read_after(stream, false)
    }

    /// Reads the response to a `HEAD` request when `head` is true: it has no body.
    fn read_after(mut stream: impl BufRead, head: bool) -> Self {
        let mut status_line = String::new();
        stream.read_line(&mut status_line).unwrap();
        let mut fields = status_line.split_whitespace();
        assert_eq!(fields.next(), Some("HTTP/1.1"));
        let status = fields.next().unwrap().parse().unwrap();
        let mut headers = String::new();
        loop {
            let old = headers.len();
            assert_ne!(stream.read_line(&mut headers).unwrap(), 0);
            if &headers[old..] == "\r\n" {
                break;
            }
        }
        let field = |name: &str| {
            headers
                .lines()
                .filter_map(|field| field.split_once(':'))
                .find_map(|(key, value)| {
                    key.eq_ignore_ascii_case(name)
                        .then(|| value.trim().to_owned())
                })
        };
        let close = field("connection").is_some_and(|value| value.eq_ignore_ascii_case("close"));
        let mut body = Vec::new();
        if close {
            stream.read_to_end(&mut body).unwrap();
        } else if !head {
            let length: usize = field("content-length").unwrap().parse().unwrap();
            body.resize(length, 0);
            stream.read_exact(&mut body).unwrap();
        }
        Self {
            status,
            headers,
            body,
        }
    }

    fn body(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .lines()
            .filter_map(|field| field.split_once(':'))
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value.trim()))
    }
}

fn request(server: &ServerHandle, bytes: impl AsRef<[u8]>) -> Reply {
    let mut stream = connect(server);
    let bytes = bytes.as_ref();
    stream.write_all(bytes).unwrap();
    Reply::read_after(BufReader::new(stream), bytes.starts_with(b"HEAD "))
}

fn post(server: &ServerHandle, path: &str, accept: &str, body: Value) -> Reply {
    let body = body.to_string();
    request(
        server,
        format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json; charset=utf-8\r\nAccept: {accept}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len(),
        ),
    )
}

fn native_server() -> ServerHandle {
    bind_server(&config(10).with_compat(CompatMode::Native)).unwrap()
}

fn raw_post(server: &ServerHandle, target: &str, body: &[u8]) -> Reply {
    raw_post_with_headers(server, target, "", body)
}

fn raw_post_with_headers(server: &ServerHandle, target: &str, headers: &str, body: &[u8]) -> Reply {
    let mut bytes = format!(
        "POST {target} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n{headers}\r\n",
        body.len(),
    )
    .into_bytes();
    bytes.extend_from_slice(body);
    request(server, bytes)
}

#[cfg(feature = "lua")]
const UPPER_LUA: &str = "function Str(s) s.text = string.upper(s.text); return s end";

fn inline_lua_header(source: &[u8]) -> String {
    let encoded = weavon_archive::media::base64_encode(source);
    format!("X-Weavon-Lua-Filter: {encoded}\r\n")
}

const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

fn raw_reply(server: &ServerHandle, bytes: &str) -> String {
    let mut stream = connect(server);
    stream.write_all(bytes.as_bytes()).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    reply
}

/// Checks a PDF response from the embedded engine.
fn assert_pdf(reply: &Reply) {
    assert_eq!(
        reply.status,
        200,
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(reply.header("Content-Type"), Some("application/pdf"));
    assert!(reply.body.starts_with(b"%PDF-1.7"));
    assert!(reply.body.ends_with(b"%%EOF\n"));
    assert_eq!(
        reply.header("Content-Length"),
        Some(reply.body.len().to_string().as_str())
    );
    // The engine writes a tagged PDF (PDF/UA) with compressed page content.
    let text = String::from_utf8_lossy(&reply.body);
    assert!(
        text.contains("/MarkInfo << /Marked true >>"),
        "no /MarkInfo"
    );
    assert!(text.contains("/StructTreeRoot "), "no /StructTreeRoot");
    assert!(
        text.contains("/Filter /FlateDecode"),
        "no compressed stream"
    );
}

fn pdf_extracted_text(pdf: &[u8]) -> String {
    let mut ctx = weavon::Context::pure();
    let doc = weavon_pdf::read_pdf(pdf, &weavon::ReaderOptions::default(), &mut ctx).unwrap();
    weavon::shared::stringify_blocks(&doc.blocks).into_string()
}

/// The error of Pandoc 3.14 for PDF input, from `pandoc server`.
const PANDOC_PDF_INPUT: &str =
    "Unknown input format 'pdf'\nPandoc can convert to PDF, but not from PDF.";

/// Sends PDF bytes to the Pandoc-compatible `/` route of a compat server.
/// Returns the error text, after a check that both response forms agree.
fn server_with_pdf_request(pdf: &[u8]) -> String {
    let server = server();
    let text = weavon_archive::media::base64_encode(pdf);
    let body = json!({"text":text,"from":"pdf","to":"markdown"});
    let reply = post(&server, "/", "*/*", body.clone());
    assert_eq!(reply.status, 500);
    let reply_json = post(&server, "/", "application/json", body);
    assert_eq!(reply_json.status, 200);
    assert_eq!(reply_json.json()["error"], reply.body());
    reply.body().to_owned()
}

#[path = "loopback/connections.rs"]
mod connections;
#[path = "loopback/lua.rs"]
mod lua;
#[path = "loopback/native.rs"]
mod native;
#[path = "loopback/pandoc_routes.rs"]
mod pandoc_routes;
#[path = "loopback/ui.rs"]
mod ui;
