use std::borrow::Cow;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use weavon::memory::{LimitOptions, MemoryLimit};
use weavon_core::{CancelToken, CompatMode};

use crate::http::{Deadline, Request, Response};
use crate::routes::{self, Scope};
use crate::worker::{self, Child, Decoder, Encoder, Job, Outcome, Reply};
use crate::{ServerConfig, ServerLimits, v1};

const KIND: &str = "http";

/// A child whose peak live heap passed this value during a request is
/// replaced, because the allocator keeps freed memory.
const REPLACE_AFTER_PEAK: u64 = 32 << 20;

const KILL_GRACE: Duration = Duration::from_millis(250);

pub(crate) struct HttpJob {
    config: ServerConfig,
    limits: ServerLimits,
}

impl HttpJob {
    pub(crate) fn new(settings: &[u8]) -> io::Result<Self> {
        let mut settings = Decoder(settings);
        let compat = if settings.flag()? {
            CompatMode::Native
        } else {
            CompatMode::Pandoc3_14
        };
        let allow_inline_lua_filters = settings.flag()?;
        let mut lua_filters = std::collections::BTreeMap::new();
        for _ in 0..settings.u64()? {
            let name = settings.str()?.to_owned();
            lua_filters.insert(name, settings.str()?.to_owned());
        }
        let mut cors_allow_origins = Vec::new();
        for _ in 0..settings.u64()? {
            cors_allow_origins.push(settings.str()?.to_owned());
        }
        let max_lua_instructions = settings.u64()?;
        let mut size =
            || -> io::Result<usize> { usize::try_from(settings.u64()?).map_err(io::Error::other) };
        let limits = ServerLimits {
            max_lua_instructions,
            max_body_bytes: size()?,
            max_response_bytes: size()?,
            max_lua_memory_bytes: size()?,
            max_lua_filter_bytes: size()?,
        };
        crate::convert::prepare().map_err(io::Error::other)?;
        Ok(Self {
            config: ServerConfig {
                compat,
                lua_filters,
                allow_inline_lua_filters,
                cors_allow_origins,
                ..ServerConfig::default()
            },
            limits,
        })
    }

    fn settings(config: &ServerConfig, limits: ServerLimits) -> Vec<u8> {
        let mut settings = Encoder::default();
        settings.flag(config.compat.is_native());
        settings.flag(config.allow_inline_lua_filters);
        settings.u64(config.lua_filters.len() as u64);
        for (name, source) in &config.lua_filters {
            settings.str(name);
            settings.str(source);
        }
        settings.u64(config.cors_allow_origins.len() as u64);
        for origin in &config.cors_allow_origins {
            settings.str(origin);
        }
        settings.u64(limits.max_lua_instructions);
        for size in [
            limits.max_body_bytes,
            limits.max_response_bytes,
            limits.max_lua_memory_bytes,
            limits.max_lua_filter_bytes,
        ] {
            settings.u64(size as u64);
        }
        settings.0
    }
}

impl Job for HttpJob {
    fn run(&mut self, payload: &[u8]) -> Reply {
        let Ok((request, path, query, time_left)) = decode_job(payload) else {
            return Reply {
                payload: encode_response(&Response::empty(500)),
                body: Vec::new(),
                last: false,
            };
        };
        let scope = Scope {
            limits: self.limits,
            deadline: Deadline::new(time_left),
            cancel: CancelToken::new(),
            config: &self.config,
        };
        let routed = catch_unwind(AssertUnwindSafe(|| {
            routes::route_path(&request, &path, &query, &scope)
        }));
        reply(routed, scope.deadline)
    }
}

fn reply(routed: std::thread::Result<Response>, deadline: Deadline) -> Reply {
    Reply {
        last: routed.is_err() || deadline.remaining().is_zero(),
        payload: encode_response(&routed.unwrap_or_else(|_| Response::empty(500))),
        body: Vec::new(),
    }
}

fn encode_job(request: &Request, path: &str, query: &str, time_left: Duration) -> Vec<u8> {
    let mut job = Encoder::default();
    job.u64(u64::try_from(time_left.as_millis()).unwrap_or(u64::MAX));
    job.str(&request.method);
    job.str(&request.target);
    job.str(path);
    job.str(query);
    job.u64(request.headers.len() as u64);
    for (name, value) in &request.headers {
        job.str(name);
        job.str(value);
    }
    job.bytes(&request.body);
    job.flag(request.keep_alive);
    job.flag(request.http_1_1);
    job.0
}

fn decode_job(payload: &[u8]) -> io::Result<(Request, String, String, Duration)> {
    let mut job = Decoder(payload);
    let time_left = Duration::from_millis(job.u64()?);
    let method = job.str()?.to_owned();
    let target = job.str()?.to_owned();
    let path = job.str()?.to_owned();
    let query = job.str()?.to_owned();
    let mut headers = Vec::new();
    for _ in 0..job.u64()? {
        let name = job.str()?.to_owned();
        headers.push((name, job.str()?.to_owned()));
    }
    let request = Request {
        method,
        target,
        headers,
        body: job.bytes()?.to_vec(),
        keep_alive: job.flag()?,
        http_1_1: job.flag()?,
    };
    Ok((request, path, query, time_left))
}

fn encode_response(response: &Response) -> Vec<u8> {
    let mut reply = Encoder::default();
    reply.u64(u64::from(response.status));
    reply.u64(response.headers.len() as u64);
    for (name, value) in &response.headers {
        reply.str(name);
        reply.str(value);
    }
    reply.bytes(&response.body);
    reply.0
}

fn decode_response(payload: &[u8]) -> io::Result<Response> {
    let mut reply = Decoder(payload);
    let status = u16::try_from(reply.u64()?).map_err(io::Error::other)?;
    let mut headers = Vec::new();
    for _ in 0..reply.u64()? {
        let name = Cow::Owned(reply.str()?.to_owned());
        headers.push((name, Cow::Owned(reply.str()?.to_owned())));
    }
    Ok(Response {
        status,
        headers,
        body: reply.bytes()?.to_vec(),
    })
}

pub(crate) struct Pool {
    program: PathBuf,
    limit: MemoryLimit,
    native: bool,
    settings: Vec<u8>,
    idle: Mutex<Vec<Child>>,
    busy: AtomicUsize,
}

impl Pool {
    pub(crate) fn start(
        program: &Path,
        limit: MemoryLimit,
        config: &ServerConfig,
        limits: ServerLimits,
        count: usize,
    ) -> io::Result<Self> {
        let settings = HttpJob::settings(config, limits);
        let idle = (0..count)
            .map(|_| Child::start(program, limit, KIND, &settings, limit.ceiling()))
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            program: program.to_owned(),
            limit,
            native: config.compat.is_native(),
            settings,
            idle: Mutex::new(idle),
            busy: AtomicUsize::new(0),
        })
    }

    pub(crate) fn ready_or_start_child(&self) -> bool {
        let Ok(mut idle) = self.idle.lock() else {
            return false;
        };
        idle.retain_mut(Child::is_running);
        if !idle.is_empty() || self.busy.load(Ordering::Acquire) > 0 {
            return true;
        }
        self.start_child().map(|child| idle.push(child)).is_ok()
    }

    fn start_child(&self) -> io::Result<Child> {
        Child::start(
            &self.program,
            self.limit,
            KIND,
            &self.settings,
            self.limit.ceiling(),
        )
        .inspect_err(|error| {
            worker::log(&weavon_ast::join_text!(
                "weavon: a conversion process did not start: ",
                error,
                "\n"
            ));
        })
    }

    pub(crate) fn run(
        &self,
        request: &Request,
        deadline: Deadline,
        cancel: &CancelToken,
        respond: impl FnOnce(Response),
    ) {
        let structured = self.native && v1::handles(&request.target);
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((&request.target, ""));
        let job = encode_job(request, path, query, deadline.remaining());
        if !worker::fits(self.limit, &[&job]) {
            respond(self.response(Outcome::MemoryStop, structured));
            return;
        }
        let taken = self.idle.lock().ok().and_then(|mut idle| {
            idle.retain_mut(Child::is_running);
            idle.pop()
        });
        let Some(mut child) = taken.map_or_else(|| self.start_child().ok(), Some) else {
            respond(error_response(500, structured));
            return;
        };
        self.busy.fetch_add(1, Ordering::AcqRel);
        let kill_at = deadline
            .instant()
            .and_then(|instant| instant.checked_add(KILL_GRACE));
        let outcome = child.run(&[&job], kill_at, &|| cancel.is_cancelled());
        let keeps_child = outcome.keeps_child(REPLACE_AFTER_PEAK);
        respond(self.response(outcome, structured));
        let next = if keeps_child {
            Some(child)
        } else {
            drop(child);
            self.start_child().ok()
        };
        if let (Some(next), Ok(mut idle)) = (next, self.idle.lock()) {
            idle.push(next);
        }
        self.busy.fetch_sub(1, Ordering::AcqRel);
    }

    fn response(&self, outcome: Outcome, structured: bool) -> Response {
        match outcome {
            Outcome::Reply { payload, .. } => {
                decode_response(&payload).unwrap_or_else(|_| error_response(500, structured))
            }
            Outcome::MemoryStop => {
                if self.native {
                    let hint = self.limit.message(LimitOptions::Memory);
                    worker::log(&weavon_ast::join_text!("weavon server: ", hint, "\n"));
                }
                memory_response(self.limit.message(LimitOptions::None), structured)
            }
            Outcome::Stopped => {
                error_response(crate::http::timeout_status(self.native), structured)
            }
            Outcome::Failed(_) => error_response(500, structured),
        }
    }
}

fn error_response(status: u16, structured: bool) -> Response {
    if structured {
        v1::read_error(status)
    } else {
        Response::empty(status)
    }
}

fn memory_response(message: String, structured: bool) -> Response {
    if structured {
        v1::memory_stop(message)
    } else {
        Response::with_body(413, "text/plain; charset=utf-8", message)
    }
}

pub(crate) fn run_cgi_request(
    program: &Path,
    request: &Request,
    path: &str,
    query: &str,
    deadline: Deadline,
) -> Response {
    let limits = ServerLimits::default();
    let limit = MemoryLimit::for_input(limits.max_body_bytes as u64);
    let settings = HttpJob::settings(&ServerConfig::default(), limits);
    let job = encode_job(request, path, query, deadline.remaining());
    let kill_at = deadline
        .instant()
        .and_then(|instant| instant.checked_add(KILL_GRACE));
    match crate::worker::run_once(
        program,
        limit,
        KIND,
        &settings,
        &[&job],
        kill_at,
        limit.ceiling(),
    ) {
        Outcome::Reply { payload, .. } => {
            decode_response(&payload).unwrap_or_else(|_| Response::empty(500))
        }
        Outcome::MemoryStop => memory_response(limit.message(LimitOptions::None), false),
        Outcome::Stopped => Response::empty(503),
        Outcome::Failed(message) => {
            worker::log(&weavon_ast::join_text!("weavon: ", message, "\n"));
            Response::empty(500)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_and_a_response_come_back_from_their_frames() {
        let request = Request {
            method: "POST".into(),
            target: "/v1/convert?to=html".into(),
            headers: vec![("content-type".into(), "text/markdown".into())],
            body: b"# Title".to_vec(),
            keep_alive: true,
            http_1_1: true,
        };
        let job = encode_job(&request, "/v1/convert", "to=html", Duration::from_secs(3));
        let (back, path, query, time_left) = decode_job(&job).unwrap();
        assert_eq!(
            (back.method.as_str(), back.target.as_str()),
            ("POST", "/v1/convert?to=html")
        );
        assert_eq!((path.as_str(), query.as_str()), ("/v1/convert", "to=html"));
        assert_eq!(back.headers, request.headers);
        assert_eq!(back.body, request.body);
        assert!(back.keep_alive && back.http_1_1);
        assert_eq!(time_left, Duration::from_secs(3));

        let mut response = Response::with_body(200, "text/html", "<h1>Title</h1>");
        response.cors(crate::http::Cors {
            origin: Some(crate::http::AllowedOrigin::Wildcard),
            vary: false,
        });
        let back = decode_response(&encode_response(&response)).unwrap();
        assert_eq!(back.status, 200);
        assert_eq!(back.headers, response.headers);
        assert_eq!(back.body, response.body);
    }

    #[test]
    fn a_panic_or_a_passed_deadline_ends_the_child_after_its_reply() {
        let open = Deadline::new(Duration::from_secs(60));
        let passed = Deadline::new(Duration::ZERO);
        let ok = || Ok(Response::empty(200));
        assert!(!reply(ok(), open).last);
        assert!(reply(ok(), passed).last);
        let panic = reply(Err(Box::new("a panic")), open);
        assert!(panic.last);
        assert_eq!(decode_response(&panic.payload).unwrap().status, 500);
    }

    #[test]
    fn the_settings_of_a_native_server_come_back_in_the_child() {
        let mut config = ServerConfig::default().with_compat(CompatMode::Native);
        config.allow_inline_lua_filters = true;
        config
            .lua_filters
            .insert("upper".into(), "return {}".into());
        config.cors_allow_origins = vec!["https://app.example".into()];
        let limits = ServerLimits {
            max_body_bytes: 7,
            ..ServerLimits::default()
        };
        let job = HttpJob::new(&HttpJob::settings(&config, limits)).unwrap();
        assert_eq!(job.config.compat, CompatMode::Native);
        assert!(job.config.allow_inline_lua_filters);
        assert_eq!(job.config.lua_filters, config.lua_filters);
        assert_eq!(job.config.cors_allow_origins, config.cors_allow_origins);
        assert_eq!(job.limits, limits);
    }
}
