//! Server-sent events (`text/event-stream`) and the HTTP helpers of the
//! Streamable HTTP and preview servers: responses, the loopback `Host` and
//! `Origin` checks, and the bearer token check.

use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// The content type of an event stream.
pub const EVENT_STREAM: &str = "text/event-stream";

/// Returns one event. Each line of `data` becomes one `data:` field.
/// Both `\r\n`, `\n`, and standalone `\r` are treated as line breaks so
/// untrusted data can never forge SSE frame boundaries or headers.
pub fn event(name: Option<&str>, id: Option<&str>, data: &str) -> String {
    let mut out = String::with_capacity(data.len() + 32);
    for (field, value) in [("event", name), ("id", id)] {
        if let Some(value) = value.filter(|v| !v.contains(['\r', '\n'])) {
            out.push_str(&weavon_data::concat4(field, ": ", value, "\n"));
        }
    }
    let normalized = data.replace("\r\n", "\n");
    for line in normalized.split(['\n', '\r']) {
        out.push_str("data: ");
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out
}

/// Returns the reason phrase of a status code.
pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// Writes a complete response that closes the connection. A header value
/// with a line break is dropped.
///
/// # Errors
///
/// A write error of the stream.
pub fn write_response(
    out: &mut dyn Write,
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
        status,
        reason(status),
        body.len()
    );
    for (name, value) in headers {
        if !value.contains(['\r', '\n']) {
            head.push_str(&weavon_data::concat4(name, ": ", value, "\r\n"));
        }
    }
    head.push_str("\r\n");
    out.write_all(head.as_bytes())?;
    out.write_all(body)?;
    out.flush()
}

/// Writes the head of an open event stream.
///
/// # Errors
///
/// A write error of the stream.
pub fn write_stream_head(out: &mut dyn Write, headers: &[(&str, &str)]) -> io::Result<()> {
    let mut head = weavon_ast::join_text!(
        "HTTP/1.1 200 OK\r\nContent-Type: ",
        EVENT_STREAM,
        "\r\nCache-Control: no-store\r\nConnection: close\r\n"
    );
    for (name, value) in headers {
        if !value.contains(['\r', '\n']) {
            head.push_str(&weavon_data::concat4(name, ": ", value, "\r\n"));
        }
    }
    head.push_str("\r\n");
    out.write_all(head.as_bytes())?;
    out.flush()
}

/// Returns `true` when the host part of an authority (`host[:port]`) is
/// `localhost` or a loopback address.
pub fn is_loopback_authority(authority: &str) -> bool {
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Returns `true` for a browser `Origin` of a loopback server: `http://`
/// or `https://`, then `localhost`, a loopback IPv4 address or a bracketed
/// loopback IPv6 address, then an optional numeric port. User information,
/// a path, a query, a fragment and other bytes give `false`.
pub fn is_loopback_origin(origin: &str) -> bool {
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let (host_ok, port) = match rest.strip_prefix('[') {
        Some(inner) => match inner.split_once(']') {
            Some((host, port)) => (
                host.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback()),
                port,
            ),
            None => return false,
        },
        None => {
            let (host, port) = rest.split_at(rest.find(':').unwrap_or(rest.len()));
            let ok = host.eq_ignore_ascii_case("localhost")
                || host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback());
            (ok, port)
        }
    };
    let port_ok = port.is_empty()
        || port.strip_prefix(':').is_some_and(|digits| {
            (1..=5).contains(&digits.len())
                && digits.bytes().all(|b| b.is_ascii_digit())
                && digits.parse::<u16>().is_ok()
        });
    host_ok && port_ok
}

/// Checks the `Host` and `Origin` headers of a request to a loopback
/// server, against DNS rebinding and cross-site requests.
///
/// The `Host` must name a loopback host. A missing `Origin` (a client that
/// is not a browser) passes. More than one `Origin` fails. An `Origin` must
/// pass [`is_loopback_origin`].
pub fn local_request<'a>(host: Option<&str>, mut origins: impl Iterator<Item = &'a str>) -> bool {
    local_request_dyn(host, &mut origins)
}

#[inline(never)]
fn local_request_dyn(host: Option<&str>, origins: &mut dyn Iterator<Item = &str>) -> bool {
    let origin = origins.next();
    host.is_some_and(is_loopback_authority)
        && origins.next().is_none()
        && origin.is_none_or(is_loopback_origin)
}

/// Compares two byte strings in a time that does not depend on the
/// position of the first difference.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for (i, byte) in a.iter().enumerate() {
        diff |= usize::from(byte ^ b.get(i % b.len().max(1)).copied().unwrap_or(0));
    }
    diff == 0
}

/// Returns `true` when an `Authorization` header holds `Bearer <token>`.
pub fn bearer_matches(header: Option<&str>, token: &str) -> bool {
    header
        .filter(|value| {
            value
                .get(..7)
                .is_some_and(|s| s.eq_ignore_ascii_case("bearer "))
        })
        .and_then(|value| value.get(7..))
        .is_some_and(|given| constant_time_eq(given.trim().as_bytes(), token.as_bytes()))
}

/// The largest number of connections that a server handles at one time.
const MAX_CONNECTIONS: usize = 64;
/// The longest time that one write to a client can wait, so that a client
/// that stops reading cannot hold a worker.
pub(crate) const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// A running loopback server. Drop or [`ServeHandle::shutdown`] stops it.
#[derive(Debug)]
pub struct ServeHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ServeHandle {
    /// Returns the address on which the server listens.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stops the server and waits for its accept thread.
    pub fn shutdown(self) {}

    /// Waits until another thread stops the server.
    pub fn wait(mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ServeHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A connection handler of [`serve`].
pub(crate) type Handler = Arc<dyn Fn(TcpStream) + Send + Sync>;

struct ActiveSlot(Arc<AtomicUsize>);

impl Drop for ActiveSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Accepts connections until `stop` is set, and runs `handle` for each
/// one on a thread of its own, with at most 64 at one time.
pub(crate) fn serve(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    handle: Handler,
) -> io::Result<ServeHandle> {
    let addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let flag = Arc::clone(&stop);
    let active = Arc::new(AtomicUsize::new(0));
    let thread = crate::spawn_boxed(
        None,
        None,
        Box::new(move || {
            while !flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if !crate::try_increment_below(&active, MAX_CONNECTIONS) {
                            let _ = write_response(&mut stream, 503, &[], b"");
                            continue;
                        }
                        let slot = ActiveSlot(Arc::clone(&active));
                        if stream.set_nonblocking(false).is_err()
                            || stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err()
                        {
                            let _ = write_response(&mut stream, 503, &[], b"");
                            drop(slot);
                            continue;
                        }
                        let handle = Arc::clone(&handle);
                        let _ = crate::spawn_boxed(
                            Some("weavon-sse-conn".into()),
                            Some(8 << 20),
                            Box::new(move || {
                                let _slot = slot;
                                let _ =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        handle(stream);
                                    }));
                            }),
                        );
                    }
                    Err(_) => thread::sleep(Duration::from_millis(15)),
                }
            }
        }),
    )?;
    Ok(ServeHandle {
        addr,
        stop,
        thread: Some(thread),
    })
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn formats_events() {
        assert_eq!(
            event(Some("message"), Some("1"), "a\nb"),
            "event: message\nid: 1\ndata: a\ndata: b\n\n"
        );
        assert_eq!(event(Some("x\ny"), None, ""), "data: \n\n");
        let forged = event(Some("scroll"), None, "ok\r\revent: evil\rdata: x\r\ny");
        assert!(!forged.contains('\r'), "{forged:?}");
        assert_eq!(
            forged,
            "event: scroll\ndata: ok\ndata: \ndata: event: evil\ndata: data: x\ndata: y\n\n"
        );
    }

    #[test]
    fn checks_hosts_and_origins() {
        let check =
            |host: Option<&str>, origins: &[&str]| local_request(host, origins.iter().copied());
        assert!(check(Some("127.0.0.1:8080"), &[]));
        assert!(check(Some("localhost"), &["http://localhost:3000"]));
        assert!(check(Some("[::1]:9"), &["https://127.0.0.1"]));
        assert!(check(Some("localhost"), &["http://[::1]:80"]));
        assert!(!check(Some("evil.example:80"), &[]));
        assert!(!check(None, &[]));
        assert!(!check(Some("localhost"), &["https://evil.example"]));
        assert!(!check(Some("localhost"), &["null"]));
        assert!(!check(
            Some("localhost"),
            &["http://localhost.evil.example"]
        ));
        assert!(!check(
            Some("localhost"),
            &["http://localhost", "http://localhost"]
        ));
        for bad in [
            "http://localhost/",
            "http://localhost:80/x",
            "http://user@localhost",
            "http://localhost?x",
            "http://localhost#x",
            "http://localhost:",
            "http://localhost:99999",
            "http://localhost:+80",
            "http://127.0.0.1:80 ",
            "http://[::1",
            "http://[::2]",
            "ftp://localhost",
            "http://localhost:80@evil.example",
        ] {
            assert!(!is_loopback_origin(bad), "{bad}");
        }
    }

    #[test]
    fn compares_tokens() {
        assert!(bearer_matches(Some("Bearer secret"), "secret"));
        assert!(bearer_matches(Some("bearer secret "), "secret"));
        assert!(!bearer_matches(Some("Bearer secreT"), "secret"));
        assert!(!bearer_matches(Some("Bearer secrets"), "secret"));
        assert!(!bearer_matches(Some("Basic secret"), "secret"));
        assert!(!bearer_matches(None, "secret"));
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"a", b""));
    }

    #[test]
    fn writes_a_response() {
        let mut out = Vec::new();
        write_response(
            &mut out,
            401,
            &[("WWW-Authenticate", "Bearer"), ("X", "a\nb")],
            b"no",
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\n"));
        assert!(text.contains("WWW-Authenticate: Bearer\r\n"));
        assert!(!text.contains("X: "));
        assert!(text.ends_with("\r\n\r\nno"));
    }

    #[test]
    fn panicking_handler_releases_active_slot() {
        use std::io::Read;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let count = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        let handle = serve(
            listener,
            stop,
            Arc::new(move |mut stream| {
                let n = counter.fetch_add(1, Ordering::AcqRel);
                if n < MAX_CONNECTIONS + 2 {
                    panic!("simulated handler panic");
                }
                let _ = write_response(&mut stream, 200, &[], b"ok");
            }),
        )
        .unwrap();
        let addr = handle.local_addr();
        for _ in 0..MAX_CONNECTIONS + 2 {
            let mut s = TcpStream::connect(addr).unwrap();
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf);
        }
        // Wait briefly for the final panicking thread's Drop guard to release.
        let mut ok = false;
        for _ in 0..20 {
            let mut s = TcpStream::connect(addr).unwrap();
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            if resp.starts_with("HTTP/1.1 200 ") && resp.ends_with("ok") {
                ok = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(ok, "panics leaked active slots and starved later requests");
        handle.shutdown();
    }
}
