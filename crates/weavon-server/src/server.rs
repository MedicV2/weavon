use std::collections::VecDeque;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use weavon_ast::slicing::CopyExt as _;
use weavon_ast::slicing::SliceExt as _;

use weavon::memory::MemoryLimit;
use weavon_core::{CancelToken, CompatMode, Error, Result};

use crate::channel::{self, Receiver, RecvTimeoutError, Sender as SyncSender, TrySendError};

use crate::http::{self, Cors, Deadline, Refusal, Request, Response};
use crate::metrics::{ActiveJobs, ServerMetrics};
use crate::pool::Pool;
use crate::routes::{self, Scope};
use crate::worker::Isolation;
use crate::{ServerConfig, ServerLimits, v1};

mod connection;

use connection::{
    reject_busy, reject_timeout, run_conversion, serve_connection, serve_health_connection,
};
#[cfg(test)]
use connection::{send, write_deadline};

const CONNECTION_WORKERS: usize = 64;
const HEALTH_WORKERS: usize = 4;
const HEALTH_PROBE_WORKERS: usize = 2;
const MAX_PENDING_IDLE: usize = 1024;
const IDLE_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(2);
const PENDING_POLL_INTERVAL: Duration = Duration::from_millis(2);
const MIN_WRITE_TIME: Duration = Duration::from_secs(5);
const CONVERSION_WORKERS: usize = 4;
const WRITE_GRACE: Duration = Duration::from_millis(100);
const DRAIN_BYTES: usize = 64 << 20;
const DRAIN_TIME: Duration = Duration::from_secs(1);
const WAKE_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_PREPARATION_WAIT: Duration = Duration::from_secs(5);
/// The largest number of requests on one persistent connection (`I-SERVER-02`).
const MAX_REQUESTS_PER_CONNECTION: usize = 64;
/// The longest wait for a next request on a persistent connection. The
/// request timeout of the server also limits it.
const KEEP_ALIVE_IDLE: Duration = Duration::from_secs(5);
/// The largest number of persistent connections that keep a connection
/// worker for a next request. Each other response closes its connection.
const MAX_KEEP_ALIVE: usize = CONNECTION_WORKERS / 4;
/// A response keeps its connection open only while fewer connections than
/// this have a connection worker.
const MAX_ACTIVE_FOR_KEEP_ALIVE: usize = CONNECTION_WORKERS / 2;
/// The longest time from the accept to the last response of a persistent
/// connection, when the request timeout is shorter.
const MIN_CONNECTION_LIFETIME: Duration = Duration::from_secs(30);

/// A listening server that stops and joins its workers on shutdown or drop.
pub struct ServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    result: Arc<Mutex<Option<io::Result<()>>>>,
    task: Option<JoinHandle<()>>,
}

impl ServerHandle {
    /// Returns the address on which the server listens.
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stops accepting connections and waits for accepted requests to finish.
    pub fn shutdown(mut self) -> io::Result<()> {
        self.join()
    }

    fn join(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            wake(self.addr);
            task.join()
                .map_err(|_| io::Error::other("The server thread stopped unexpectedly."))?;
            if let Some(res) = self.result.lock().unwrap_or_else(|e| e.into_inner()).take() {
                res?;
            }
        }
        Ok(())
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        let _ = self.join();
    }
}

/// Connects to the listener at `addr`, so that a blocked accept returns and
/// the accept loop reads its stop flag.
fn wake(addr: SocketAddr) {
    let ip = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    let _ = TcpStream::connect_timeout(&SocketAddr::new(ip, addr.port()), WAKE_TIMEOUT);
}

/// Starts a server in the background with the default resource limits.
pub fn bind_server(config: &ServerConfig) -> io::Result<ServerHandle> {
    bind_server_with_limits(config, ServerLimits::default())
}

/// Starts a server in the background with the specified resource limits.
pub fn bind_server_with_limits(
    config: &ServerConfig,
    limits: ServerLimits,
) -> io::Result<ServerHandle> {
    let listener = listen(config)?;
    let addr = listener.local_addr()?;
    let timeout = Duration::from_secs(config.timeout_secs);
    let service = Service::new(limits, timeout, config, addr.ip().is_loopback())?;
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    let result = Arc::new(Mutex::new(None));
    let out = Arc::clone(&result);
    let task = crate::spawn_boxed(
        Some("weavon-server".into()),
        None,
        Box::new(move || {
            let res = service.accept(listener, timeout, &signal);
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
        }),
    )?;
    Ok(ServerHandle {
        addr,
        stop,
        result,
        task: Some(task),
    })
}

/// Listens for HTTP requests and writes the startup line to standard error.
///
/// Returns if the listener or a server setup operation fails.
pub fn run_server(config: &ServerConfig) -> Result<()> {
    run(config).map_err(|error| Error::App(error.to_string().into()))
}

fn run(config: &ServerConfig) -> io::Result<()> {
    let listener = listen(config)?;
    let timeout = Duration::from_secs(config.timeout_secs);
    let loopback = listener.local_addr()?.ip().is_loopback();
    let service = Service::new(ServerLimits::default(), timeout, config, loopback)?;
    {
        let mut stderr = io::stderr().lock();
        let address = listener.local_addr()?;
        // Pandoc names only the port. Native mode also names the address,
        // because it does not listen on each network interface.
        if config.compat.is_native() {
            writeln!(stderr, "Starting server on {address}...")?;
        } else {
            writeln!(stderr, "Starting server on port {}...", address.port())?;
        }
        stderr.flush()?;
    }
    service.accept(listener, timeout, &AtomicBool::new(false))
}

fn listen(config: &ServerConfig) -> io::Result<TcpListener> {
    TcpListener::bind((config.bind_addr.as_str(), config.port))
}

/// The state that the workers of one server share.
struct Shared {
    limits: ServerLimits,
    compat: CompatMode,
    allow_inline_lua: bool,
    ui: Option<routes::ui::Directory>,
    cors_allow_origins: Vec<String>,
    /// Set when the server listens on a loopback address.
    loopback: bool,
    metrics: ServerMetrics,
    jobs: ActiveJobs,
    /// Set when the server stops: an idle persistent connection closes.
    stopping: AtomicBool,
    /// The connections that have a connection worker.
    active: AtomicUsize,
    /// The connections that keep their worker for a next request.
    keep_alive: AtomicUsize,
    pool: Option<Arc<Pool>>,
}

impl Shared {
    fn new(
        limits: ServerLimits,
        config: &ServerConfig,
        pool: Option<Arc<Pool>>,
        loopback: bool,
    ) -> io::Result<Self> {
        Ok(Self {
            limits,
            ui: config
                .ui
                .as_deref()
                .filter(|_| config.compat.is_native())
                .map(routes::ui::Directory::open)
                .transpose()?,
            compat: config.compat,
            allow_inline_lua: config.compat.is_native() && config.allow_inline_lua_filters,
            cors_allow_origins: config.cors_allow_origins.clone(),
            loopback,
            metrics: ServerMetrics::default(),
            jobs: ActiveJobs::default(),
            stopping: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            keep_alive: AtomicUsize::new(0),
            pool,
        })
    }

    fn cors(&self, request: &Request) -> Cors<'_> {
        crate::http::cors(request, self.compat, &self.cors_allow_origins)
    }

    /// Returns the reason to refuse `request` before its body. Compat mode
    /// refuses no request.
    fn refusal(&self, request: &Request) -> Option<Refusal> {
        if !self.compat.is_native() {
            return None;
        }
        match crate::http::refusal(request, &self.cors_allow_origins, self.loopback) {
            Some(Refusal::Origin) if self.ui.is_some() && routes::ui::same_origin(request) => None,
            refusal => refusal,
        }
    }

    fn timeout_status(&self) -> u16 {
        http::timeout_status(self.compat.is_native())
    }

    fn ready(&self) -> bool {
        self.pool
            .as_ref()
            .is_none_or(|pool| pool.ready_or_start_child())
    }

    /// Counts one connection that has a worker, until the guard drops.
    fn enter(&self) -> Slot<'_> {
        self.active.fetch_add(1, Ordering::AcqRel);
        Slot(&self.active)
    }

    /// Gives a persistent connection one of the [`MAX_KEEP_ALIVE`] places,
    /// while fewer than [`MAX_ACTIVE_FOR_KEEP_ALIVE`] connections have a
    /// worker. `None` means that the response closes the connection, so
    /// that idle connections cannot hold all workers.
    fn reserve_keep_alive(&self) -> Option<Slot<'_>> {
        if self.active.load(Ordering::Acquire) >= MAX_ACTIVE_FOR_KEEP_ALIVE {
            return None;
        }
        crate::try_increment_below(&self.keep_alive, MAX_KEEP_ALIVE).then(|| Slot(&self.keep_alive))
    }
}

/// One count of a counter of [`Shared`]; the drop gives it back.
struct Slot<'a>(&'a AtomicUsize);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Service {
    shared: Arc<Shared>,
    connections: Workers<Connection>,
    health: Option<Workers<Connection>>,
    health_probe: Option<Workers<HealthProbe>>,
    _conversions: Workers<ConversionJob>,
    _preparation: Option<Preparation>,
}

impl Service {
    fn new(
        limits: ServerLimits,
        timeout: Duration,
        config: &ServerConfig,
        loopback: bool,
    ) -> io::Result<Self> {
        config.validate_cors_origins()?;
        let limits = v1::lua_limits(limits, config)?;
        let pool = match &config.isolation {
            Isolation::InProcess => None,
            Isolation::Children(program) => {
                let limit = config
                    .max_memory
                    .unwrap_or_else(|| MemoryLimit::for_input(limits.max_body_bytes as u64));
                let pool = Pool::start(program, limit, config, limits, CONVERSION_WORKERS)?;
                Some(Arc::new(pool))
            }
        };
        let shared = Arc::new(Shared::new(limits, config, pool.clone(), loopback)?);
        let is_native = config.compat.is_native();
        let timed_out = http::timeout_status(is_native);
        let (conversions, preparation) = match pool {
            None => {
                let preparation = Preparation::start(timeout)?;
                let config = config.clone();
                let conversions = Workers::start(
                    "weavon-conversion",
                    CONVERSION_WORKERS,
                    8 << 20,
                    move |job| {
                        run_conversion(job, timed_out, |request, deadline, cancel| {
                            let scope = Scope {
                                limits,
                                deadline,
                                cancel: cancel.clone(),
                                config: &config,
                            };
                            routes::route(request, &scope)
                        })
                    },
                )?;
                (conversions, preparation)
            }
            Some(pool) => {
                let conversions = Workers::start(
                    "weavon-conversion",
                    CONVERSION_WORKERS,
                    256 << 10,
                    move |job: ConversionJob| {
                        if job.deadline.remaining().is_zero() || job.cancel.is_cancelled() {
                            let _ = job.response.send(Response::empty(timed_out));
                            return;
                        }
                        pool.run(&job.request, job.deadline, &job.cancel, |response| {
                            let _ = job.response.send(response);
                        });
                    },
                )?;
                (conversions, None)
            }
        };
        let jobs = conversions.sender()?.clone();
        let state = Arc::clone(&shared);
        let connections = Workers::start(
            "weavon-connection",
            CONNECTION_WORKERS,
            256 << 10,
            move |connection| {
                serve_connection(connection, &state, &jobs);
            },
        )?;
        let health = if is_native {
            let state = Arc::clone(&shared);
            Some(Workers::start(
                "weavon-health",
                HEALTH_WORKERS,
                128 << 10,
                move |connection| {
                    serve_health_connection(connection, &state);
                },
            )?)
        } else {
            None
        };
        let health_probe = if is_native {
            let state = Arc::clone(&shared);
            Some(Workers::start(
                "weavon-health-probe",
                HEALTH_PROBE_WORKERS,
                128 << 10,
                move |probe| {
                    serve_health_probe(probe, &state);
                },
            )?)
        } else {
            None
        };
        Ok(Self {
            shared,
            connections,
            health,
            health_probe,
            _conversions: conversions,
            _preparation: preparation,
        })
    }

    /// Accepts connections until `stop` is set or the listener fails. Then
    /// cancels each running job, so that the workers stop soon.
    fn accept(self, listener: TcpListener, timeout: Duration, stop: &AtomicBool) -> io::Result<()> {
        let result = self.accept_until(&listener, timeout, stop);
        self.shared.stopping.store(true, Ordering::Release);
        self.shared.jobs.cancel_all();
        result
    }

    fn dispatch_ready(
        &self,
        connection: Connection,
        prefix: &[u8],
        connections: &SyncSender<Connection>,
    ) -> io::Result<()> {
        match connections.try_send(connection) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(connection)) => {
                if self.shared.compat.is_native() {
                    if is_healthz_probe(prefix) {
                        if let Some(health) = &self.health
                            && let Ok(sender) = health.sender()
                        {
                            match sender.try_send(connection) {
                                Ok(()) => return Ok(()),
                                Err(TrySendError::Full(connection))
                                | Err(TrySendError::Disconnected(connection)) => {
                                    self.shared.metrics.reject();
                                    self.shared.metrics.respond(503);
                                    reject_busy(&connection.stream);
                                    return Ok(());
                                }
                            }
                        }
                    } else if could_be_healthz_probe(prefix)
                        && let Some(health_probe) = &self.health_probe
                        && let Ok(sender) = health_probe.sender()
                    {
                        let mut initial = [0_u8; 32];
                        let initial_len = prefix.len().min(initial.len());
                        initial
                            .at_mut(..initial_len)
                            .copy_all(&prefix[..initial_len]);
                        let probe = HealthProbe {
                            connection,
                            initial,
                            initial_len,
                        };
                        match sender.try_send(probe) {
                            Ok(()) => return Ok(()),
                            Err(TrySendError::Full(probe))
                            | Err(TrySendError::Disconnected(probe)) => {
                                self.shared.metrics.reject();
                                self.shared.metrics.respond(503);
                                reject_busy(&probe.connection.stream);
                                return Ok(());
                            }
                        }
                    }
                }
                self.shared.metrics.reject();
                self.shared.metrics.respond(503);
                reject_busy(&connection.stream);
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => {
                Err(io::Error::other("Connection workers stopped."))
            }
        }
    }

    fn accept_until(
        &self,
        listener: &TcpListener,
        timeout: Duration,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        let connections = self.connections.sender()?;
        let mut pending: VecDeque<PendingConnection> = VecDeque::new();
        let mut prefix = [0_u8; 32];
        while !stop.load(Ordering::Acquire) {
            let mut made_progress = false;
            listener.set_nonblocking(!pending.is_empty())?;
            for _ in 0..64 {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if stop.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        listener.set_nonblocking(true)?;
                        made_progress = true;
                        let accepted = Instant::now();
                        let deadline = Deadline::new(timeout);
                        if timeout.is_zero() {
                            self.dispatch_ready(
                                Connection::new(stream, deadline, accepted),
                                &[],
                                connections,
                            )?;
                            continue;
                        }
                        let first_byte = accepted + timeout.min(IDLE_FIRST_BYTE_TIMEOUT);
                        let stream = if self.shared.active.load(Ordering::Acquire)
                            < MAX_ACTIVE_FOR_KEEP_ALIVE
                        {
                            let connection = Connection {
                                first_byte: Some(first_byte),
                                ..Connection::new(stream, deadline, accepted)
                            };
                            match connections.try_send(connection) {
                                Ok(()) => continue,
                                Err(TrySendError::Full(connection)) => connection.stream,
                                Err(TrySendError::Disconnected(_)) => {
                                    return Err(io::Error::other("Connection workers stopped."));
                                }
                            }
                        } else {
                            stream
                        };
                        if stream.set_nonblocking(true).is_err() {
                            continue;
                        }
                        match stream.peek(&mut prefix) {
                            Ok(0) => {}
                            Ok(n) => {
                                self.dispatch_ready(
                                    Connection::new(stream, deadline, accepted),
                                    prefix.at(..n),
                                    connections,
                                )?;
                            }
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                if pending.len() >= MAX_PENDING_IDLE
                                    && let Some(evicted) = pending.pop_front()
                                {
                                    let _ = evicted.stream.shutdown(Shutdown::Both);
                                }
                                pending.push_back(PendingConnection {
                                    stream,
                                    deadline,
                                    accepted,
                                    idle_deadline: first_byte,
                                });
                            }
                            Err(_) => {}
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        if !pending.is_empty() {
                            for _ in 0..16 {
                                if let Some(evicted) = pending.pop_front() {
                                    let _ = evicted.stream.shutdown(Shutdown::Both);
                                }
                            }
                            break;
                        }
                        return Err(error);
                    }
                }
            }
            if !pending.is_empty() {
                let now = Instant::now();
                let count = pending.len();
                for _ in 0..count {
                    let Some(entry) = pending.pop_front() else {
                        break;
                    };
                    match entry.stream.peek(&mut prefix) {
                        Ok(0) => {
                            made_progress = true;
                        }
                        Ok(n) => {
                            made_progress = true;
                            self.dispatch_ready(
                                Connection::new(entry.stream, entry.deadline, entry.accepted),
                                prefix.at(..n),
                                connections,
                            )?;
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            if now >= entry.idle_deadline {
                                made_progress = true;
                                let status = self.shared.timeout_status();
                                self.shared.metrics.timeout();
                                self.shared.metrics.respond(status);
                                reject_timeout(&entry.stream, status);
                            } else {
                                pending.push_back(entry);
                            }
                        }
                        Err(_) => {
                            made_progress = true;
                        }
                    }
                }
                if !made_progress {
                    thread::park_timeout(PENDING_POLL_INTERVAL);
                }
            }
        }
        Ok(())
    }
}

struct PendingConnection {
    stream: TcpStream,
    deadline: Deadline,
    accepted: Instant,
    idle_deadline: Instant,
}

const HEALTHZ_PROBE_TIMEOUT: Duration = Duration::from_millis(250);

fn is_healthz_probe(prefix: &[u8]) -> bool {
    let Some(rest) = prefix
        .strip_prefix(b"GET ")
        .or_else(|| prefix.strip_prefix(b"HEAD "))
    else {
        return false;
    };
    let Some(after) = rest.strip_prefix(b"/healthz") else {
        return false;
    };
    let after = after.strip_prefix(b"/").unwrap_or(after);
    matches!(after.first(), Some(b' ' | b'?' | b'#'))
}

fn could_be_healthz_probe(prefix: &[u8]) -> bool {
    if is_healthz_probe(prefix) {
        return true;
    }
    const CANDIDATES: &str = "GET /healthz |GET /healthz?|GET /healthz#|GET /healthz/ |GET /healthz/?|GET /healthz/#|HEAD /healthz |HEAD /healthz?|HEAD /healthz#|HEAD /healthz/ |HEAD /healthz/?|HEAD /healthz/#";
    CANDIDATES
        .split('|')
        .any(|candidate| candidate.as_bytes().starts_with(prefix))
}

fn probe_healthz_stream(stream: &TcpStream, initial: &[u8], stopping: &AtomicBool) -> bool {
    if is_healthz_probe(initial) {
        return true;
    }
    if !could_be_healthz_probe(initial) {
        return false;
    }
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let deadline = Instant::now() + HEALTHZ_PROBE_TIMEOUT;
    let mut buf = [0_u8; 64];
    loop {
        if stopping.load(Ordering::Acquire) {
            return false;
        }
        match stream.peek(&mut buf) {
            Ok(0) => return false,
            Ok(n) => {
                let slice = buf.at(..n);
                if is_healthz_probe(slice) {
                    return true;
                }
                if !could_be_healthz_probe(slice)
                    || slice.windows(2).any(|w| w == b"\r\n")
                    || n == buf.len()
                {
                    return false;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return false,
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

struct HealthProbe {
    connection: Connection,
    initial: [u8; 32],
    initial_len: usize,
}

fn serve_health_probe(probe: HealthProbe, shared: &Shared) {
    let initial = probe.initial.at(..probe.initial_len);
    if probe_healthz_stream(&probe.connection.stream, initial, &shared.stopping) {
        serve_health_connection(probe.connection, shared);
    } else {
        shared.metrics.reject();
        shared.metrics.respond(503);
        reject_busy(&probe.connection.stream);
    }
}

struct Preparation(Option<JoinHandle<()>>);

impl Preparation {
    fn start(timeout: Duration) -> io::Result<Option<Self>> {
        if timeout.is_zero() {
            return Ok(None);
        }
        let (done, result) = channel::bounded(1);
        let task = crate::spawn_boxed(
            Some("weavon-prepare".into()),
            Some(8 << 20),
            Box::new(move || {
                let _ = done.send(crate::convert::prepare());
            }),
        )?;
        let preparation = Self(Some(task));
        // Initialization can continue while the server handles requests
        // that do not use the highlighting registry.
        let wait = timeout.saturating_mul(2).min(MAX_PREPARATION_WAIT);
        match result.recv_timeout(wait) {
            Ok(result) => result.map_err(io::Error::other)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(
                    "The preparation thread stopped unexpectedly.",
                ));
            }
        }
        Ok(Some(preparation))
    }
}

impl Drop for Preparation {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            let _ = task.join();
        }
    }
}

struct Connection {
    stream: TcpStream,
    deadline: Deadline,
    accepted: Instant,
    first_byte: Option<Instant>,
}

impl Connection {
    fn new(stream: TcpStream, deadline: Deadline, accepted: Instant) -> Self {
        Self {
            stream,
            deadline,
            accepted,
            first_byte: None,
        }
    }
}

struct ConversionJob {
    request: Request,
    deadline: Deadline,
    /// The token that the conversion checks. The connection worker cancels
    /// it when the request passes its deadline, and a server stop cancels it.
    cancel: CancelToken,
    response: SyncSender<Response>,
}

struct Workers<T> {
    jobs: Option<SyncSender<T>>,
    threads: Vec<JoinHandle<()>>,
}

impl<T: Send + 'static> Workers<T> {
    fn start(
        name: &str,
        count: usize,
        stack_size: usize,
        run: impl Fn(T) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let (sender, receiver) = channel::bounded(count);
        let receiver = Arc::new(Mutex::new(receiver));
        let run = Arc::new(run);
        let mut pool = Self {
            jobs: Some(sender),
            threads: Vec::with_capacity(count),
        };
        for index in 0..count {
            let receiver = Arc::clone(&receiver);
            let run = Arc::clone(&run);
            let task = crate::spawn_boxed(
                Some(weavon_ast::join_text!(name, "-", index)),
                Some(stack_size),
                Box::new(move || {
                    while let Some(job) = receive(&receiver) {
                        let _ = catch_unwind(AssertUnwindSafe(|| run(job)));
                    }
                }),
            )?;
            pool.threads.push(task);
        }
        Ok(pool)
    }

    fn sender(&self) -> io::Result<&SyncSender<T>> {
        self.jobs
            .as_ref()
            .ok_or_else(|| io::Error::other("The worker pool is closed."))
    }
}

fn receive<T>(receiver: &Mutex<Receiver<T>>) -> Option<T> {
    receiver.lock().ok()?.recv()
}

impl<T> Drop for Workers<T> {
    fn drop(&mut self) {
        drop(self.jobs.take());
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {

    use std::io::Read;

    use super::*;

    fn submit(
        pool: &Workers<ConversionJob>,
        target: &str,
        deadline: Deadline,
    ) -> Receiver<Response> {
        let (response, result) = channel::bounded(1);
        let request = Request::test_get(target);
        assert!(
            pool.sender()
                .unwrap()
                .send(ConversionJob {
                    request,
                    deadline,
                    cancel: CancelToken::new(),
                    response,
                })
                .is_ok()
        );
        result
    }

    #[test]
    fn conversion_panic_returns_500_and_the_worker_accepts_the_next_job() {
        let pool = Workers::start("test-conversion", 1, 256 << 10, |job| {
            run_conversion(job, 504, |request, _, _| {
                assert_ne!(request.target, "/panic");
                Response::empty(200)
            });
        })
        .unwrap();
        let wait = Duration::from_secs(2);
        let first = submit(&pool, "/panic", Deadline::new(wait));
        assert_eq!(first.recv_timeout(wait).unwrap().status, 500);
        let next = submit(&pool, "/version", Deadline::new(wait));
        assert_eq!(next.recv_timeout(wait).unwrap().status, 200);
    }

    #[test]
    fn connection_worker_continues_after_a_panic() {
        let (finished, outcome) = channel::bounded(1);
        let pool = Workers::start("test-connection", 1, 256 << 10, move |job| {
            assert_ne!(job, 0);
            finished.send(job).unwrap();
        })
        .unwrap();
        pool.sender().unwrap().send(0).unwrap();
        pool.sender().unwrap().send(1).unwrap();
        assert_eq!(outcome.recv_timeout(Duration::from_secs(2)).unwrap(), 1);
    }

    #[test]
    fn a_conversion_that_checks_its_deadline_frees_the_worker() {
        let (entered, started) = channel::bounded(1);
        let pool = Workers::start("test-conversion", 1, 256 << 10, move |job| {
            run_conversion(job, 504, |request, deadline, _| {
                if request.target == "/slow" {
                    let mut context = weavon_core::Context::pure();
                    context.set_deadline(deadline.instant());
                    entered.send(()).unwrap();
                    while context.check_deadline().is_ok() {
                        thread::park_timeout(Duration::from_millis(1));
                    }
                    return Response::empty(504);
                }
                Response::empty(200)
            });
        })
        .unwrap();
        let wait = Duration::from_secs(2);
        let first = submit(&pool, "/slow", Deadline::new(Duration::from_millis(100)));
        started.recv_timeout(wait).unwrap();
        let next = submit(&pool, "/version", Deadline::new(wait));
        assert_eq!(first.recv_timeout(wait).unwrap().status, 504);
        assert_eq!(next.recv_timeout(wait).unwrap().status, 200);
    }

    #[test]
    fn response_can_be_written_after_the_conversion_deadline() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        send(
            &stream,
            Response::with_body(200, "text/plain", "ready"),
            false,
            Deadline::new(Duration::ZERO),
            Instant::now() + Duration::from_secs(5),
            false,
        );
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 "));
        assert!(response.ends_with("ready"));
    }

    /// Review Neon 1.3.3: a short request timeout also bounds the time that
    /// a slow reader holds a connection worker, and the write time never
    /// exceeds the remaining connection lifetime.
    #[test]
    fn the_write_time_follows_the_request_timeout() {
        let far = Instant::now() + Duration::from_secs(120);
        let second = Duration::from_secs(1);
        assert!(
            write_deadline(Deadline::new(second), far)
                .unwrap()
                .remaining()
                <= second
        );
        assert!(
            write_deadline(Deadline::new(Duration::ZERO), far)
                .unwrap()
                .remaining()
                > Duration::ZERO
        );
        let long = Duration::from_secs(60);
        assert!(
            write_deadline(Deadline::new(long), far)
                .unwrap()
                .remaining()
                > MIN_WRITE_TIME
        );
        let short_cap = Duration::from_millis(50);
        let clamped = write_deadline(Deadline::new(long), Instant::now() + short_cap).unwrap();
        assert!(clamped.remaining() <= short_cap);
        assert!(write_deadline(Deadline::new(long), Instant::now()).is_none());
    }

    /// A request that passes its deadline cancels the token of its job, so
    /// that the conversion worker stops at its next check.
    #[test]
    fn a_request_timeout_cancels_the_job_token() {
        let (observed, cancelled) = channel::bounded(1);
        let pool = Workers::start("test-conversion", 1, 256 << 10, move |job| {
            run_conversion(job, 503, |_, _, cancel| {
                let wait = std::time::Instant::now();
                while !cancel.is_cancelled() && wait.elapsed() < Duration::from_secs(5) {
                    thread::park_timeout(Duration::from_millis(1));
                }
                observed.send(cancel.is_cancelled()).unwrap();
                Response::empty(200)
            });
        })
        .unwrap();
        let shared = Shared::new(
            ServerLimits::default(),
            &ServerConfig::default(),
            None,
            false,
        )
        .unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .write_all(b"GET /version HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let (stream, _) = listener.accept().unwrap();
        let started = std::time::Instant::now();
        let connection = Connection::new(
            stream,
            Deadline::new(Duration::from_millis(200)),
            Instant::now(),
        );
        serve_connection(connection, &shared, pool.sender().unwrap());
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 503 "), "{response}");
        assert!(cancelled.recv_timeout(Duration::from_secs(2)).unwrap());
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(started.elapsed() < Duration::from_secs(3));
        }
        assert_eq!(shared.metrics.timeouts(), 1);
    }

    #[test]
    fn keep_alive_places_are_limited_and_come_back() {
        let shared = Shared::new(
            ServerLimits::default(),
            &ServerConfig::default(),
            None,
            false,
        )
        .unwrap();
        let places: Vec<_> = (0..MAX_KEEP_ALIVE)
            .map(|_| shared.reserve_keep_alive())
            .collect();
        assert!(places.iter().all(Option::is_some));
        assert!(shared.reserve_keep_alive().is_none());
        drop(places);
        assert_eq!(shared.keep_alive.load(Ordering::Acquire), 0);
        // Many connections with a worker: each response closes.
        let active: Vec<_> = (0..MAX_ACTIVE_FOR_KEEP_ALIVE)
            .map(|_| shared.enter())
            .collect();
        assert!(shared.reserve_keep_alive().is_none());
        drop(active);
        assert_eq!(shared.active.load(Ordering::Acquire), 0);
        assert!(shared.reserve_keep_alive().is_some());
    }

    #[test]
    fn a_connection_past_its_lifetime_closes_after_the_response() {
        let pool = Workers::start("test-conversion", 1, 1 << 20, |job: ConversionJob| {
            run_conversion(job, 504, |_, _, _| Response::empty(200));
        })
        .unwrap();
        let shared = Shared::new(
            ServerLimits::default(),
            &ServerConfig::default(),
            None,
            false,
        )
        .unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .write_all(b"GET /version HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let (stream, _) = listener.accept().unwrap();
        let connection = Connection::new(
            stream,
            Deadline::new(Duration::from_secs(5)),
            Instant::now() - MIN_CONNECTION_LIFETIME,
        );
        serve_connection(connection, &shared, pool.sender().unwrap());
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
        assert!(response.contains("Connection: close"), "{response}");
        assert_eq!(shared.active.load(Ordering::Acquire), 0);
        assert_eq!(shared.keep_alive.load(Ordering::Acquire), 0);
    }

    /// Review Neon 1.3.2: a connection past the queue gets the 503 reply from
    /// a non-blocking write.
    #[test]
    fn a_busy_server_rejects_a_connection_with_503() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::yield_now(),
                Err(error) => panic!("{error}"),
            }
        };
        reject_busy(&stream);
        drop(stream);
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(
            response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "{response}"
        );
        assert!(response.contains("Retry-After: 1\r\n"), "{response}");
        assert!(
            response.ends_with("Server busy. Retry later."),
            "{response}"
        );
    }

    #[test]
    fn full_conversion_queue_returns_503_with_retry_after_and_busy_message() {
        let (tx, _rx) = channel::bounded::<ConversionJob>(1);
        let (dummy_tx, _dummy_rx) = channel::bounded(1);
        assert!(
            tx.try_send(ConversionJob {
                request: Request::test_get("/version"),
                deadline: Deadline::new(Duration::from_secs(5)),
                cancel: CancelToken::new(),
                response: dummy_tx,
            })
            .is_ok()
        );
        let shared = Shared::new(
            ServerLimits::default(),
            &ServerConfig::default().with_compat(CompatMode::Native),
            None,
            false,
        )
        .unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .write_all(
                b"POST /v1/convert?to=html HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\nhi",
            )
            .unwrap();
        let (stream, _) = listener.accept().unwrap();
        serve_connection(
            Connection::new(
                stream,
                Deadline::new(Duration::from_secs(5)),
                Instant::now(),
            ),
            &shared,
            &tx,
        );
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(
            response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "{response}"
        );
        assert!(response.contains("Retry-After: 1\r\n"), "{response}");
        assert!(
            response.contains("busy") && !response.contains("in time"),
            "{response}"
        );
    }

    #[test]
    fn healthz_probe_handles_trailing_slash_and_fragmented_request_line() {
        assert!(is_healthz_probe(b"GET /healthz HTTP/1.1\r\n"));
        assert!(is_healthz_probe(b"GET /healthz/ HTTP/1.1\r\n"));
        assert!(is_healthz_probe(b"GET /healthz/?x=1 HTTP/1.1\r\n"));
        assert!(is_healthz_probe(b"HEAD /healthz/ HTTP/1.1\r\n"));
        assert!(!is_healthz_probe(b"GET /healthz/other HTTP/1.1\r\n"));
        assert!(!is_healthz_probe(b"POST /healthz HTTP/1.1\r\n"));
        assert!(could_be_healthz_probe(b"GET /he"));
        assert!(could_be_healthz_probe(b"GET /healthz/"));
        assert!(!could_be_healthz_probe(b"GET /healthz/f"));

        // Fragmented request line over TCP still succeeds without consuming bytes.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let writer = thread::spawn(move || {
            let mut client = TcpStream::connect(addr).unwrap();
            let _ = client.set_nodelay(true);
            client.write_all(b"GET /he").unwrap();
            client.flush().unwrap();
            thread::sleep(Duration::from_millis(5));
            client
                .write_all(b"althz/ HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            client.flush().unwrap();
        });
        let (mut server_stream, _) = listener.accept().unwrap();
        let stopping = AtomicBool::new(false);
        assert!(probe_healthz_stream(&server_stream, b"", &stopping));
        server_stream.set_nonblocking(false).unwrap();
        let mut full = Vec::new();
        server_stream.read_to_end(&mut full).unwrap();
        assert!(full.starts_with(b"GET /healthz/ HTTP/1.1\r\n"));
        writer.join().unwrap();
    }

    #[test]
    fn slow_partial_client_when_queue_is_full_does_not_stall_accept_or_healthz() {
        let config = ServerConfig::default().with_compat(CompatMode::Native);
        let service = Service::new(
            ServerLimits::default(),
            Duration::from_secs(2),
            &config,
            false,
        )
        .unwrap();

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();

        // Fill a bounded connection channel so `dispatch_ready` takes the full-queue path.
        let (full_tx, _full_rx) = channel::bounded::<Connection>(1);
        let _filler_client = TcpStream::connect(addr).unwrap();
        let (filler_stream, _) = listener.accept().unwrap();
        assert!(
            full_tx
                .try_send(Connection::new(
                    filler_stream,
                    Deadline::new(Duration::from_secs(2)),
                    Instant::now()
                ))
                .is_ok()
        );

        // Slow partial client sends only "GET /he" and stalls.
        let mut slow_client = TcpStream::connect(addr).unwrap();
        slow_client.write_all(b"GET /he").unwrap();
        slow_client.flush().unwrap();
        let (slow_stream, _) = listener.accept().unwrap();
        let dispatch_start = Instant::now();
        service
            .dispatch_ready(
                Connection::new(
                    slow_stream,
                    Deadline::new(Duration::from_secs(2)),
                    Instant::now(),
                ),
                b"GET /he",
                &full_tx,
            )
            .unwrap();
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(
                dispatch_start.elapsed() < Duration::from_millis(50),
                "dispatch_ready stalled the accept loop for {:?}",
                dispatch_start.elapsed()
            );
        }

        // A healthy /healthz probe must succeed immediately while the slow partial client is stalled.
        let mut health_client = TcpStream::connect(addr).unwrap();
        let req = b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n";
        health_client.write_all(req).unwrap();
        health_client.flush().unwrap();
        let (health_stream, _) = listener.accept().unwrap();
        service
            .dispatch_ready(
                Connection::new(
                    health_stream,
                    Deadline::new(Duration::from_secs(2)),
                    Instant::now(),
                ),
                &req[..32],
                &full_tx,
            )
            .unwrap();
        let mut health_reply = String::new();
        health_client.read_to_string(&mut health_reply).unwrap();
        assert!(
            health_reply.starts_with("HTTP/1.1 200 OK\r\n"),
            "unexpected /healthz reply: {health_reply}"
        );

        // Fragmented genuine /healthz probe also completes via the fallback probe worker.
        let frag_writer = thread::spawn(move || {
            let mut client = TcpStream::connect(addr).unwrap();
            let _ = client.set_nodelay(true);
            client.write_all(b"GET /he").unwrap();
            client.flush().unwrap();
            thread::sleep(Duration::from_millis(5));
            client
                .write_all(b"althz/ HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            client.flush().unwrap();
            let mut reply = String::new();
            client.read_to_string(&mut reply).unwrap();
            reply
        });
        let (frag_stream, _) = listener.accept().unwrap();
        service
            .dispatch_ready(
                Connection::new(
                    frag_stream,
                    Deadline::new(Duration::from_secs(2)),
                    Instant::now(),
                ),
                b"GET /he",
                &full_tx,
            )
            .unwrap();
        let frag_reply = frag_writer.join().unwrap();
        assert!(
            frag_reply.starts_with("HTTP/1.1 200 OK\r\n"),
            "fragmented /healthz reply failed: {frag_reply}"
        );

        // The stalled partial client eventually receives 503 after the probe timeout.
        let mut slow_reply = String::new();
        slow_client.read_to_string(&mut slow_reply).unwrap();
        assert!(
            slow_reply.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
            "unexpected slow client reply: {slow_reply}"
        );
    }
}
