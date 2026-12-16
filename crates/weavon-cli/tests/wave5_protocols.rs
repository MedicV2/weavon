//! End-to-end tests of `weavon mcp` (stdio and Streamable HTTP),
//! `weavon lsp` and `weavon preview`, and of the compat mode, in which the
//! three words are input file names.

#![cfg(feature = "server")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed program start, socket or parse stops the test"
)]

mod child_stdin;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

/// A private work folder. `Drop` removes it.
struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Work {
        let dir = std::env::temp_dir().join(format!("weavon-wave5-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docs")).expect("the work folder is made");
        Work(dir.canonicalize().expect("the work folder has a path"))
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("the file is written");
        path
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A child process that `Drop` stops.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn weavon(work: &Work, args: &[&str]) -> Command {
    let mut command = Command::new(WEAVON);
    command
        .args(args)
        .current_dir(&work.0)
        .env_remove("WEAVON_COMPAT")
        .env_remove("WEAVON_MCP_TOKEN");
    command
}

/// Starts a server and returns it with the first line of its standard error.
fn start(work: &Work, args: &[&str]) -> (Server, String) {
    let mut child = weavon(work, args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("weavon starts");
    let mut line = String::new();
    BufReader::new(child.stderr.take().expect("stderr is piped"))
        .read_line(&mut line)
        .expect("the server writes its address");
    (Server(child), line)
}

/// Runs a stdio server with the whole input and returns its exit code and output.
fn run_stdio(work: &Work, args: &[&str], input: &[u8]) -> (i32, String) {
    let mut child = weavon(work, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("weavon starts");
    child_stdin::write(child.stdin.take().expect("stdin is piped"), input);
    let output = child.wait_with_output().expect("weavon ends");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8(output.stdout).expect("UTF-8 output"),
    )
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn tool(id: u64, name: &str, arguments: Value) -> Value {
    rpc(
        id,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
}

/// Returns the text of the first content item of a tool result.
fn tool_text(response: &Value) -> &str {
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
}

const BIB: &str =
    "@article{smith2020,\n  author = {Smith, Ann},\n  title = {A Big Study},\n  year = {2020}\n}\n";

#[test]
fn mcp_stdio_session_runs_each_tool_and_keeps_files_in_the_root() {
    let work = Work::new("mcp-stdio");
    work.write("docs/a.md", "# A\n\n![](x.png)\n");
    work.write("refs.bib", BIB);
    std::fs::write(
        work.0.parent().unwrap().join("weavon-wave5-outside.md"),
        "secret",
    )
    .unwrap();
    let messages = [
        rpc(
            1,
            "initialize",
            json!({"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        ),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        rpc(2, "tools/list", json!({})),
        tool(3, "convert", json!({"input": "# Hi\n\n*x*", "to": "html"})),
        tool(
            4,
            "chunk",
            json!({"input": "# One\n\nAlpha.\n\n# Two\n\nBeta.", "max_tokens": 50}),
        ),
        tool(
            5,
            "diff",
            json!({"old": "Hello world.", "new": "Hello there world."}),
        ),
        tool(6, "lint", json!({"path": "docs/a.md"})),
        tool(7, "fmt", json!({"input": "Title\n=====\n\n* a\n* b\n"})),
        tool(
            8,
            "inspect",
            json!({"input": "---\ntitle: T\n---\n# Head\n\nText.", "from": "markdown"}),
        ),
        tool(
            9,
            "extract",
            json!({"input": "<p>Hello <b>web</b></p>", "from": "html", "format": "markdown"}),
        ),
        tool(
            10,
            "resolve_citations",
            json!({"input": "See [@smith2020; @doe1999].", "bibliography": "refs.bib", "mode": "verify"}),
        ),
        tool(11, "lint", json!({"path": "../weavon-wave5-outside.md"})),
        tool(12, "convert", json!({"path": "/etc/hosts"})),
        tool(13, "convert", json!({"input": "Hi", "to": "docx"})),
        rpc(14, "ping", json!({})),
    ];
    let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
    let root = work.0.to_string_lossy().into_owned();
    let (code, output) = run_stdio(&work, &["mcp", "--root", &root], input.as_bytes());
    let _ = std::fs::remove_file(work.0.parent().unwrap().join("weavon-wave5-outside.md"));
    assert_eq!(code, 0);
    let responses: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 14, "{output}");
    let by_id = |id: u64| responses.iter().find(|r| r["id"] == id).unwrap();
    assert_eq!(by_id(1)["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(by_id(1)["result"]["serverInfo"]["name"], "weavon");
    let names: Vec<&str> = by_id(2)["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["find", "inspect", "read", "edit", "check", "convert"]
    );
    for id in 3..=10 {
        assert_eq!(by_id(id)["result"]["isError"], false, "{}", by_id(id));
    }
    assert!(tool_text(by_id(3)).contains("<h1 id=\"hi\">Hi</h1>"));
    assert_eq!(
        tool_text(by_id(4)).lines().count(),
        2,
        "{}",
        tool_text(by_id(4))
    );
    assert!(
        tool_text(by_id(5)).contains("{++there ++}") || tool_text(by_id(5)).contains("{++"),
        "{}",
        tool_text(by_id(5))
    );
    assert!(
        tool_text(by_id(6)).contains("W002"),
        "{}",
        tool_text(by_id(6))
    );
    assert_eq!(tool_text(by_id(7)), "# Title\n\n- a\n- b\n");
    let inspect: Value = serde_json::from_str(tool_text(by_id(8))).unwrap();
    assert_eq!(inspect["outline"][0]["text"], "Head");
    assert_eq!(inspect["metadata"][0], "title");
    assert!(
        tool_text(by_id(9)).contains("Hello **web**"),
        "{}",
        tool_text(by_id(9))
    );
    let cites: Value = serde_json::from_str(tool_text(by_id(10))).unwrap();
    assert_eq!(cites["missing"], json!(["doe1999"]));
    for id in [11, 12] {
        assert_eq!(
            by_id(id)["result"]["isError"],
            true,
            "the root jail stops {}",
            by_id(id)
        );
    }
    let blob = &by_id(13)["result"]["content"][0]["resource"];
    assert!(
        blob["mimeType"]
            .as_str()
            .unwrap()
            .contains("wordprocessingml")
    );
    assert!(
        blob["blob"].as_str().unwrap().starts_with("UEsDB"),
        "a ZIP file in Base64"
    );
    assert_eq!(by_id(14)["result"], json!({}));
}

#[test]
fn mcp_stdio_reads_content_length_frames() {
    let work = Work::new("mcp-headers");
    let body = rpc(1, "ping", json!({})).to_string();
    let input = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    let (code, output) = run_stdio(&work, &["mcp", "--sandbox"], input.as_bytes());
    assert_eq!(code, 0);
    assert!(output.starts_with("Content-Length: "), "{output}");
    assert!(output.ends_with(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#));
}

/// Sends one HTTP request and returns the status, the head and the body.
fn http(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).expect("the server accepts");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, head.to_owned(), body.to_owned())
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

#[test]
fn mcp_streamable_http_checks_token_origin_and_session() {
    let work = Work::new("mcp-http");
    let (_server, line) = start(
        &work,
        &[
            "mcp",
            "--http",
            "127.0.0.1:0",
            "--token",
            "secret",
            "--sandbox",
        ],
    );
    let url = line.trim().rsplit(' ').next().unwrap();
    let addr = url
        .trim_start_matches("http://")
        .trim_end_matches("/mcp")
        .to_owned();
    let init = rpc(
        1,
        "initialize",
        json!({"protocolVersion": "2025-03-26", "capabilities": {}}),
    )
    .to_string();
    let json_accept = ("Accept", "application/json, text/event-stream");
    let auth = ("Authorization", "Bearer secret");

    let (status, head, _) = http(&addr, "POST", "/mcp", &[json_accept], &init);
    assert_eq!(status, 401);
    assert_eq!(header(&head, "WWW-Authenticate"), Some("Bearer"));
    assert_eq!(
        http(
            &addr,
            "POST",
            "/mcp",
            &[json_accept, ("Authorization", "Bearer wrong")],
            &init
        )
        .0,
        401
    );
    assert_eq!(
        http(
            &addr,
            "POST",
            "/mcp",
            &[json_accept, auth, ("Origin", "https://evil.example")],
            &init
        )
        .0,
        403
    );

    let (status, head, body) = http(
        &addr,
        "POST",
        "/mcp",
        &[json_accept, auth, ("Origin", &format!("http://{addr}"))],
        &init,
    );
    assert_eq!(status, 200, "{body}");
    let session = header(&head, "Mcp-Session-Id")
        .expect("a session id")
        .to_owned();
    assert_eq!(session.len(), 32);
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");

    let with_session = [json_accept, auth, ("Mcp-Session-Id", session.as_str())];
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
    assert_eq!(
        http(&addr, "POST", "/mcp", &with_session, &initialized).0,
        202
    );
    let call = tool(2, "convert", json!({"input": "*hi*", "to": "markdown"})).to_string();
    assert_eq!(
        http(&addr, "POST", "/mcp", &[json_accept, auth], &call).0,
        400
    );
    let (status, _, body) = http(&addr, "POST", "/mcp", &with_session, &call);
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(tool_text(&reply), "*hi*\n");

    let (status, head, body) = http(
        &addr,
        "POST",
        "/mcp",
        &[
            ("Accept", "text/event-stream"),
            auth,
            ("Mcp-Session-Id", &session),
        ],
        &call,
    );
    assert_eq!(status, 200);
    assert_eq!(header(&head, "Content-Type"), Some("text/event-stream"));
    assert!(body.starts_with("event: message\ndata: {"), "{body}");

    assert_eq!(http(&addr, "DELETE", "/mcp", &with_session, "").0, 200);
    assert_eq!(http(&addr, "POST", "/mcp", &with_session, &call).0, 404);
    assert_eq!(http(&addr, "GET", "/other", &[auth], "").0, 404);
}

#[test]
fn mcp_validates_json_rpc_messages_batches_and_frames() {
    let work = Work::new("mcp-rpc");
    let ping = rpc(1, "ping", json!({}));
    let lines = [
        json!({"jsonrpc": "2.0", "id": null, "method": "ping"}).to_string(),
        "[]".to_owned(),
        json!({"id": 3, "method": "ping"}).to_string(),
        json!({"jsonrpc": "2.0", "id": [4], "method": "ping"}).to_string(),
        Value::Array(vec![ping.clone(); 65]).to_string(),
        Value::Array(vec![ping; 2]).to_string(),
    ];
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    let (code, output) = run_stdio(&work, &["mcp", "--sandbox"], input.as_bytes());
    assert_eq!(code, 0);
    let replies: Vec<Value> = output
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 6, "{output}");
    assert_eq!(
        replies[0],
        json!({"jsonrpc": "2.0", "id": null, "result": {}})
    );
    for (reply, id) in replies[1..5]
        .iter()
        .zip([Value::Null, json!(3), Value::Null, Value::Null])
    {
        assert_eq!(reply["error"]["code"], -32600, "{reply}");
        assert_eq!(reply["id"], id);
    }
    assert_eq!(replies[5].as_array().unwrap().len(), 2);

    // A second Content-Length is a framing error: the server answers nothing.
    let body = rpc(1, "ping", json!({})).to_string();
    let twice = format!(
        "Content-Length: {0}\r\nContent-Length: {0}\r\n\r\n{body}",
        body.len()
    );
    let (code, output) = run_stdio(&work, &["mcp", "--sandbox"], twice.as_bytes());
    assert_ne!(code, 0);
    assert!(output.is_empty(), "{output}");
}

#[test]
fn mcp_pdf_output_expands_includes() {
    let work = Work::new("mcp-pdf");
    work.write("main.md", "# Main\n\n!include docs/part.md\n");
    work.write("docs/part.md", "Included text.\n");
    let call = tool(
        1,
        "convert",
        json!({"path": "main.md", "from": "markdown+x_include", "to": "pdf"}),
    );
    let missing = tool(
        2,
        "convert",
        json!({"input": "!include nowhere.md\n", "from": "markdown+x_include", "to": "pdf"}),
    );
    let root = work.0.to_string_lossy().into_owned();
    let input = format!("{call}\n{missing}\n");
    let (code, output) = run_stdio(&work, &["mcp", "--root", &root], input.as_bytes());
    assert_eq!(code, 0);
    let replies: Vec<Value> = output
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let resource = &replies[0]["result"]["content"][0]["resource"];
    assert_eq!(resource["mimeType"], "application/pdf", "{}", replies[0]);
    assert!(
        resource["blob"].as_str().unwrap().starts_with("JVBER"),
        "a PDF in Base64"
    );
    // The include step runs for PDF output, so a missing file is an error.
    assert_eq!(replies[1]["result"]["isError"], true, "{}", replies[1]);
}

#[test]
fn mcp_http_refuses_two_origins() {
    let work = Work::new("mcp-origin");
    let (_server, line) = start(&work, &["mcp", "--http", "127.0.0.1:0", "--sandbox"]);
    let url = line.trim().rsplit(' ').next().unwrap();
    let addr = url
        .trim_start_matches("http://")
        .trim_end_matches("/mcp")
        .to_owned();
    let init = rpc(1, "initialize", json!({"protocolVersion": "2025-03-26"})).to_string();
    let origin = format!("http://{addr}");
    let accept = ("Accept", "application/json");
    let one = http(&addr, "POST", "/mcp", &[accept, ("Origin", &origin)], &init);
    assert_eq!(one.0, 200, "{}", one.2);
    let two = [
        accept,
        ("Origin", origin.as_str()),
        ("Origin", origin.as_str()),
    ];
    assert_eq!(http(&addr, "POST", "/mcp", &two, &init).0, 403);
    let slash = format!("{origin}/");
    assert_eq!(
        http(&addr, "POST", "/mcp", &[accept, ("Origin", &slash)], &init).0,
        403
    );
}

fn file_uri(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let stripped = text
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!("//{rest}"))
        .or_else(|| {
            text.strip_prefix(r"\\?\")
                .filter(|rest| {
                    let b = rest.as_bytes();
                    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
                })
                .map(str::to_owned)
        })
        .unwrap_or_else(|| text.into_owned());
    let raw = stripped.replace('\\', "/");
    if raw.starts_with('/') {
        format!("file://{raw}")
    } else {
        format!("file:///{raw}")
    }
}

#[test]
fn lsp_reads_files_only_in_the_workspace() {
    let work = Work::new("lsp-jail");
    work.write("top.md", "Top.\n");
    let outside = work.0.parent().unwrap().join("weavon-wave5-lsp-outside.md");
    std::fs::write(&outside, "secret").unwrap();
    let text = "!include ../top.md\n\n!include ../../weavon-wave5-lsp-outside.md\n";
    let path = work.write("docs/doc.md", text);
    let uri = file_uri(&path);
    let root = file_uri(&work.0);
    let at = |line: u64| json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": 2}});
    let session = |params: Value| {
        let messages = [
            rpc(1, "initialize", params),
            json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": text}}}),
            rpc(2, "textDocument/definition", at(0)),
            rpc(3, "textDocument/definition", at(2)),
            rpc(4, "shutdown", Value::Null),
            json!({"jsonrpc": "2.0", "method": "exit"}),
        ];
        let input: String = messages.iter().map(frame).collect();
        let (code, output) = run_stdio(&work, &["lsp", "--stdio"], input.as_bytes());
        assert_eq!(code, 0, "{output}");
        frames(&output)
    };
    let result = |replies: &[Value], id: u64| {
        replies.iter().find(|r| r["id"] == id).unwrap()["result"].clone()
    };
    // Without roots, the folder of the document is the jail.
    let replies = session(json!({"capabilities": {}}));
    assert_eq!(result(&replies, 2), json!([]));
    assert_eq!(result(&replies, 3), json!([]));
    // A workspace root above the document permits `../top.md` only.
    let replies =
        session(json!({"capabilities": {}, "workspaceFolders": [{"uri": root, "name": "w"}]}));
    assert!(
        result(&replies, 2)[0]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/top.md")
    );
    assert_eq!(result(&replies, 3), json!([]));
    let _ = std::fs::remove_file(outside);
}

fn frame(message: &Value) -> String {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

/// Splits `Content-Length` frames into JSON values.
fn frames(mut output: &str) -> Vec<Value> {
    let mut out = Vec::new();
    while let Some(rest) = output.strip_prefix("Content-Length: ") {
        let (length, rest) = rest.split_once("\r\n\r\n").unwrap();
        let length: usize = length.trim().parse().unwrap();
        out.push(serde_json::from_str(&rest[..length]).unwrap());
        output = &rest[length..];
    }
    out
}

/// Returns the LSP position (line, UTF-16 column) of the end of `needle` in ASCII text.
fn pos_after(text: &str, needle: &str) -> Value {
    let at = text.find(needle).unwrap() + needle.len();
    let line = text[..at].matches('\n').count();
    let column = at - text[..at].rfind('\n').map_or(0, |i| i + 1);
    json!({"line": line, "character": column})
}

#[test]
fn lsp_replay_covers_the_language_features() {
    let work = Work::new("lsp");
    work.write("docs/refs.bib", BIB);
    let text = "---\ntitle: Test\nbibliography: refs.bib\n---\n\n# Intro\n\nSee [@smith2020] and [@smith2021].\n\n![A cat](cat.png){#fig:cat}\n\nAs @fig:cat shows.\n\n## Details\n\nText   with  spaces.\n";
    let path = work.write("docs/doc.md", text);
    let uri = file_uri(&path);
    let doc = json!({"uri": uri});
    let at = |needle: &str| json!({"textDocument": doc, "position": pos_after(text, needle)});
    let typo = pos_after(text, "and [@smith20");
    let messages = [
        rpc(
            1,
            "initialize",
            json!({"processId": null, "rootUri": null, "capabilities": {"general": {"positionEncodings": ["utf-16"]}}}),
        ),
        json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri, "languageId": "markdown", "version": 1, "text": text}}}),
        rpc(
            2,
            "textDocument/documentSymbol",
            json!({"textDocument": doc}),
        ),
        rpc(3, "textDocument/completion", at("[@")),
        rpc(4, "textDocument/hover", at("[@smith20")),
        rpc(5, "textDocument/definition", at("As @fig:c")),
        rpc(
            6,
            "textDocument/formatting",
            json!({"textDocument": doc, "options": {"tabSize": 4, "insertSpaces": true}}),
        ),
        rpc(
            7,
            "textDocument/codeAction",
            json!({"textDocument": doc, "range": {"start": typo, "end": typo}, "context": {"diagnostics": []}}),
        ),
        rpc(
            8,
            "textDocument/references",
            json!({"textDocument": doc, "position": pos_after(text, "As @fig:c"), "context": {"includeDeclaration": true}}),
        ),
        rpc(9, "textDocument/definition", at("[@smith20")),
        rpc(10, "shutdown", Value::Null),
        json!({"jsonrpc": "2.0", "method": "exit"}),
    ];
    let input: String = messages.iter().map(frame).collect();
    let (code, output) = run_stdio(&work, &["lsp", "--stdio"], input.as_bytes());
    assert_eq!(code, 0, "{output}");
    let replies = frames(&output);
    let by_id = |id: u64| {
        replies
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no reply {id}: {output}"))
    };
    let caps = &by_id(1)["result"]["capabilities"];
    assert_eq!(caps["positionEncoding"], "utf-16");
    assert_eq!(caps["documentFormattingProvider"], true);

    let diagnostics = replies
        .iter()
        .find(|r| r["method"] == "textDocument/publishDiagnostics")
        .unwrap();
    let codes: Vec<&str> = diagnostics["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert!(codes.contains(&"W009"), "{codes:?}");
    assert!(codes.contains(&"W006"), "{codes:?}");

    let symbols = by_id(2)["result"].as_array().unwrap();
    assert_eq!(symbols[0]["name"], "Intro");
    assert_eq!(symbols[0]["selectionRange"]["start"]["line"], 5);
    assert_eq!(symbols[0]["children"][0]["name"], "Details");

    let labels: Vec<&str> = by_id(3)["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["label"].as_str().unwrap())
        .collect();
    assert!(
        labels.contains(&"smith2020") && labels.contains(&"fig:cat"),
        "{labels:?}"
    );

    let hover = by_id(4)["result"]["contents"]["value"].as_str().unwrap();
    assert!(
        hover.contains("A Big Study") && hover.contains("2020"),
        "{hover}"
    );

    let definition = &by_id(5)["result"][0];
    assert_eq!(definition["uri"], uri.as_str());
    assert_eq!(definition["range"]["start"]["line"], 9);

    let edits = by_id(6)["result"].as_array().unwrap();
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert!(
        edits[0]["newText"]
            .as_str()
            .unwrap()
            .contains("Text with spaces.")
    );

    let actions = by_id(7)["result"].as_array().unwrap();
    assert_eq!(actions[0]["kind"], "quickfix", "{actions:?}");
    let edit = &actions[0]["edit"]["changes"][uri.as_str()][0];
    assert_eq!(edit["newText"], "@smith2020");

    let references = by_id(8)["result"].as_array().unwrap();
    let lines: Vec<&Value> = references
        .iter()
        .map(|r| &r["range"]["start"]["line"])
        .collect();
    assert_eq!(lines, [9, 11], "the label and its use");
    assert!(
        by_id(9)["result"][0]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/docs/refs.bib")
    );
    assert_eq!(by_id(10)["result"], Value::Null);
}

/// Reads one unmasked server frame and returns its opcode and payload.
fn read_ws(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0; 2];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(head[1] & 0x80, 0, "server frames are not masked");
    let mut length = usize::from(head[1] & 0x7F);
    if length == 126 {
        let mut bytes = [0; 2];
        stream.read_exact(&mut bytes).unwrap();
        length = usize::from(u16::from_be_bytes(bytes));
    }
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).unwrap();
    (head[0] & 0x0F, payload)
}

fn upgrade(addr: &str, origin: &str) -> (TcpStream, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    write!(
        stream,
        "GET /ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: {origin}\r\n\r\n"
    )
    .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if stream.read(&mut byte).unwrap() == 0 {
            break;
        }
        head.push(byte[0]);
    }
    (stream, String::from_utf8(head).unwrap())
}

#[test]
fn preview_serves_html_and_pushes_a_reload_after_a_file_edit() {
    let work = Work::new("preview");
    let path = work.write("doc.md", "# Hello\n\nFirst text.\n");
    let (_server, line) = start(&work, &["preview", "doc.md", "--port", "0"]);
    let url = line.trim().rsplit(' ').next().unwrap();
    let addr = url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned();

    let (status, _, page) = http(&addr, "GET", "/", &[], "");
    assert_eq!(status, 200);
    // The document is in a same-origin no-script sandbox frame, never in the page itself.
    assert!(
        page.contains(r#"<iframe id="preview-frame" sandbox="allow-same-origin" src="/content">"#),
        "{page}"
    );
    assert!(!page.contains("allow-scripts"), "{page}");
    assert!(!page.contains("First text.") && page.contains("new WebSocket"));
    let (_, head, content) = http(&addr, "GET", "/content", &[], "");
    assert!(
        content.contains("data-wv-line=\"1\"") && content.contains("First text."),
        "{content}"
    );
    let csp = header(&head, "Content-Security-Policy").unwrap_or_default();
    assert!(
        csp.starts_with("default-src 'none'")
            && csp.contains("script-src 'none'")
            && csp.contains("object-src 'none'")
            && csp.contains("base-uri 'none'")
            && csp.contains("sandbox allow-same-origin")
            && !csp.contains("allow-scripts"),
        "{csp}"
    );

    let bad_key = format!(
        "GET /ws HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: c2hvcnQ=\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    let mut stream = TcpStream::connect(&addr).unwrap();
    stream.write_all(bad_key.as_bytes()).unwrap();
    let mut refused = String::new();
    stream.read_to_string(&mut refused).unwrap();
    assert!(refused.starts_with("HTTP/1.1 400"), "{refused}");

    let (_, refused) = upgrade(&addr, "https://evil.example");
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    let (mut socket, head) = upgrade(&addr, &format!("http://{addr}"));
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    assert!(head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));

    std::thread::sleep(Duration::from_millis(250));
    std::fs::write(&path, "# Hello\n\nSecond text, longer.\n").unwrap();
    let started = Instant::now();
    let (opcode, payload) = read_ws(&mut socket);
    assert_eq!(opcode, 1);
    let message: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(message["type"], "reload");
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(started.elapsed() < Duration::from_secs(5));
    }
    let (_, _, content) = http(&addr, "GET", "/content", &[], "");
    assert!(content.contains("Second text, longer."), "{content}");

    // A masked close frame gets a close frame back.
    socket
        .write_all(&[0x88, 0x82, 1, 2, 3, 4, 3 ^ 1, 232 ^ 2])
        .unwrap();
    assert_eq!(read_ws(&mut socket).0, 8);
}

#[test]
fn compat_mode_reads_the_words_as_input_files() {
    let work = Work::new("compat");
    for word in ["mcp", "lsp", "preview"] {
        let output = weavon(&work, &["--compat=pandoc-3.14", word])
            .stdin(Stdio::null())
            .output()
            .expect("weavon runs");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_ne!(output.status.code(), Some(0), "{word}");
        assert!(
            stderr.contains(word) && stderr.contains("does not exist"),
            "{word}: {stderr}"
        );
    }
}
