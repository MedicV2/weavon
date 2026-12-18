use std::env;
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use weavon_core::CancelToken;

use crate::channel::{self, RecvTimeoutError};

use crate::http::{Deadline, Request, Response};
use crate::routes::{self, Scope};
use crate::worker::Isolation;
use crate::{ServerConfig, ServerLimits};

const DEFAULT_CONTENT_TYPE: &str = "text/html; charset=utf-8";

/// Reads one Common Gateway Interface (CGI) request from the environment and
/// standard input. Writes its CGI response to standard output. The
/// conversion runs in this process.
///
/// Returns an I/O error if the conversion thread cannot start or the response cannot be written.
pub fn run_cgi() -> io::Result<()> {
    run_cgi_with_isolation(&Isolation::InProcess)
}

/// Runs [`run_cgi`] with `isolation`. With [`Isolation::Children`], the
/// conversion runs in a child process with the memory limit of a server
/// worker. A conversion over the limit gets `413`, and a conversion over the
/// time limit gets `503`.
///
/// Returns an I/O error if the conversion thread cannot start or the response cannot be written.
pub fn run_cgi_with_isolation(isolation: &Isolation) -> io::Result<()> {
    let timeout = number("PANDOC_SERVER_TIMEOUT").unwrap_or(ServerConfig::default().timeout_secs);
    let deadline = Deadline::new(Duration::from_secs(timeout));
    let method = env::var("REQUEST_METHOD").unwrap_or_default();
    let head = method == "HEAD";
    let preflight_headers = env::var_os("HTTP_ACCESS_CONTROL_REQUEST_HEADERS").is_some();

    let response = if timeout == 0 {
        Response::empty(503)
    } else {
        let program = match isolation {
            Isolation::InProcess => None,
            Isolation::Children(program) => Some(program.clone()),
        };
        let (send, receive) = channel::bounded(1);
        crate::spawn_boxed(
            Some("weavon-cgi".into()),
            Some(8 << 20),
            Box::new(move || {
                let _ = send.send(handle(method, deadline, program.as_deref()));
            }),
        )?;
        match receive.recv_timeout(deadline.remaining()) {
            Ok(response) => response,
            Err(RecvTimeoutError::Timeout) => Response::empty(503),
            Err(RecvTimeoutError::Disconnected) => Response::empty(500),
        }
    };
    write_response(&mut io::stdout().lock(), response, head, preflight_headers)
}

fn number(name: &str) -> Option<u64> {
    env::var(name).ok()?.trim().parse().ok()
}

fn handle(method: String, deadline: Deadline, program: Option<&Path>) -> Response {
    let limits = ServerLimits::default();
    let length = number("CONTENT_LENGTH").unwrap_or(0);
    if length > limits.max_body_bytes as u64 {
        return Response::empty(413);
    }
    let mut body = Vec::new();
    if io::stdin()
        .lock()
        .take(length)
        .read_to_end(&mut body)
        .is_err()
    {
        return Response::empty(400);
    }
    let path = env::var("PATH_INFO").unwrap_or_default();
    let path = weavon_data::concat2("/", path.strip_prefix('/').unwrap_or(&path));
    let query = env::var("QUERY_STRING").unwrap_or_default();
    let headers = [
        ("accept", "HTTP_ACCEPT"),
        ("content-type", "CONTENT_TYPE"),
        ("origin", "HTTP_ORIGIN"),
        (
            "access-control-request-method",
            "HTTP_ACCESS_CONTROL_REQUEST_METHOD",
        ),
        (
            "access-control-request-headers",
            "HTTP_ACCESS_CONTROL_REQUEST_HEADERS",
        ),
    ]
    .into_iter()
    .filter_map(|(name, variable)| Some((name.into(), env::var(variable).ok()?)))
    .collect();
    let request = Request {
        method,
        target: String::new(),
        headers,
        body,
        keep_alive: false,
        http_1_1: false,
    };
    if let Some(program) = program {
        return crate::pool::run_cgi_request(program, &request, &path, &query, deadline);
    }
    // The CGI service is always in compat mode.
    let scope = Scope {
        limits,
        deadline,
        cancel: CancelToken::new(),
        config: &crate::ServerConfig::default(),
    };
    routes::route_path(&request, &path, &query, &scope)
}

fn write_response(
    output: &mut impl Write,
    response: Response,
    head: bool,
    preflight_headers: bool,
) -> io::Result<()> {
    let mut header =
        weavon_ast::join_text!("Status: ", response.status, " ", response.reason(), "\n");
    let content_type = response
        .headers
        .iter()
        .find_map(|(name, value)| (*name == "Content-Type").then_some(value.as_ref()))
        .unwrap_or(DEFAULT_CONTENT_TYPE);
    header.push_str("Content-Type: ");
    header.push_str(content_type);
    header.push('\n');
    for (name, value) in &response.headers {
        if *name != "Content-Type" && (*name != "Access-Control-Allow-Headers" || preflight_headers)
        {
            header.push_str(name);
            header.push_str(": ");
            header.push_str(value);
            header.push('\n');
        }
    }
    header.push('\n');
    output.write_all(header.as_bytes())?;
    // The CGI route omits the body on a successful HEAD request.
    if !head || response.status != 200 {
        output.write_all(&response.body)?;
    }
    output.flush()
}
