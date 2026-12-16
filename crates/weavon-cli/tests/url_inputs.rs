//! Cross-platform end-to-end tests for HTTP and HTTPS command-line inputs in
//! compatibility mode, native mode, sandbox mode, and server mode.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed command, socket, or temp file operation stops the test"
)]

mod child_stdin;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

// Minimal valid 1x1 PNG.
const TINY_PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, b'I', b'D', b'A', b'T', 0x08, 0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N',
    b'D', 0xae, 0x42, 0x60, 0x82,
];

fn curl_is_available() -> bool {
    Command::new("curl")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

struct Work(PathBuf);

impl Work {
    fn new(label: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weavon-url-inputs-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write_bytes(&self, rel: &str, bytes: &[u8]) {
        let full = self.path(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, bytes).expect("write bytes");
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Output {
    code: i32,
    stdout: Vec<u8>,
    stderr: String,
}

impl Output {
    fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

fn run(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(WEAVON);
    cmd.args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir.join("home"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Without SYSTEMROOT, Windows cannot start the socket library, so curl
    // cannot connect.
    #[cfg(windows)]
    for key in ["SYSTEMROOT", "WINDIR", "COMSPEC", "TEMP", "TMP"] {
        if let Some(val) = std::env::var_os(key) {
            cmd.env(key, val);
        }
    }
    let out = cmd.output().expect("run weavon");
    Output {
        code: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn native_eol(text: impl AsRef<str>) -> String {
    if cfg!(windows) {
        text.as_ref().replace('\n', "\r\n")
    } else {
        text.as_ref().to_owned()
    }
}

fn generate_docx(dir: &Path, text: &str) -> Vec<u8> {
    let out_path = dir.join("gen.docx");
    let mut child = Command::new(WEAVON)
        .args(["-f", "markdown", "-t", "docx", "-o"])
        .arg(&out_path)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn weavon for docx");
    child_stdin::write(child.stdin.take().expect("stdin"), text.as_bytes());
    let out = child.wait_with_output().expect("wait docx");
    assert!(
        out.status.success(),
        "generate docx failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    fs::read(&out_path).expect("read docx")
}

struct ParsedRequest {
    target: String,
    headers: BTreeMap<String, String>,
}

fn read_request(stream: &mut TcpStream) -> Option<ParsedRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > 65536 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let mut lines = text.lines();
    let first = lines.next()?;
    let target = first.split_whitespace().nth(1)?.to_owned();
    let mut headers = BTreeMap::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    Some(ParsedRequest { target, headers })
}

fn write_http(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    use std::fmt::Write as _;
    let mut head = format!("HTTP/1.1 {status}\r\n");
    let mut has_len = false;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length") {
            has_len = true;
        }
        let _ = write!(head, "{k}: {v}\r\n");
    }
    if !has_len {
        let _ = write!(head, "Content-Length: {}\r\n", body.len());
    }
    head.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes());
    if !body.is_empty() {
        let _ = stream.write_all(body);
    }
}

struct LocalServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LocalServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(ParsedRequest, &mut TcpStream) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handler = Arc::new(handler);
        let handle = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let handler = Arc::clone(&handler);
                thread::spawn(move || {
                    if let Some(req) = read_request(&mut stream) {
                        handler(req, &mut stream);
                    }
                });
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn port(&self) -> u16 {
        self.addr.port()
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn single_and_multi_url_inputs_compat_and_native() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("multi");
    work.write_bytes("a.md", b"# Local A\n\nfirst\n");
    work.write_bytes("c.md", b"# Local C\n\nthird\n");

    let server = LocalServer::start(|req, stream| match req.target.as_str() {
        "/hello.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"# Hello\n\nworld\n",
        ),
        "/mid.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"# Middle\n\nsecond\n",
        ),
        "/u2.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"# Second\n\nfrom url 2\n",
        ),
        _ => write_http(stream, "404 Not Found", &[], b"missing"),
    });

    let hello_url = format!("{}/hello.md", server.base());
    let mid_url = format!("{}/mid.md", server.base());
    let u2_url = format!("{}/u2.md", server.base());

    // Single URL in compat and native modes, with --verbose logging Fetching.
    for extra in [&["--compat=pandoc", "--verbose"][..], &["--verbose"][..]] {
        let mut args = extra.to_vec();
        args.extend(["-t", "html", &hello_url]);
        let out = run(&work.0, &args);
        assert_eq!(out.code, 0, "args={args:?} stderr={}", out.stderr);
        assert!(out.stdout_str().contains("<h1 id=\"hello\">Hello</h1>"));
        assert!(out.stderr.contains(&format!("[INFO] Fetching {hello_url}")));
    }

    // Local + URL + local.
    for extra in [&["--compat=pandoc"][..], &[][..]] {
        let mut args = extra.to_vec();
        args.extend(["-t", "html", "a.md", &mid_url, "c.md"]);
        let out = run(&work.0, &args);
        assert_eq!(out.code, 0, "args={args:?} stderr={}", out.stderr);
        let html = out.stdout_str();
        assert!(html.contains("first") && html.contains("second") && html.contains("third"));
    }

    // Two URLs.
    for extra in [&["--compat=pandoc"][..], &[][..]] {
        let mut args = extra.to_vec();
        args.extend(["-t", "html", &hello_url, &u2_url]);
        let out = run(&work.0, &args);
        assert_eq!(out.code, 0, "args={args:?} stderr={}", out.stderr);
        let html = out.stdout_str();
        assert!(html.contains("world") && html.contains("from url 2"));
    }
}

#[test]
fn redirects_errors_slow_untrusted_tls_and_oversized_body() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("errors");
    let server = LocalServer::start(|req, stream| match req.target.as_str() {
        "/redir1" => write_http(stream, "302 Found", &[("Location", "/redir2")], b""),
        "/redir2" => write_http(
            stream,
            "301 Moved Permanently",
            &[("Location", "/target.md")],
            b"",
        ),
        "/target.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"redirected ok\n",
        ),
        "/loop1" => write_http(stream, "302 Found", &[("Location", "/loop2")], b""),
        "/loop2" => write_http(stream, "302 Found", &[("Location", "/loop1")], b""),
        "/notfound" => write_http(stream, "404 Not Found", &[], b"nope"),
        "/err500" => write_http(stream, "500 Internal Server Error", &[], b"boom"),
        "/close" => {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        "/slow.md" => {
            thread::sleep(Duration::from_millis(150));
            write_http(
                stream,
                "200 OK",
                &[("Content-Type", "text/markdown; charset=utf-8")],
                b"slow ok\n",
            );
        }
        "/huge.md" => {
            // Advertises a 100 MB body (above the 64 MiB HTTP cap) without
            // buffering or writing it; curl rejects it via --max-filesize.
            write_http(
                stream,
                "200 OK",
                &[
                    ("Content-Type", "text/markdown; charset=utf-8"),
                    ("Content-Length", "104857600"),
                ],
                b"",
            );
        }
        _ => write_http(stream, "404 Not Found", &[], b""),
    });

    // Redirect chain succeeds.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-t",
            "html",
            &format!("{}/redir1", server.base()),
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert_eq!(out.stdout_str(), native_eol("<p>redirected ok</p>\n"));

    // Redirect loop stops with exit 61 and clear message.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-t",
            "html",
            &format!("{}/loop1", server.base()),
        ],
    );
    assert_eq!(out.code, 61, "stderr={}", out.stderr);
    assert!(
        out.stderr.to_ascii_lowercase().contains("redirect"),
        "stderr={}",
        out.stderr
    );

    // 404, 500, and closed connection fail with exit 61.
    for path in ["/notfound", "/err500", "/close"] {
        let out = run(
            &work.0,
            &[
                "--compat=pandoc",
                "-t",
                "html",
                &format!("{}{path}", server.base()),
            ],
        );
        assert_eq!(out.code, 61, "path={path} stderr={}", out.stderr);
    }

    // Slow answer succeeds.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-t",
            "html",
            &format!("{}/slow.md", server.base()),
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert_eq!(out.stdout_str(), native_eol("<p>slow ok</p>\n"));

    // HTTPS against a non-TLS / untrusted endpoint fails with exit 61.
    let https_url = format!("https://127.0.0.1:{}/target.md", server.port());
    let out = run(&work.0, &["--compat=pandoc", "-t", "html", &https_url]);
    assert_eq!(out.code, 61, "stderr={}", out.stderr);

    // Body exceeding the 64 MiB HTTP cap stops with exit 61.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-t",
            "html",
            &format!("{}/huge.md", server.base()),
        ],
    );
    assert_eq!(out.code, 61, "stderr={}", out.stderr);
}

#[test]
fn content_type_charset_format_deduction_and_query_fragment() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("charset");
    let server = LocalServer::start(|req, stream| match req.target.as_str() {
        "/" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/html; charset=utf-8")],
            b"<html><body><h1>Root</h1></body></html>",
        ),
        "/latin1" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/plain; charset=iso-8859-1")],
            b"caf\xe9\n",
        ),
        "/bad-utf8" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/plain; charset=utf-8")],
            b"bad \xff byte\n",
        ),
        "/cp1252" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/plain; charset=windows-1252")],
            b"hello\n",
        ),
        "/ct-html" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/html; charset=utf-8")],
            b"<p><em>hi</em></p>",
        ),
        "/as-md.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/html; charset=utf-8")],
            b"*star*\n",
        ),
        "/as-html.html" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"<p><strong>bold</strong></p>",
        ),
        target if target.starts_with("/query.md") => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            format!("wire={target}\n").as_bytes(),
        ),
        _ => write_http(stream, "404 Not Found", &[], b""),
    });

    // Root URL with and without trailing slash deduces HTML without warning.
    for root in [server.base(), format!("{}/", server.base())] {
        let out = run(&work.0, &["--compat=pandoc", "-t", "html", &root]);
        assert_eq!(out.code, 0, "root={root} stderr={}", out.stderr);
        assert!(out.stderr.is_empty(), "root={root} stderr={}", out.stderr);
        assert!(out.stdout_str().contains("Root"));
    }

    // ISO-8859-1 decodes Latin-1 cleanly with no UTF-8 fallback warning.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-f",
            "markdown",
            "-t",
            "html",
            &format!("{}/latin1", server.base()),
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert!(out.stderr.is_empty(), "stderr={}", out.stderr);
    assert_eq!(out.stdout_str(), native_eol("<p>café</p>\n"));

    // Explicit charset=utf-8 rejects invalid UTF-8 with exit 92.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-f",
            "markdown",
            "-t",
            "html",
            &format!("{}/bad-utf8", server.base()),
        ],
    );
    assert_eq!(out.code, 92, "stderr={}", out.stderr);

    // Unsupported charset fails with exit 94.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-f",
            "markdown",
            "-t",
            "html",
            &format!("{}/cp1252", server.base()),
        ],
    );
    assert_eq!(out.code, 94, "stderr={}", out.stderr);
    assert!(
        out.stderr.contains("Unsupported charset 'WINDOWS-1252'"),
        "stderr={}",
        out.stderr
    );

    // Compat ignores Content-Type for format deduction; native honors it.
    let ct_html = format!("{}/ct-html", server.base());
    let out = run(&work.0, &["--compat=pandoc", "-t", "html", &ct_html]);
    assert_eq!(out.code, 0);
    assert!(out.stderr.contains("Could not deduce format"));

    let out = run(&work.0, &["-t", "html", &ct_html]);
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert!(out.stdout_str().contains("<em>hi</em>"));

    // Extension wins over Content-Type in compat mode.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-t",
            "html",
            &format!("{}/as-md.md", server.base()),
        ],
    );
    assert_eq!(out.code, 0);
    assert_eq!(out.stdout_str(), native_eol("<p><em>star</em></p>\n"));

    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-t",
            "html",
            &format!("{}/as-html.html", server.base()),
        ],
    );
    assert_eq!(out.code, 0);
    assert_eq!(
        out.stdout_str(),
        native_eol("<p><strong>bold</strong></p>\n")
    );

    // Query stays on the wire; fragment is stripped; .md is deduced.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-t",
            "html",
            &format!("{}/query.md?k=v&x=1#section", server.base()),
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert!(out.stderr.is_empty(), "stderr={}", out.stderr);
    assert_eq!(
        out.stdout_str(),
        native_eol("<p>wire=/query.md?k=v&amp;x=1</p>\n")
    );
}

#[test]
fn binary_url_bodies_and_formats() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("binary");
    let docx_bytes = Arc::new(generate_docx(&work.0, "# From Docx\n\nhello docx\n"));
    let pdf_bytes: Arc<Vec<u8>> =
        Arc::new(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n1 0 obj\n<<>>\nendobj\n%%EOF\n".to_vec());
    let zip_bytes: Arc<Vec<u8>> = Arc::new(b"PK\x03\x04\x14\x00\x00\x00\x08\x00\xff\x00".to_vec());

    let docx_s = Arc::clone(&docx_bytes);
    let pdf_s = Arc::clone(&pdf_bytes);
    let zip_s = Arc::clone(&zip_bytes);
    let server = LocalServer::start(move |req, stream| match req.target.as_str() {
        "/doc.docx" => write_http(
            stream,
            "200 OK",
            &[(
                "Content-Type",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            )],
            &docx_s,
        ),
        "/doc.pdf" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "application/pdf")],
            &pdf_s,
        ),
        "/zip-no-ext" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "application/octet-stream")],
            &zip_s,
        ),
        "/zip-utf8" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/plain; charset=utf-8")],
            &zip_s,
        ),
        _ => write_http(stream, "404 Not Found", &[], b""),
    });

    let docx_url = format!("{}/doc.docx", server.base());
    let pdf_url = format!("{}/doc.pdf", server.base());
    let zip_url = format!("{}/zip-no-ext", server.base());
    let zip_utf8_url = format!("{}/zip-utf8", server.base());

    // DOCX URL works by extension and with -f docx.
    for args in [
        vec!["--compat=pandoc", "-t", "html", &docx_url],
        vec!["--compat=pandoc", "-f", "docx", "-t", "html", &docx_url],
        vec!["-f", "docx", "-t", "html", &docx_url],
    ] {
        let out = run(&work.0, &args);
        assert_eq!(out.code, 0, "args={args:?} stderr={}", out.stderr);
        assert!(out.stdout_str().contains("hello docx"));
    }

    // Binary URLs with a text reader fail with exit 95 and exact error message.
    for url in [&docx_url, &pdf_url] {
        let out = run(
            &work.0,
            &["--compat=pandoc", "-f", "markdown", "-t", "html", url],
        );
        assert_eq!(out.code, 95, "url={url} stderr={}", out.stderr);
        assert_eq!(
            out.stderr,
            format!("{}\n", weavon::input_not_text_error(url))
        );
    }

    // PDF URL auto-deduction fails as unknown input format (exit 21) in compat.
    let out = run(&work.0, &["--compat=pandoc", "-t", "html", &pdf_url]);
    assert_eq!(out.code, 21, "stderr={}", out.stderr);

    // Extensionless ZIP body without charset fails with exit 95 in compat.
    let out = run(&work.0, &["--compat=pandoc", "-t", "html", &zip_url]);
    assert_eq!(out.code, 95, "stderr={}", out.stderr);
    assert!(
        out.stderr
            .contains(&weavon::input_not_text_error(&zip_url).to_string()),
        "stderr={}",
        out.stderr
    );

    // ZIP body with explicit charset=utf-8 fails with strict UTF-8 exit 92.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "-f",
            "markdown",
            "-t",
            "html",
            &zip_utf8_url,
        ],
    );
    assert_eq!(out.code, 92, "stderr={}", out.stderr);
}

#[test]
fn mixed_url_inputs_refused() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("mixed");
    let docx_body = generate_docx(&work.0, "# Report\n");
    work.write_bytes("notes.md", b"# Text\n");
    let server = LocalServer::start(move |req, stream| match req.target.as_str() {
        "/notes.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown")],
            b"# Text\n",
        ),
        "/report.docx" => write_http(
            stream,
            "200 OK",
            &[(
                "Content-Type",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            )],
            &docx_body,
        ),
        _ => write_http(stream, "404 Not Found", &[], b""),
    });
    let md_url = format!("{}/notes.md", server.base());
    let docx_url = format!("{}/report.docx", server.base());
    let (md, docx) = (md_url.as_str(), docx_url.as_str());

    let unpack = "couldn't unpack docx container: \
                  Did not find end of central directory signature\n";
    let not_text = |source: &str| format!("{}\n", weavon::input_not_text_error(source));
    for mode in [&["--compat=pandoc"][..], &[][..]] {
        for (inputs, code, stderr) in [
            ([docx, "notes.md"], 63, unpack.to_owned()),
            ([docx, md], 63, unpack.to_owned()),
            (["notes.md", docx], 95, not_text(docx)),
            ([md, docx], 95, not_text(docx)),
            ([md, "gen.docx"], 95, not_text("gen.docx")),
        ] {
            let args = [mode, &inputs[..], &["-o", "out.html"]].concat();
            let out = run(&work.0, &args);
            assert_eq!(out.code, code, "{args:?}: {}", out.stderr);
            assert_eq!(out.stderr, stderr, "{args:?}");
            assert!(out.stdout.is_empty(), "{args:?}");
            assert!(!work.path("out.html").exists(), "{args:?}");
        }
    }
}

#[test]
fn request_headers_and_non_http_schemes() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("headers");
    let server = LocalServer::start(|req, stream| {
        let ua = req.headers.get("user-agent").cloned().unwrap_or_default();
        let x = req.headers.get("x-test").cloned().unwrap_or_default();
        let body = format!("ua={ua} x={x}\n");
        write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            body.as_bytes(),
        );
    });

    let url = format!("{}/hdr.md", server.base());

    // Default compat User-Agent and custom header.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "--request-header",
            "X-Test:abc",
            "-t",
            "html",
            &url,
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    let expected_ua = format!("pandoc/{}", weavon::PANDOC_VERSION);
    assert_eq!(
        out.stdout_str(),
        native_eol(format!("<p>ua={expected_ua} x=abc</p>\n"))
    );

    // Custom User-Agent overrides the default.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "--request-header",
            "User-Agent:CustomAgent/1.0",
            "-t",
            "html",
            &url,
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert_eq!(
        out.stdout_str(),
        native_eol("<p>ua=CustomAgent/1.0 x=</p>\n")
    );

    // file: and data: are treated as local file paths, not fetched (exit 1).
    for non_http in [
        "file:///tmp/weavon-nonexistent-file-url.md",
        "data:text/plain;base64,SGVsbG8=",
    ] {
        let out = run(&work.0, &["--compat=pandoc", "-t", "html", non_http]);
        assert_eq!(out.code, 1, "input={non_http} stderr={}", out.stderr);
    }
}

#[test]
fn sandbox_file_scope_extract_media_embed_and_resource_path() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("options");
    work.write_bytes("local_res/img/pic.png", b"NOT_REMOTE_PNG");

    let img_hits = Arc::new(AtomicUsize::new(0));
    let img_hits_s = Arc::clone(&img_hits);
    let server = LocalServer::start(move |req, stream| match req.target.as_str() {
        "/page.html" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/html; charset=utf-8")],
            b"<html><body><p>pic <img src=\"img/pic.png\" alt=\"p\"></p></body></html>",
        ),
        "/img/pic.png" => {
            img_hits_s.fetch_add(1, Ordering::SeqCst);
            write_http(stream, "200 OK", &[("Content-Type", "image/png")], TINY_PNG);
        }
        "/fs/a.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"# Intro\n\n[link](#intro)\n",
        ),
        "/fs/b.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"# Intro\n\n[link](#intro)\n",
        ),
        _ => write_http(stream, "404 Not Found", &[], b""),
    });

    let page_url = format!("{}/page.html", server.base());

    // --sandbox permits fetching CLI input URLs, but blocks secondary resources.
    let out = run(
        &work.0,
        &["--compat=pandoc", "--sandbox", "-t", "html", &page_url],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert!(out.stdout_str().contains("img/pic.png"));

    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "--sandbox",
            "--embed-resources",
            "--standalone",
            "-t",
            "html",
            &page_url,
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert!(!out.stdout_str().contains("data:image/png;base64,"));
    assert_eq!(
        img_hits.load(Ordering::SeqCst),
        0,
        "sandbox must not fetch secondary resources"
    );

    // Without --sandbox, --embed-resources resolves relative image against source_url.
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "--embed-resources",
            "--standalone",
            "--resource-path=local_res",
            "-t",
            "html",
            &page_url,
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    assert!(
        out.stdout_str()
            .contains("data:image/png;base64,iVBORw0KGgo"),
        "stdout={}",
        out.stdout_str()
    );
    assert!(img_hits.load(Ordering::SeqCst) >= 1);

    // --extract-media fetches the relative image against source_url into the media dir.
    let media_dir = work.path("media");
    let media_arg = format!("--extract-media={}", media_dir.display());
    let out = run(
        &work.0,
        &["--compat=pandoc", &media_arg, "-t", "html", &page_url],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    let extracted = media_dir.join("img").join("pic.png");
    assert_eq!(fs::read(&extracted).expect("extracted png"), TINY_PNG);

    // --file-scope scopes duplicate identifiers across URL inputs.
    let fs_a = format!("{}/fs/a.md", server.base());
    let fs_b = format!("{}/fs/b.md", server.base());
    let out = run(
        &work.0,
        &[
            "--compat=pandoc",
            "--file-scope",
            "-t",
            "html",
            &fs_a,
            &fs_b,
        ],
    );
    assert_eq!(out.code, 0, "stderr={}", out.stderr);
    let html = out.stdout_str();
    assert!(html.contains("__intro"), "stdout={html}");
}

#[cfg(feature = "server")]
#[test]
fn server_mode_refuses_local_network_urls() {
    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_hits_s = Arc::clone(&target_hits);
    let target = LocalServer::start(move |_req, stream| {
        target_hits_s.fetch_add(1, Ordering::SeqCst);
        write_http(stream, "200 OK", &[("Content-Type", "image/png")], TINY_PNG);
    });

    let config = weavon_server::ServerConfig {
        port: 0,
        timeout_secs: 5,
        bind_addr: "127.0.0.1".into(),
        ..weavon_server::ServerConfig::default()
    };
    let server = weavon_server::bind_server(&config).expect("bind weavon-server");

    for blocked_url in [
        format!("{}/secret.png", target.base()),
        "http://169.254.169.254/latest/meta-data/".to_owned(),
    ] {
        let body = format!(
            r#"{{"text":"<p><img src=\"{blocked_url}\"></p>","from":"html","to":"html","embed-resources":true}}"#
        );
        let req = format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let mut stream = TcpStream::connect(server.local_addr()).expect("connect server");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(req.as_bytes()).expect("write request");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read response");
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        assert!(
            resp.contains("Could not fetch resource"),
            "expected refusal warning in resp={resp}"
        );
        assert!(
            !resp.contains("data:image/png;base64,"),
            "server must not embed local target: {resp}"
        );
    }

    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "server must not contact local network address"
    );
}

#[test]
fn native_network_guard_blocks_all_paths_and_address_forms() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("native-ssrf");
    work.write_bytes("local.md", b"# Local\n\nlocal text\n");

    let b_hits = Arc::new(AtomicUsize::new(0));
    let b_hits_s = Arc::clone(&b_hits);
    let server_b = LocalServer::start(move |req, stream| {
        b_hits_s.fetch_add(1, Ordering::SeqCst);
        let body = format!("# Doc {}\n", req.target);
        write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            body.as_bytes(),
        );
    });
    let b_port = server_b.port();

    let server_a = LocalServer::start(move |req, stream| {
        if let Some(target) = req.target.strip_prefix("/redir?to=") {
            write_http(stream, "302 Found", &[("Location", target)], b"");
        } else {
            write_http(stream, "404 Not Found", &[], b"");
        }
    });

    // All 4 commands from the review + direct and redirected checks across all
    // 6 alternate local address forms plus cross-port 127.0.0.1 redirect.
    let targets = [
        format!("http://127.0.0.1:{b_port}/secret.md"),
        format!("http://2130706433:{b_port}/secret.md"),
        format!("http://0x7f000001:{b_port}/secret.md"),
        format!("http://0177.0.0.1:{b_port}/secret.md"),
        format!("http://[::ffff:127.0.0.1]:{b_port}/secret.md"),
        format!("http://127.0.0.1.:{b_port}/secret.md"),
        format!("http://localhost.:{b_port}/secret.md"),
    ];

    for (idx, target) in targets.iter().enumerate() {
        let redirected = format!("{}/redir?to={target}", server_a.base());
        let urls_to_check: Vec<&str> = if idx == 0 {
            // 127.0.0.1:B via redirect from A (cross-port).
            vec![redirected.as_str()]
        } else {
            // Alternate forms: both direct and via redirect from A.
            vec![target.as_str(), redirected.as_str()]
        };
        for url in urls_to_check {
            for args in [
                vec!["--compat=native", "-f", "markdown", url],
                vec!["--compat=native", url, "local.md"],
                vec!["--compat=native", "--sandbox", url],
                vec!["-f", "markdown", url],
                vec!["--compat=native", url],
            ] {
                let out = run(&work.0, &args);
                assert_eq!(out.code, 61, "args={args:?} stderr={}", out.stderr);
            }
        }
    }

    assert_eq!(
        b_hits.load(Ordering::SeqCst),
        0,
        "server B must receive 0 requests across all native paths and address forms"
    );
}

#[test]
fn whitespace_url_and_quoted_charset_match_pandoc() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("ws-charset");
    let server = LocalServer::start(|req, stream| match req.target.as_str() {
        "/quoted" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=\"utf-8\"")],
            b"# Quoted\n",
        ),
        _ => write_http(stream, "404 Not Found", &[], b""),
    });

    // Item 2: URL containing whitespace is treated as a missing local file (exit 1).
    let space_url = format!("{}/a b.md", server.base());
    let out = run(&work.0, &["--compat=pandoc-3.14", &space_url]);
    assert_eq!(out.code, 1, "stderr={}", out.stderr);
    // Windows refuses `:` in a file name, so the oracle there reports an invalid argument.
    let missing = if cfg!(windows) {
        "withBinaryFile: invalid argument (Invalid argument)"
    } else {
        "withBinaryFile: does not exist"
    };
    assert!(out.stderr.contains(missing), "stderr={}", out.stderr);

    // Item 3: Quoted charset fails with exit 94 in compat, succeeds in native.
    let quoted_url = format!("{}/quoted", server.base());
    let compat = run(
        &work.0,
        &["--compat=pandoc-3.14", "-t", "html", &quoted_url],
    );
    assert_eq!(compat.code, 94, "stderr={}", compat.stderr);
    assert!(
        compat.stderr.contains("Unsupported charset '\"UTF-8\"'"),
        "stderr={}",
        compat.stderr
    );

    let native = run(&work.0, &["--compat=native", "-t", "html", &quoted_url]);
    assert_eq!(native.code, 0, "stderr={}", native.stderr);
    assert!(native.stdout_str().contains("Quoted"));
}

#[test]
fn gzip_small_decodes_and_gzip_bomb_stops_at_limit() {
    if !curl_is_available() {
        return;
    }
    use flate2::Compression;
    use flate2::write::GzEncoder;

    let work = Work::new("gzip");
    let mut small_enc = GzEncoder::new(Vec::new(), Compression::default());
    small_enc.write_all(b"# gz\n").unwrap();
    let gz_small = Arc::new(small_enc.finish().unwrap());

    // 72 MiB of zeros compresses to ~72 KiB, exceeding the 64 MiB decoded cap.
    let mut bomb_enc = GzEncoder::new(Vec::new(), Compression::best());
    let zero_mb = vec![0u8; 1 << 20];
    for _ in 0..72 {
        bomb_enc.write_all(&zero_mb).unwrap();
    }
    let gz_bomb = Arc::new(bomb_enc.finish().unwrap());

    let seen_ae = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_ae_s = Arc::clone(&seen_ae);
    let gz_small_s = Arc::clone(&gz_small);
    let gz_bomb_s = Arc::clone(&gz_bomb);
    let server = LocalServer::start(move |req, stream| {
        if let Some(ae) = req.headers.get("accept-encoding") {
            seen_ae_s.lock().unwrap().push(ae.clone());
        }
        match req.target.as_str() {
            "/gzsmall" => write_http(
                stream,
                "200 OK",
                &[
                    ("Content-Type", "text/markdown"),
                    ("Content-Encoding", "gzip"),
                ],
                &gz_small_s,
            ),
            "/gzbomb" => write_http(
                stream,
                "200 OK",
                &[("Content-Type", "text/plain"), ("Content-Encoding", "gzip")],
                &gz_bomb_s,
            ),
            _ => write_http(stream, "404 Not Found", &[], b""),
        }
    });

    let small_url = format!("{}/gzsmall", server.base());
    for mode in ["--compat=pandoc-3.14", "--compat=native"] {
        let out = run(&work.0, &[mode, "-f", "markdown", "-t", "html", &small_url]);
        assert_eq!(out.code, 0, "mode={mode} stderr={}", out.stderr);
        assert!(out.stderr.is_empty(), "mode={mode} stderr={}", out.stderr);
        assert_eq!(out.stdout_str(), native_eol("<h1 id=\"gz\">gz</h1>\n"));
    }
    assert!(
        seen_ae.lock().unwrap().iter().any(|ae| ae.contains("gzip")),
        "expected Accept-Encoding: gzip"
    );

    // Gzip bomb stops at 64 MiB decoded cap in compat, native -f, and native single-URL clipper.
    let bomb_url = format!("{}/gzbomb", server.base());
    for args in [
        vec!["--compat=pandoc-3.14", "-f", "markdown", &bomb_url],
        vec!["--compat=native", "-f", "markdown", &bomb_url],
        vec!["--compat=native", &bomb_url],
    ] {
        let out = run(&work.0, &args);
        assert_eq!(out.code, 61, "args={args:?} stderr={}", out.stderr);
        assert!(
            out.stderr.contains("exceeds 67108864 bytes"),
            "args={args:?} stderr={}",
            out.stderr
        );
    }
}

#[test]
fn writers_resolve_relative_images_against_source_url() {
    if !curl_is_available() {
        return;
    }
    let work = Work::new("writers-img");
    let img_hits = Arc::new(AtomicUsize::new(0));
    let img_hits_s = Arc::clone(&img_hits);
    let server = LocalServer::start(move |req, stream| match req.target.as_str() {
        "/a.md" => write_http(
            stream,
            "200 OK",
            &[("Content-Type", "text/markdown; charset=utf-8")],
            b"# Doc\n\n![i](img.png)\n",
        ),
        "/img.png" => {
            img_hits_s.fetch_add(1, Ordering::SeqCst);
            write_http(stream, "200 OK", &[("Content-Type", "image/png")], TINY_PNG);
        }
        _ => write_http(stream, "404 Not Found", &[], b""),
    });

    let url = format!("{}/a.md", server.base());

    // Archive writers in compat mode: docx, odt, epub, pptx.
    for (fmt, out_file, needle) in [
        ("docx", "h.docx", b"word/media/".as_slice()),
        ("odt", "h.odt", b"Pictures/".as_slice()),
        ("epub", "h.epub", b"media/".as_slice()),
        ("pptx", "h.pptx", b"ppt/media/".as_slice()),
    ] {
        let before = img_hits.load(Ordering::SeqCst);
        let out_path = work.path(out_file);
        let out_str = out_path.to_str().unwrap();
        let out = run(
            &work.0,
            &["--compat=pandoc-3.14", &url, "-t", fmt, "-o", out_str],
        );
        assert_eq!(out.code, 0, "fmt={fmt} stderr={}", out.stderr);
        assert!(
            img_hits.load(Ordering::SeqCst) > before,
            "fmt={fmt}: server received 0 requests for img.png"
        );
        let bytes = fs::read(&out_path).expect("read archive");
        assert!(
            bytes.windows(needle.len()).any(|w| w == needle),
            "fmt={fmt}: archive missing media entry"
        );
    }

    // HTML --embed-resources in compat mode.
    let before = img_hits.load(Ordering::SeqCst);
    let html_out = run(
        &work.0,
        &[
            "--compat=pandoc-3.14",
            &url,
            "-t",
            "html",
            "--embed-resources",
            "--standalone",
        ],
    );
    assert_eq!(html_out.code, 0, "stderr={}", html_out.stderr);
    assert!(img_hits.load(Ordering::SeqCst) > before);
    assert!(html_out.stdout_str().contains("data:image/png;base64,"));

    // Embedded PDF in native mode.
    let before = img_hits.load(Ordering::SeqCst);
    let pdf_path = work.path("h.pdf");
    let pdf_out = run(
        &work.0,
        &[
            "--compat=native",
            "-f",
            "markdown",
            &url,
            "--pdf-engine=embedded",
            "-o",
            pdf_path.to_str().unwrap(),
        ],
    );
    assert_eq!(pdf_out.code, 0, "stderr={}", pdf_out.stderr);
    assert!(img_hits.load(Ordering::SeqCst) > before);
    let pdf_bytes = fs::read(&pdf_path).expect("read pdf");
    assert!(pdf_bytes.starts_with(b"%PDF-"));
    assert!(pdf_bytes.windows(6).any(|w| w == b"/Image"));
}

#[test]
fn ipv6_loopback_url_works_in_compat_and_native_mode() {
    if !curl_is_available() {
        return;
    }
    let Ok(listener) = TcpListener::bind("[::1]:0") else {
        return;
    };
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_s = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        for incoming in listener.incoming() {
            if stop_s.load(Ordering::Acquire) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            if stop_s.load(Ordering::Acquire) {
                break;
            }
            thread::spawn(move || {
                if read_request(&mut stream).is_some() {
                    write_http(
                        &mut stream,
                        "200 OK",
                        &[("Content-Type", "text/markdown; charset=utf-8")],
                        b"ipv6 ok\n",
                    );
                }
            });
        }
    });

    let work = Work::new("ipv6");
    let url = format!("http://[::1]:{port}/hello.md");
    for mode in ["--compat=pandoc-3.14", "--compat=native"] {
        let out = run(&work.0, &[mode, "-t", "html", &url]);
        assert_eq!(out.code, 0, "mode={mode} stderr={}", out.stderr);
        assert_eq!(out.stdout_str(), native_eol("<p>ipv6 ok</p>\n"));
    }

    stop.store(true, Ordering::Release);
    let _ = TcpStream::connect(format!("[::1]:{port}"));
    let _ = handle.join();
}
