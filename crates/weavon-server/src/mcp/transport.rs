//! The stdio and Streamable HTTP transports of the MCP server.

use std::io::{self, BufRead, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use weavon::Host as _;

use super::{MAX_SESSIONS, McpServer, ProtocolVersion, Response, SESSION_IDLE, too_large};
use crate::http::{Deadline, ReadError, Request, RequestReader};
use crate::rpc::{self, FrameReader, Framing};
use crate::sse::{self, ServeHandle};

/// Serves MCP over a byte stream until its end. The framing comes from the
/// first byte; each response uses the same framing. The stream is one
/// session. A tool call gets the results of the protocol version that the
/// last `initialize` request negotiated.
///
/// # Errors
///
/// A read or write error of the streams, or a bad header block. A frame
/// over [`McpConfig::max_frame`](super::McpConfig::max_frame) gets an error
/// reply, and the stream goes on.
pub fn serve_stream(
    server: &McpServer,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> io::Result<()> {
    let config = server.config();
    let mut reader = FrameReader::new(input, None).with_max_frame(config.max_frame());
    let mut version = ProtocolVersion::ASSUMED;
    loop {
        let reply = match reader.read_frame() {
            Ok(Some(frame)) => match server.respond(rpc::parse(&frame), frame.len(), version) {
                Ok(response) => {
                    version = response.negotiated.unwrap_or(version);
                    response.json
                }
                Err(refusal) => Some(refusal),
            },
            Ok(None) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                let limit = u64::try_from(config.max_frame()).unwrap_or(u64::MAX);
                let message = too_large("message", limit, config.max_input);
                Some(rpc::error("null", rpc::INVALID_REQUEST, &message))
            }
            Err(error) => return Err(error),
        };
        if let Some(reply) = reply {
            rpc::write_frame(out, reader.framing().unwrap_or(Framing::Lines), &reply)?;
        }
    }
}

/// Serves MCP on standard input and standard output. Messages for people
/// go to standard error only.
///
/// # Errors
///
/// See [`serve_stream`].
pub fn run_mcp_stdio(server: &McpServer) -> io::Result<()> {
    serve_stream(server, &mut io::stdin().lock(), &mut io::stdout().lock())
}

struct HttpState {
    server: McpServer,
    sessions: Mutex<Vec<Session>>,
}

type Refusal = (u16, &'static str);

const UNKNOWN_SESSION: Refusal = (404, "unknown session");

fn header_version(request: &Request) -> Result<Option<ProtocolVersion>, Refusal> {
    let mut values = request.headers("mcp-protocol-version");
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err((400, "more than one MCP-Protocol-Version header"));
    }
    ProtocolVersion::parse(value)
        .map(Some)
        .ok_or((400, "unsupported MCP-Protocol-Version"))
}

struct Session {
    id: String,
    last_request: Instant,
    version: ProtocolVersion,
}

/// Starts the Streamable HTTP transport on `addr` and serves `/mcp`.
///
/// # Errors
///
/// The bind error of the address.
pub fn bind_mcp_http(server: McpServer, addr: &str) -> io::Result<ServeHandle> {
    let listener = TcpListener::bind(addr)?;
    let state = Arc::new(HttpState {
        server,
        sessions: Mutex::new(Vec::new()),
    });
    sse::serve(
        listener,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |stream| serve_http(&state, &stream)),
    )
}

impl HttpState {
    fn sessions(&self) -> std::sync::MutexGuard<'_, Vec<Session>> {
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        sessions.retain(|session| session.last_request.elapsed() < SESSION_IDLE);
        sessions
    }

    fn touch_session(
        &self,
        id: Option<&str>,
        header: Option<ProtocolVersion>,
    ) -> Result<ProtocolVersion, Refusal> {
        let mut sessions = self.sessions();
        let session = id
            .and_then(|id| {
                sessions
                    .iter_mut()
                    .find(|session| sse::constant_time_eq(session.id.as_bytes(), id.as_bytes()))
            })
            .ok_or(UNKNOWN_SESSION)?;
        if header.is_some_and(|version| version != session.version) {
            return Err((
                400,
                "MCP-Protocol-Version does not match the negotiated session version",
            ));
        }
        session.last_request = Instant::now();
        Ok(session.version)
    }

    /// Starts a session, or returns `None` when the server has the largest
    /// number of live sessions.
    fn new_session(&self, version: ProtocolVersion) -> Option<String> {
        let mut sessions = self.sessions();
        if sessions.len() >= MAX_SESSIONS {
            return None;
        }
        let id = loop {
            let id: String = weavon::NativeHost
                .random_bytes(16)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if !sessions.iter().any(|session| session.id == id) {
                break id;
            }
        };
        sessions.push(Session {
            id: id.clone(),
            last_request: Instant::now(),
            version,
        });
        Some(id)
    }
}

fn serve_http(state: &HttpState, stream: &TcpStream) {
    let mut reader = RequestReader::new(stream, Deadline::new(Duration::from_secs(30)));
    let Ok(request) = reader.head(false) else {
        return;
    };
    let mut out = stream;
    let mut reply = |status: u16, headers: &[(&str, &str)], body: &[u8]| {
        let _ = sse::write_response(&mut out, status, headers, body);
    };
    if request.target.split('?').next() != Some("/mcp") {
        return reply(404, &[], b"");
    }
    if !sse::local_request(request.header("host"), request.headers("origin")) {
        return reply(403, &[], b"forbidden origin");
    }
    if let Some(token) = &state.server.config.token
        && !sse::bearer_matches(request.header("authorization"), token)
    {
        return reply(401, &[("WWW-Authenticate", "Bearer")], b"");
    }
    let header = match header_version(&request) {
        Ok(header) => header,
        Err((status, body)) => return reply(status, &[], body.as_bytes()),
    };
    let session = request.header("mcp-session-id");
    match request.method.as_str() {
        "POST" => {
            let config = state.server.config();
            let body = match reader.body(&request, config.max_frame()) {
                Ok(body) => body,
                Err(ReadError::BodyLimit) => {
                    let limit = u64::try_from(config.max_frame()).unwrap_or(u64::MAX);
                    let message = too_large("message", limit, config.max_input);
                    return reply(413, &[], message.as_bytes());
                }
                Err(_) => return reply(413, &[], b""),
            };
            // An `initialize` request is one message, never a batch.
            let parsed = rpc::parse(&body);
            let init = parsed.as_ref().is_ok_and(|tape| {
                let root = tape.root();
                root.is_object()
                    && root.lookup("method").and_then(|m| m.as_str()) == Some("initialize")
            });
            if !init && session.is_none() {
                return reply(400, &[], b"missing Mcp-Session-Id");
            }
            let version = if init {
                ProtocolVersion::ASSUMED
            } else {
                match state.touch_session(session, header) {
                    Ok(version) => version,
                    Err((status, body)) => return reply(status, &[], body.as_bytes()),
                }
            };
            if init && state.sessions().len() >= MAX_SESSIONS {
                return reply(503, &[("Retry-After", "60")], b"too many sessions");
            }
            let response = match state.server.respond(parsed, body.len(), version) {
                Ok(response) => response,
                Err(refusal) => {
                    return reply(
                        400,
                        &[("Content-Type", "application/json")],
                        refusal.as_bytes(),
                    );
                }
            };
            let Response {
                json: Some(json),
                negotiated,
            } = response
            else {
                return reply(202, &[], b"");
            };
            let id = if init && let Some(version) = negotiated {
                match state.new_session(version) {
                    Some(id) => Some(id),
                    None => return reply(503, &[("Retry-After", "60")], b"too many sessions"),
                }
            } else {
                None
            };
            let mut headers = vec![("Content-Type", "application/json")];
            if let Some(id) = &id {
                headers.push(("Mcp-Session-Id", id));
            }
            let accept = request.header("accept").unwrap_or("application/json");
            if accept.contains(sse::EVENT_STREAM) && !accept.contains("application/json") {
                headers[0].1 = sse::EVENT_STREAM;
                return reply(
                    200,
                    &headers,
                    sse::event(Some("message"), None, &json).as_bytes(),
                );
            }
            reply(200, &headers, json.as_bytes());
        }
        "DELETE" => match state.touch_session(session, header) {
            Ok(_) => {
                state
                    .sessions()
                    .retain(|live| Some(live.id.as_str()) != session);
                reply(200, &[], b"");
            }
            Err((status, body)) => reply(status, &[], body.as_bytes()),
        },
        // The server sends no requests of its own, so it has no GET stream.
        _ => reply(405, &[("Allow", "POST, DELETE")], b""),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::mcp::McpConfig;

    const VERSION: &str = "MCP-Protocol-Version";
    const CALL: &str = r##"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"fmt","arguments":{"input":"# A"}}}"##;

    fn state() -> HttpState {
        HttpState {
            server: McpServer::new(McpConfig::default()).unwrap(),
            sessions: Mutex::new(Vec::new()),
        }
    }

    fn send(
        state: &HttpState,
        method: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut request = format!(
            "{method} /mcp HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(body);
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(request.as_bytes()).unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        });
        let (stream, _) = listener.accept().unwrap();
        serve_http(state, &stream);
        drop(stream);
        let response = client.join().unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, head.to_owned(), body.to_owned())
    }

    fn initialize(state: &HttpState, version: &str) -> String {
        let init = format!(
            r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{"protocolVersion":"{version}"}}}}"#
        );
        let (status, head, body) = send(state, "POST", &[], &init);
        assert_eq!(status, 200, "{body}");
        head.lines()
            .find_map(|line| line.strip_prefix("Mcp-Session-Id: "))
            .unwrap()
            .to_owned()
    }

    fn last_request(state: &HttpState, id: &str) -> Instant {
        let sessions = state.sessions.lock().unwrap();
        sessions.iter().find(|s| s.id == id).unwrap().last_request
    }

    #[test]
    fn a_session_keeps_its_negotiated_version() {
        let state = state();
        for (version, structured) in [("2025-06-18", true), ("2025-03-26", false)] {
            let id = initialize(&state, version);
            let session = ("Mcp-Session-Id", id.as_str());
            for headers in [vec![session], vec![session, (VERSION, version)]] {
                let (status, _, body) = send(&state, "POST", &headers, CALL);
                assert_eq!(status, 200, "{body}");
                assert_eq!(body.contains("structuredContent"), structured, "{body}");
            }
        }
        let id = initialize(&state, "2025-06-18");
        let session = ("Mcp-Session-Id", id.as_str());
        let (status, _, body) = send(&state, "POST", &[session, (VERSION, "2025-03-26")], CALL);
        assert_eq!(
            (status, body.as_str()),
            (
                400,
                "MCP-Protocol-Version does not match the negotiated session version"
            )
        );
    }

    #[test]
    fn a_batch_gets_status_400_where_the_session_version_has_no_batches() {
        let state = state();
        let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let init = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
        let latest = initialize(&state, "2025-06-18");
        let older = initialize(&state, "2025-03-26");
        let cases = [
            (&latest, format!("[{ping},{ping}]"), 400, "has no batches"),
            (
                &older,
                format!("[{init},{ping}]"),
                400,
                "cannot be in a batch",
            ),
            (&older, format!("[{ping},{ping}]"), 200, r#""result":{}}]"#),
        ];
        for (id, batch, status, text) in cases {
            let (got, _, body) = send(&state, "POST", &[("Mcp-Session-Id", id)], &batch);
            assert_eq!(got, status, "{batch}: {body}");
            assert!(body.contains(text), "{batch}: {body}");
        }
    }

    #[test]
    fn each_method_refuses_a_bad_or_repeated_version_header() {
        let state = state();
        let id = initialize(&state, "2025-06-18");
        let session = ("Mcp-Session-Id", id.as_str());
        let init = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
        let refused = [
            ("POST", vec![session, (VERSION, "2099-01-01")], CALL),
            (
                "POST",
                vec![session, (VERSION, "2025-06-18"), (VERSION, "2099-01-01")],
                CALL,
            ),
            (
                "POST",
                vec![session, (VERSION, "2025-06-18"), (VERSION, "2025-06-18")],
                CALL,
            ),
            ("POST", vec![(VERSION, "2099-01-01")], init),
            ("DELETE", vec![session, (VERSION, "2099-01-01")], ""),
            (
                "POST",
                vec![("Mcp-Session-Id", "0"), (VERSION, "2099-01-01")],
                CALL,
            ),
        ];
        for (method, headers, body) in &refused {
            let (status, _, reply) = send(&state, method, headers, body);
            assert_eq!(status, 400, "{method} {headers:?}: {reply}");
        }
        assert_eq!(state.sessions().len(), 1);
        assert_eq!(send(&state, "POST", &[session], CALL).0, 200);
    }

    #[test]
    fn a_refused_request_does_not_renew_its_session() {
        let state = state();
        let id = initialize(&state, "2025-06-18");
        let session = ("Mcp-Session-Id", id.as_str());
        let Some(old) = Instant::now().checked_sub(Duration::from_secs(60)) else {
            return;
        };
        state.sessions.lock().unwrap()[0].last_request = old;
        for version in ["2099-01-01", "2025-03-26"] {
            let (status, _, body) = send(&state, "POST", &[session, (VERSION, version)], CALL);
            assert_eq!(status, 400, "{body}");
            assert_eq!(last_request(&state, &id), old, "{version}");
        }
        assert_eq!(send(&state, "POST", &[session], CALL).0, 200);
        assert!(last_request(&state, &id) > old);
    }

    #[test]
    fn sessions_expire_and_a_full_table_refuses_new_ones() {
        let state = state();
        let version = ProtocolVersion::LATEST;
        let ids: Vec<String> = (0..MAX_SESSIONS)
            .map(|_| state.new_session(version).unwrap())
            .collect();
        assert!(state.new_session(version).is_none());
        assert_eq!(state.touch_session(Some(&ids[0]), None), Ok(version));
        assert_eq!(state.touch_session(Some("0"), None), Err(UNKNOWN_SESSION));
        if let Some(old) = Instant::now().checked_sub(SESSION_IDLE) {
            state.sessions.lock().unwrap()[1].last_request = old;
            assert_eq!(
                state.touch_session(Some(&ids[1]), None),
                Err(UNKNOWN_SESSION)
            );
            assert!(state.new_session(version).is_some());
        }
    }
}
