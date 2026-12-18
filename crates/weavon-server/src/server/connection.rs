use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::Instant;
use weavon_ast::slicing::SliceExt as _;

use weavon_core::CancelToken;

use crate::channel::{self, Sender as SyncSender};
use crate::http::{Deadline, ReadError, Refusal, Request, RequestReader, Response, write_response};
use crate::metrics;
use crate::routes;
use crate::v1;

use super::{
    Connection, ConversionJob, DRAIN_BYTES, DRAIN_TIME, IDLE_FIRST_BYTE_TIMEOUT, KEEP_ALIVE_IDLE,
    MAX_REQUESTS_PER_CONNECTION, MIN_CONNECTION_LIFETIME, MIN_WRITE_TIME, Shared, Slot,
    WRITE_GRACE,
};

pub(super) fn run_conversion(
    job: ConversionJob,
    timed_out: u16,
    run: impl FnOnce(Request, Deadline, &CancelToken) -> Response,
) {
    let cancelled = || job.deadline.remaining().is_zero() || job.cancel.is_cancelled();
    let response = if cancelled() {
        Response::empty(timed_out)
    } else {
        let response = catch_unwind(AssertUnwindSafe(|| {
            run(job.request, job.deadline, &job.cancel)
        }))
        .unwrap_or_else(|_| Response::empty(500));
        if job.cancel.is_cancelled() {
            Response::empty(timed_out)
        } else {
            response
        }
    };
    let _ = job.response.send(response);
}

/// Returns the response for a failed request read. A `/v1/` request in
/// native mode gets a JSON error body.
fn read_error(status: u16, structured: bool) -> Response {
    if structured {
        v1::read_error(status)
    } else {
        Response::empty(status)
    }
}

/// Returns the `403 Forbidden` response to a refused request, with the
/// CORS headers of `request`.
fn refused(refusal: Refusal, request: &Request, structured: bool, shared: &Shared) -> Response {
    let mut response = match (refusal, structured) {
        (Refusal::Host, true) => v1::forbidden_host(),
        (Refusal::Origin, true) => v1::forbidden_origin(),
        (_, false) => Response::empty(403),
    };
    response.cors(shared.cors(request));
    response
}

/// Returns the `503 Service Unavailable` response when a server queue or
/// concurrency limit is full.
fn busy_response(structured: bool) -> Response {
    if structured {
        v1::busy()
    } else {
        let mut response = Response::with_body(
            503,
            "text/plain; charset=utf-8",
            "Server busy. Retry later.",
        );
        response.headers.push(("Retry-After".into(), "1".into()));
        response
    }
}

/// Fast-path handler for `/healthz` probes when the main connection pool is
/// saturated. Always closes the connection and refuses non-health requests.
pub(super) fn serve_health_connection(connection: Connection, shared: &Shared) {
    let Connection {
        stream,
        deadline,
        accepted,
        ..
    } = connection;
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let short = Deadline::new(deadline.timeout().min(IDLE_FIRST_BYTE_TIMEOUT));
    let conn_deadline = accepted + deadline.timeout().max(MIN_CONNECTION_LIFETIME);
    let _in_flight = shared.metrics.enter();
    let mut reader = RequestReader::new(&stream, short);
    let Ok(request) = reader.head(false) else {
        return;
    };
    let is_head = request.method == "HEAD";
    let structured = shared.compat.is_native() && v1::handles(&request.target);
    let response = match shared.refusal(&request) {
        Some(refusal) => Some(refused(refusal, &request, structured, shared)),
        None => metrics::route(
            &request,
            &shared.metrics,
            || shared.ready(),
            shared.cors(&request),
        ),
    };
    if let Some(response) = response {
        shared.metrics.respond(response.status);
        send(&stream, response, is_head, short, conn_deadline, false);
        return;
    }
    shared.metrics.reject();
    shared.metrics.respond(503);
    send(
        &stream,
        busy_response(structured),
        is_head,
        short,
        conn_deadline,
        false,
    );
}

/// Serves the requests of one connection. An `HTTP/1.1` client can send up
/// to [`MAX_REQUESTS_PER_CONNECTION`] requests on it, each with a new
/// deadline, with a wait of up to [`KEEP_ALIVE_IDLE`] between them. A
/// response keeps the connection open only with a keep-alive place
/// ([`Shared::reserve_keep_alive`]) and inside the lifetime of the
/// connection: the request timeout, at least [`MIN_CONNECTION_LIFETIME`].
pub(super) fn serve_connection(
    connection: Connection,
    shared: &Shared,
    jobs: &SyncSender<ConversionJob>,
) {
    let Connection {
        stream,
        deadline,
        accepted,
        first_byte,
    } = connection;
    let _active = shared.enter();
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let mut reader = RequestReader::new(&stream, deadline);
    if let Some(first_byte) = first_byte {
        let wait = first_byte.saturating_duration_since(Instant::now());
        if !reader.wait_for_request(wait, &shared.stopping) {
            if Instant::now() >= first_byte {
                let status = shared.timeout_status();
                shared.metrics.timeout();
                shared.metrics.respond(status);
                reject_timeout(&stream, status);
            }
            return;
        }
    }
    let base_timeout = deadline.timeout();
    let lifetime = base_timeout.max(MIN_CONNECTION_LIFETIME);
    let conn_deadline = accepted + lifetime;
    for served in 1..=MAX_REQUESTS_PER_CONNECTION {
        let now = Instant::now();
        let life_left = conn_deadline.saturating_duration_since(now);
        if served > 1 && life_left.is_zero() {
            let _ = stream.shutdown(Shutdown::Write);
            return;
        }
        let req_deadline = if served == 1 {
            deadline
        } else {
            let Some(req) = Deadline::until_from(now, (now + base_timeout).min(conn_deadline))
            else {
                let _ = stream.shutdown(Shutdown::Write);
                return;
            };
            req
        };
        reader.set_deadline(req_deadline);
        let permitted = served < MAX_REQUESTS_PER_CONNECTION && !life_left.is_zero();
        // A connection whose lifetime already expired before its very first
        // request starts (`served == 1`) is forced to `Connection: close` and
        // gets `WRITE_GRACE` to emit that single closing response. Every other
        // request and response is strictly capped by `conn_deadline`.
        let effective_conn_deadline = if served == 1 && life_left.is_zero() {
            now + WRITE_GRACE
        } else {
            conn_deadline
        };
        let mut place = None;
        if !serve_request(
            &stream,
            &mut reader,
            RequestBudgets {
                request: req_deadline,
                conn_deadline: effective_conn_deadline,
            },
            permitted,
            &mut place,
            shared,
            jobs,
        ) {
            return;
        }
        let idle = KEEP_ALIVE_IDLE
            .min(base_timeout)
            .min(conn_deadline.saturating_duration_since(Instant::now()));
        if idle.is_zero() || !reader.wait_for_request(idle, &shared.stopping) {
            let _ = stream.shutdown(Shutdown::Write);
            return;
        }
        drop(place);
    }
}

/// The per-request deadline and the hard connection lifetime cap.
#[derive(Clone, Copy)]
struct RequestBudgets {
    request: Deadline,
    conn_deadline: Instant,
}

/// Serves one request. Returns `true` when the response keeps the
/// connection open for a next request. With `permitted`, a keep-alive
/// request gets a keep-alive place in `place` when one is free; else the
/// response has `Connection: close`.
fn serve_request<'a>(
    stream: &TcpStream,
    reader: &mut RequestReader<'_>,
    budgets: RequestBudgets,
    permitted: bool,
    place: &mut Option<Slot<'a>>,
    shared: &'a Shared,
    jobs: &SyncSender<ConversionJob>,
) -> bool {
    let deadline = budgets.request;
    let conn_deadline = budgets.conn_deadline;
    let _in_flight = shared.metrics.enter();
    let native = shared.compat.is_native();
    let timed_out = shared.timeout_status();
    let respond = |status: u16| {
        if status == timed_out {
            shared.metrics.timeout();
        }
        shared.metrics.respond(status);
    };
    if deadline.remaining().is_zero() {
        respond(timed_out);
        send_timeout(stream, conn_deadline, timed_out);
        return false;
    }
    let mut request = match reader.head(shared.allow_inline_lua) {
        Ok(request) => request,
        Err(error) => {
            let status = match error {
                ReadError::NullTarget if shared.ui.is_some() => Some(404),
                _ => error.status(native),
            };
            if let Some(status) = status {
                respond(status);
                let response = if error == ReadError::LuaHeaderLimit {
                    v1::lua_header_too_large()
                } else {
                    Response::empty(status)
                };
                send(stream, response, false, deadline, conn_deadline, true);
            }
            return false;
        }
    };
    let is_head = request.method == "HEAD";
    let structured = native && v1::handles(&request.target);
    if let Some(refusal) = shared.refusal(&request) {
        respond(403);
        let response = refused(refusal, &request, structured, shared);
        send(stream, response, is_head, deadline, conn_deadline, true);
        return false;
    }
    request.body = match reader.body(&request, shared.limits.max_body_bytes) {
        Ok(body) => body,
        Err(error) => {
            if let Some(status) = error.status(native) {
                let mut response = read_error(status, structured);
                if status == 400 {
                    response.cors(shared.cors(&request));
                }
                respond(status);
                send(stream, response, is_head, deadline, conn_deadline, true);
            }
            return false;
        }
    };
    let keep_alive =
        request.keep_alive && permitted && !shared.stopping.load(Ordering::Acquire) && {
            *place = shared.reserve_keep_alive();
            place.is_some()
        };
    if native
        && let Some(response) = metrics::route(
            &request,
            &shared.metrics,
            || shared.ready(),
            shared.cors(&request),
        )
        .or_else(|| {
            shared.ui.as_ref()?.route(
                &request,
                shared.limits.max_response_bytes,
                shared.cors(&request),
            )
        })
    {
        respond(response.status);
        return send_reply(
            stream,
            response,
            is_head,
            deadline,
            conn_deadline,
            keep_alive,
        );
    }
    let counts_as_conversion = routes::is_conversion_request(&request, native);
    let cancel = CancelToken::new();
    let _registration = shared.jobs.register(&cancel);
    let (response, result) = channel::bounded(1);
    let job = ConversionJob {
        request,
        deadline,
        cancel: cancel.clone(),
        response,
    };
    let response = match jobs.try_send(job) {
        Ok(()) => match result.recv_timeout(deadline.remaining()) {
            Ok(response) => {
                if counts_as_conversion {
                    shared.metrics.convert();
                }
                // A job that stops in the queue or by a cancel gives an empty
                // timeout response, and a panic gives an empty 500. A `/v1/`
                // request always gets a JSON error body.
                if structured && response.status >= 400 && response.body.is_empty() {
                    read_error(response.status, structured)
                } else {
                    response
                }
            }
            Err(_) => {
                // Stop the conversion at its next check, so that the worker
                // does not run past the deadline.
                cancel.cancel();
                read_error(timed_out, structured)
            }
        },
        Err(_) => {
            shared.metrics.reject();
            shared.metrics.respond(503);
            send(
                stream,
                busy_response(structured),
                is_head,
                deadline,
                conn_deadline,
                false,
            );
            return false;
        }
    };
    respond(response.status);
    send_reply(
        stream,
        response,
        is_head,
        deadline,
        conn_deadline,
        keep_alive,
    )
}

/// Writes the response to a request whose body the server read in full.
/// With `keep_alive`, a response that is not 503 or 504 keeps the connection
/// open; returns `true` when the write succeeds and the connection stays open.
fn send_reply(
    stream: &TcpStream,
    response: Response,
    head: bool,
    deadline: Deadline,
    conn_deadline: Instant,
    keep_alive: bool,
) -> bool {
    if !keep_alive || matches!(response.status, 503 | 504) {
        send(stream, response, head, deadline, conn_deadline, false);
        return false;
    }
    let Some(write_limit) = write_deadline(deadline, conn_deadline) else {
        let _ = stream.shutdown(Shutdown::Write);
        return false;
    };
    write_response(stream, response, head, write_limit, true).is_ok()
}

/// Writes a response. A 503 or 504 response gets only a short write time.
pub(super) fn send(
    stream: &TcpStream,
    response: Response,
    head: bool,
    deadline: Deadline,
    conn_deadline: Instant,
    drain: bool,
) {
    let limit = if matches!(response.status, 503 | 504) {
        let now = Instant::now();
        let end = (now + WRITE_GRACE).min(conn_deadline);
        let Some(limit) = Deadline::until_from(now, end) else {
            let _ = stream.shutdown(Shutdown::Write);
            return;
        };
        limit
    } else {
        let Some(limit) = write_deadline(deadline, conn_deadline) else {
            let _ = stream.shutdown(Shutdown::Write);
            return;
        };
        limit
    };
    finish_response(stream, response, head, limit, drain);
}

/// Returns the time to write a response: the rest of the request time (with a
/// minimum allowance between `WRITE_GRACE` and `MIN_WRITE_TIME`), strictly
/// clamped to `conn_deadline` using a single clock sample so the write deadline
/// can never drift past `conn_deadline`. Returns `None` once `conn_deadline`
/// has passed.
pub(super) fn write_deadline(deadline: Deadline, conn_deadline: Instant) -> Option<Deadline> {
    let now = Instant::now();
    let floor = deadline.timeout().clamp(WRITE_GRACE, MIN_WRITE_TIME);
    let wanted = deadline
        .instant()
        .map_or(now + floor, |end| end.max(now + floor));
    Deadline::until_from(now, wanted.min(conn_deadline))
}

/// Rejects a connection when all connection workers are busy. The socket
/// stays non-blocking and gets one write attempt, so a slow peer cannot
/// stall the accept loop.
pub(super) fn reject_busy(mut stream: &TcpStream) {
    if stream.set_nonblocking(true).is_ok() {
        // Drain already-buffered request bytes so closing the socket does not
        // send TCP RST and discard the 503 response on BSD/macOS.
        let mut discard = [0_u8; 1024];
        for _ in 0..4 {
            if !matches!(stream.read(&mut discard), Ok(n) if n > 0) {
                break;
            }
        }
        let response = busy_response(false);
        let mut bytes = response.head().into_bytes();
        bytes.extend_from_slice(&response.body);
        let _ = stream.write(&bytes);
    }
    let _ = stream.shutdown(Shutdown::Write);
}

pub(super) fn reject_timeout(mut stream: &TcpStream, status: u16) {
    if stream.set_nonblocking(true).is_ok() {
        let _ = stream.write(Response::empty(status).head().as_bytes());
    }
    let _ = stream.shutdown(Shutdown::Write);
}

fn send_timeout(stream: &TcpStream, conn_deadline: Instant, status: u16) {
    let now = Instant::now();
    let end = (now + WRITE_GRACE).min(conn_deadline);
    let Some(limit) = Deadline::until_from(now, end) else {
        let _ = stream.shutdown(Shutdown::Write);
        return;
    };
    finish_response(stream, Response::empty(status), false, limit, true);
}

fn finish_response(
    stream: &TcpStream,
    response: Response,
    head: bool,
    deadline: Deadline,
    drain: bool,
) {
    let _ = write_response(stream, response, head, deadline, false);
    let _ = stream.shutdown(Shutdown::Write);
    if drain {
        drain_unread_body(stream);
    }
}

/// Reads and drops the rest of a request body after an error response, so
/// that the close of the socket does not reset the connection before the
/// client reads the response.
fn drain_unread_body(mut stream: &TcpStream) {
    let deadline = Deadline::new(DRAIN_TIME);
    let mut buffer = [0_u8; 8192];
    let mut bytes_left = DRAIN_BYTES;
    while bytes_left != 0 {
        let remaining = deadline.remaining();
        if remaining.is_zero() || stream.set_read_timeout(Some(remaining)).is_err() {
            break;
        }
        let chunk = bytes_left.min(buffer.len());
        match stream.read(buffer.at_mut(..chunk)) {
            Ok(0) | Err(_) => break,
            Ok(bytes) => bytes_left -= bytes,
        }
    }
}
