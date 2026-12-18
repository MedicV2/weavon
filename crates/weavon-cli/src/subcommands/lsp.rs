//! `weavon lsp`: the Language Server Protocol server.

use weavon::Result;
#[cfg(feature = "server")]
use weavon::ast::slicing::{CopyExt as _, SliceExt as _};

#[cfg(not(feature = "server"))]
#[inline(never)]
pub(super) fn run(_arguments: &[String]) -> Result<i32> {
    Err(crate::app_err("weavon lsp needs the `server` feature"))
}

#[cfg(feature = "server")]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    use weavon_server::preview::{PreviewConfig, start_preview};

    use super::args::{Arg, Args};

    const KNOWN: &str = "stdio preview port format help";
    let mut args = Args::new("lsp", KNOWN, arguments);
    let (mut preview, mut port, mut format) = (false, 0, super::preview::Format::default());
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "--stdio" => args.flag(&name, value)?,
                "--preview" => {
                    args.flag(&name, value)?;
                    preview = true;
                },
                "--port" => port = args.number(&name, value)?,
                "--format" => format = super::preview::Format::parse(&args.value(&name, value)?)?,
                _ => return Err(args.unknown(&name)),
            },
            Arg::Positional(input) => return Err(args.extra(&input)),
        }
    }
    let fail = |error: std::io::Error| crate::app_err_fmt(format_args!("weavon lsp: {error}"));
    let preview = match preview {
        true => Some(
            start_preview(PreviewConfig {
                input: None,
                from: None,
                format: format.0,
                addr: weavon::ast::join_text!("127.0.0.1:", port),
            })
            .map_err(fail)?,
        ),
        false => None,
    };
    if let Some(preview) = &preview {
        super::document::note(&weavon_data::concat2(
            "weavon lsp: preview at ",
            &(preview.url()),
        ));
    }
    serve_lsp_normalized(
        Box::new(std::io::stdin()),
        &mut std::io::stdout().lock(),
        preview.as_ref(),
    )
    .map_err(fail)
}

#[cfg(feature = "server")]
fn serve_lsp_normalized(
    input: Box<dyn std::io::Read + Send>,
    out: &mut dyn std::io::Write,
    preview: Option<&weavon_server::preview::PreviewHandle>,
) -> std::io::Result<i32> {
    weavon_server::serve_lsp(Box::new(CrlfNormalizingLspReader::new(input)), out, preview)
}

#[cfg(feature = "server")]
struct CrlfNormalizingLspReader<R: std::io::Read> {
    inner: std::io::BufReader<R>,
    pending: Vec<u8>,
    pos: usize,
}

#[cfg(feature = "server")]
impl<R: std::io::Read> CrlfNormalizingLspReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner: std::io::BufReader::new(inner),
            pending: Vec::new(),
            pos: 0,
        }
    }
}

#[cfg(feature = "server")]
impl<R: std::io::Read> std::io::Read for CrlfNormalizingLspReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.pending.len() {
            let mut reader = weavon_server::rpc::FrameReader::new(
                &mut self.inner,
                Some(weavon_server::rpc::Framing::Headers),
            );
            let Some(frame) = reader.read_frame()? else {
                return Ok(0);
            };
            let normalized = normalize_lsp_frame(&frame);
            let body = normalized.as_deref().unwrap_or(&frame);
            self.pending.clear();
            self.pos = 0;
            std::io::Write::write_all(
                &mut self.pending,
                weavon::ast::join_text!("Content-Length: ", body.len(), "\r\n\r\n").as_bytes(),
            )?;
            self.pending.extend_from_slice(body);
        }
        let available = self.pending.at(self.pos..);
        let count = available.len().min(buf.len());
        buf.at_mut(..count).copy_all(&available[..count]);
        self.pos += count;
        Ok(count)
    }
}

#[cfg(feature = "server")]
fn normalize_lsp_frame(frame: &[u8]) -> Option<Vec<u8>> {
    let may_have_cr = frame.contains(&b'\r')
        || frame.windows(2).any(|w| w == b"\\r")
        || frame.windows(6).any(|w| w.eq_ignore_ascii_case(b"\\u000d"));
    if !may_have_cr {
        return None;
    }
    let tape = weavon_server::rpc::parse(frame).ok()?;
    let root = tape.root();
    let mut out = String::with_capacity(frame.len());
    let changed = rewrite_message_or_batch(root, &mut out);
    changed.then(|| out.into_bytes())
}

#[cfg(feature = "server")]
fn normalize_line_endings(text: &str) -> Option<String> {
    if !text.contains('\r') {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

#[cfg(feature = "server")]
fn rewrite_message_or_batch(value: weavon::ast::json::JsonValue<'_>, out: &mut String) -> bool {
    if value.is_array() {
        out.push('[');
        let mut changed = false;
        for (idx, item) in value.items().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            changed |= rewrite_message(item, out);
        }
        out.push(']');
        changed
    } else {
        rewrite_message(value, out)
    }
}

#[cfg(feature = "server")]
fn rewrite_message(value: weavon::ast::json::JsonValue<'_>, out: &mut String) -> bool {
    let method = value.lookup("method").and_then(|m| m.as_str());
    let Some(mode) = (match method {
        Some("textDocument/didOpen") => Some(SyncKind::DidOpen),
        Some("textDocument/didChange") => Some(SyncKind::DidChange),
        _ => None,
    }) else {
        out.push_str(&value.to_compact_json());
        return false;
    };
    if !value.is_object() {
        out.push_str(&value.to_compact_json());
        return false;
    }
    let mut changed = false;
    out.push('{');
    for (idx, (key, item)) in value.entries().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        weavon::ast::json::write_escaped_str(out, key);
        out.push(':');
        if key == "params" && item.is_object() {
            changed |= rewrite_params(item, mode, out);
        } else {
            out.push_str(&item.to_compact_json());
        }
    }
    out.push('}');
    changed
}

#[cfg(feature = "server")]
#[derive(Clone, Copy)]
enum SyncKind {
    DidOpen,
    DidChange,
}

#[cfg(feature = "server")]
fn rewrite_params(
    params: weavon::ast::json::JsonValue<'_>,
    mode: SyncKind,
    out: &mut String,
) -> bool {
    let mut changed = false;
    out.push('{');
    for (idx, (key, item)) in params.entries().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        weavon::ast::json::write_escaped_str(out, key);
        out.push(':');
        match (mode, key) {
            (SyncKind::DidOpen, "textDocument") if item.is_object() => {
                changed |= rewrite_text_field_object(item, out);
            }
            (SyncKind::DidChange, "contentChanges") if item.is_array() => {
                out.push('[');
                for (c_idx, change) in item.items().enumerate() {
                    if c_idx > 0 {
                        out.push(',');
                    }
                    if change.is_object() {
                        changed |= rewrite_text_field_object(change, out);
                    } else {
                        out.push_str(&change.to_compact_json());
                    }
                }
                out.push(']');
            }
            _ => out.push_str(&item.to_compact_json()),
        }
    }
    out.push('}');
    changed
}

#[cfg(feature = "server")]
fn rewrite_text_field_object(object: weavon::ast::json::JsonValue<'_>, out: &mut String) -> bool {
    let mut changed = false;
    out.push('{');
    for (idx, (key, item)) in object.entries().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        weavon::ast::json::write_escaped_str(out, key);
        out.push(':');
        if key == "text"
            && let Some(text) = item.as_str()
            && let Some(normalized) = normalize_line_endings(text)
        {
            weavon::ast::json::write_escaped_str(out, &normalized);
            changed = true;
        } else {
            out.push_str(&item.to_compact_json());
        }
    }
    out.push('}');
    changed
}

#[cfg(all(test, feature = "server"))]
mod tests {
    #![allow(
        clippy::expect_used,
        reason = "a failed step stops the test with a panic"
    )]

    use super::*;

    fn frame(body: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    fn read_frames(bytes: &[u8]) -> Vec<serde_json::Value> {
        let mut cursor = std::io::BufReader::new(bytes);
        let mut reader = weavon_server::rpc::FrameReader::new(
            &mut cursor,
            Some(weavon_server::rpc::Framing::Headers),
        );
        let mut out = Vec::new();
        while let Some(raw) = reader.read_frame().expect("valid response frame") {
            out.push(serde_json::from_slice(&raw).expect("valid JSON response"));
        }
        out
    }

    #[test]
    fn lsp_normalizes_crlf_and_cr_in_did_open_and_did_change() {
        let mut input = Vec::new();
        input.extend(frame(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        ));
        input.extend(frame(
            r##"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///doc.md","languageId":"markdown","version":1,"text":"# Title\r\n\r\n### Deep\r\n"}}}"##,
        ));
        input.extend(frame(
            r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///doc.md"}}}"#,
        ));
        input.extend(frame(
            r##"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///doc.md","version":2},"contentChanges":[{"text":"# Alpha\r\r#### Beta\r"}]}}"##,
        ));
        input.extend(frame(
            r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///doc.md"}}}"#,
        ));
        input.extend(frame(
            r#"{"jsonrpc":"2.0","id":4,"method":"shutdown","params":null}"#,
        ));
        input.extend(frame(r#"{"jsonrpc":"2.0","method":"exit"}"#));

        let mut out = Vec::new();
        let code = serve_lsp_normalized(Box::new(std::io::Cursor::new(input)), &mut out, None)
            .expect("serve_lsp_normalized");
        assert_eq!(code, 0);

        let messages = read_frames(&out);

        let diag_messages: Vec<&serde_json::Value> = messages
            .iter()
            .filter(|m| m["method"] == "textDocument/publishDiagnostics")
            .collect();
        assert_eq!(diag_messages.len(), 2, "messages={messages:?}");

        for (idx, diag_msg) in diag_messages.iter().enumerate() {
            let diags = diag_msg["params"]["diagnostics"]
                .as_array()
                .expect("diagnostics array");
            let w001 = diags
                .iter()
                .find(|d| d["code"] == "W001")
                .unwrap_or_else(|| panic!("missing W001 in diagnostic #{idx}: {diags:?}"));
            assert_eq!(
                w001["range"]["start"]["line"], 2,
                "heading-level skip should report 0-based line 2: {w001:?}"
            );
        }

        let sym_open = messages
            .iter()
            .find(|m| m["id"] == 2)
            .expect("documentSymbol after didOpen");
        let syms = sym_open["result"].as_array().expect("symbols");
        assert_eq!(syms.len(), 1, "syms={syms:?}");
        assert_eq!(syms[0]["name"], "Title");
        assert_eq!(syms[0]["range"]["start"]["line"], 0);
        let children = syms[0]["children"].as_array().expect("children");
        assert_eq!(children.len(), 1, "children={children:?}");
        assert_eq!(children[0]["name"], "Deep");
        assert_eq!(children[0]["range"]["start"]["line"], 2);

        let sym_change = messages
            .iter()
            .find(|m| m["id"] == 3)
            .expect("documentSymbol after didChange");
        let syms2 = sym_change["result"].as_array().expect("symbols2");
        assert_eq!(syms2[0]["name"], "Alpha");
        assert_eq!(syms2[0]["children"][0]["name"], "Beta");
        assert_eq!(syms2[0]["children"][0]["range"]["start"]["line"], 2);
    }
}
