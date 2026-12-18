//! Conversions in child processes of the `weavon` program.

use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use weavon_ast::slicing::SliceExt as _;

use weavon::memory::{ALLOCATION_FAILURE, MEMORY_EXIT_CODE, MemoryLimit, STOP_MARK};

/// The first argument of a child process.
pub const WORKER_ARGUMENT: &str = "__weavon-worker";

/// Returns `true` when `first`, the first argument, starts a child process.
/// The argument counts only with [`CHANNEL_VARIABLE`], so a file with the
/// same name converts as a file.
#[must_use]
pub fn is_worker_start(first: &str) -> bool {
    first == WORKER_ARGUMENT && std::env::var_os(CHANNEL_VARIABLE).is_some()
}

/// The environment variable that gives a child the loopback port of its
/// parent and the key that the child sends first.
pub const CHANNEL_VARIABLE: &str = "WEAVON_WORKER_CHANNEL";

const VERSION: &str = concat!("weavon ", env!("CARGO_PKG_VERSION"), " (worker protocol 1)");

const MAX_VERSION: usize = 256;

const CONNECT_TIME: Duration = Duration::from_secs(10);

const KEY_TIME: Duration = Duration::from_secs(1);

const ACCEPT_POLL: Duration = Duration::from_millis(1);

/// The memory watch of a child process, which the program gives.
pub trait Guard {
    /// Starts to watch a job.
    fn arm(&self);
    /// Ends the watch before the reply is written. Returns the peak live
    /// heap in bytes, or `None` when the watcher already stops the process.
    fn finish(&self) -> Option<u64>;
    /// Lets the watcher sleep until the next job.
    fn rest(&self);
}

pub(crate) trait Job {
    fn run(&mut self, payload: &[u8]) -> Reply;
}

pub(crate) struct Reply {
    pub(crate) payload: Vec<u8>,
    pub(crate) body: Vec<u8>,
    pub(crate) last: bool,
}

const REPLY_HEAD: usize = 3 * size_of::<u64>();

/// Serves the jobs of a child of `kind` on the channel that
/// [`CHANNEL_VARIABLE`] names, until the parent closes the channel.
///
/// # Errors
///
/// An unknown kind, no channel, a bad frame, or a read or write error of the
/// channel.
pub fn serve_child(kind: &str, guard: &dyn Guard) -> io::Result<()> {
    serve_child_with_scan(kind, guard, crate::mcp::scan_injection)
}

/// Runs a child as in [`serve_child`]. An MCP child uses `scan` to check for prompt injection.
///
/// # Errors
///
/// The same errors as [`serve_child`].
pub fn serve_child_with_scan(
    kind: &str,
    guard: &dyn Guard,
    scan: crate::mcp::InjectionScan,
) -> io::Result<()> {
    serve(
        &mut |settings| -> io::Result<Box<dyn Job>> {
            match kind {
                "mcp" => Ok(Box::new(crate::mcp::ChildJob::new(settings, scan)?)),
                "http" => Ok(Box::new(crate::pool::HttpJob::new(settings)?)),
                _ => Err(invalid("unknown worker kind")),
            }
        },
        guard,
    )
}

type NewJob<'a> = dyn FnMut(&[u8]) -> io::Result<Box<dyn Job>> + 'a;

fn serve(new_job: &mut NewJob<'_>, guard: &dyn Guard) -> io::Result<()> {
    let channel = connect()?;
    let mut input = BufReader::new(channel.try_clone()?);
    let mut output = BufWriter::new(channel);
    let settings =
        read_frame(&mut input, MAX_SETTINGS)?.ok_or_else(|| invalid("no settings frame"))?;
    let mut job = new_job(&settings)?;
    while let Some(frame) = read_frame(&mut input, u64::MAX)? {
        let mut fields = Decoder(&frame);
        let number = fields.u64()?;
        guard.arm();
        let reply = job.run(fields.0);
        let Some(peak) = guard.finish() else {
            loop {
                std::thread::park();
            }
        };
        write_frame(
            &mut output,
            &[
                &number.to_le_bytes(),
                &peak.to_le_bytes(),
                &u64::from(reply.last).to_le_bytes(),
                &reply.payload,
                &reply.body,
            ],
        )?;
        output.flush()?;
        guard.rest();
    }
    Ok(())
}

const MAX_SETTINGS: u64 = 64 << 20;

#[cfg(all(test, unix))]
pub(crate) const SECRET_CHILD: &str = "a_child_that_writes_a_secret_to_standard_error";

fn connect() -> io::Result<TcpStream> {
    let value = std::env::var(CHANNEL_VARIABLE).map_err(|_| invalid("no channel variable"))?;
    let (port, key) = value
        .split_once(' ')
        .ok_or_else(|| invalid("a bad channel variable"))?;
    let port = port
        .parse::<u16>()
        .map_err(|_| invalid("a bad channel port"))?;
    let mut channel = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    channel.set_nodelay(true)?;
    channel.write_all(key.as_bytes())?;
    write_frame(&mut channel, &[VERSION.as_bytes()])?;
    Ok(channel)
}

fn new_key() -> String {
    let state = RandomState::new();
    format!("{:016x}{:016x}", state.hash_one(1_u8), state.hash_one(2_u8))
}

fn accept(
    listener: &TcpListener,
    key: &str,
    program: &Path,
    process: &mut process::Child,
) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + CONNECT_TIME;
    loop {
        match listener.accept() {
            Ok((mut channel, _)) => {
                channel.set_nonblocking(false)?;
                channel.set_read_timeout(Some(KEY_TIME))?;
                let mut sent = vec![0_u8; key.len()];
                if channel.read_exact(&mut sent).is_ok() && sent == key.as_bytes() {
                    let version = read_version(&mut channel)?;
                    if version != VERSION.as_bytes() {
                        return Err(io::Error::other(format!(
                            "{} is {}, not {VERSION}",
                            program.display(),
                            String::from_utf8_lossy(&version)
                        )));
                    }
                    channel.set_read_timeout(None)?;
                    channel.set_nodelay(true)?;
                    return Ok(channel);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if let Some(status) = process.try_wait()? {
                    return Err(io::Error::other(weavon_ast::join_text!(
                        "the conversion process ended before it connected: ",
                        status
                    )));
                }
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                thread::sleep(ACCEPT_POLL);
            }
            Err(error) => return Err(error),
        }
    }
}

fn read_version(channel: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut length = [0_u8; 8];
    channel.read_exact(&mut length)?;
    let length = usize::try_from(u64::from_le_bytes(length))
        .ok()
        .filter(|length| *length <= MAX_VERSION)
        .ok_or_else(|| invalid("the version of the conversion process is too long"))?;
    let mut version = vec![0_u8; length];
    channel.read_exact(&mut version)?;
    Ok(version)
}

/// Where a server runs the conversion of a request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Isolation {
    /// In the server process, with the limits of `Limits` only.
    #[default]
    InProcess,
    /// In child processes of this program, the `weavon` program, each with
    /// the memory limit of the server.
    Children(PathBuf),
}

#[derive(Debug)]
pub(crate) enum Outcome {
    Reply {
        payload: Vec<u8>,
        peak: u64,
        last: bool,
    },
    MemoryStop,
    Stopped,
    Failed(String),
}

impl Outcome {
    pub(crate) fn keeps_child(&self, max_peak: u64) -> bool {
        matches!(self, Outcome::Reply { peak, last: false, .. } if *peak <= max_peak)
    }
}

const STDERR_TAIL: usize = 4096;

const STOP_POLL: Duration = Duration::from_millis(50);
const EXIT_TIME: Duration = Duration::from_secs(1);
const EXIT_POLL: Duration = Duration::from_millis(5);

pub(crate) struct Child {
    process: process::Child,
    channel: Option<BufWriter<TcpStream>>,
    replies: Option<Receiver<io::Result<Option<Vec<u8>>>>>,
    tail: Option<JoinHandle<Vec<u8>>>,
    job: u64,
}

impl Child {
    pub(crate) fn start(
        program: &Path,
        limit: MemoryLimit,
        kind: &str,
        settings: &[u8],
        max_payload: u64,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let key = new_key();
        let port = listener.local_addr()?.port();
        let mut process = Command::new(program)
            .args([WORKER_ARGUMENT, kind, &limit.bytes().to_string()])
            .env(CHANNEL_VARIABLE, weavon_ast::join_text!(port, " ", key))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let stderr = process.stderr.take();
        let mut child = Self {
            process,
            channel: None,
            replies: None,
            tail: None,
            job: 0,
        };
        let stderr =
            stderr.ok_or_else(|| io::Error::other("the conversion process has no pipe"))?;
        child.tail = Some(
            thread::Builder::new()
                .name("weavon-child-stderr".into())
                .stack_size(64 << 10)
                .spawn(move || read_tail(stderr))?,
        );
        let channel = accept(&listener, &key, program, &mut child.process)?;
        drop(listener);
        let mut reader = BufReader::new(channel.try_clone()?);
        let max_frame = max_payload.saturating_add(REPLY_HEAD as u64);
        let (sender, replies) = mpsc::channel();
        thread::Builder::new()
            .name("weavon-child-reply".into())
            .stack_size(64 << 10)
            .spawn(move || {
                loop {
                    let frame = read_frame(&mut reader, max_frame);
                    let end = !matches!(frame, Ok(Some(_)));
                    if sender.send(frame).is_err() || end {
                        break;
                    }
                }
            })?;
        child.replies = Some(replies);
        child.channel = Some(BufWriter::new(channel));
        child.write(&[settings])?;
        Ok(child)
    }

    pub(crate) fn is_running(&mut self) -> bool {
        matches!(self.process.try_wait(), Ok(None))
    }

    fn write(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        let channel = self
            .channel
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        write_frame(channel, parts)?;
        channel.flush()
    }

    pub(crate) fn run(
        &mut self,
        job: &[&[u8]],
        deadline: Option<Instant>,
        stop: &dyn Fn() -> bool,
    ) -> Outcome {
        self.job += 1;
        let number = self.job.to_le_bytes();
        let mut parts = vec![number.as_slice()];
        parts.extend_from_slice(job);
        let _ = self.write(&parts);
        let Some(replies) = &self.replies else {
            return Outcome::Failed("the conversion process has no channel".to_owned());
        };
        let frame = loop {
            let wait = deadline.map_or(STOP_POLL, |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(STOP_POLL)
            });
            match replies.recv_timeout(wait) {
                Ok(Err(error)) if error.kind() == io::ErrorKind::InvalidData => {
                    let _ = self.end(Duration::ZERO);
                    return Outcome::Failed(weavon_ast::join_text!(
                        "the conversion process sent a bad reply: ",
                        error
                    ));
                }
                Ok(frame) => break frame.ok().flatten(),
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) => {
                    if stop() || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        let _ = self.end(Duration::ZERO);
                        return Outcome::Stopped;
                    }
                }
            }
        };
        match frame.map(split_reply) {
            Some(Some((number, peak, last, payload))) if number == self.job => Outcome::Reply {
                payload,
                peak,
                last,
            },
            Some(_) => {
                let _ = self.end(Duration::ZERO);
                Outcome::Failed("the conversion process sent a bad reply".to_owned())
            }
            None => {
                let (status, stderr) = self.end(EXIT_TIME);
                let ended = status.as_ref().ok();
                let code = ended.and_then(ExitStatus::code);
                if is_memory_stop(code, ended.is_some_and(aborted), &stderr) {
                    Outcome::MemoryStop
                } else {
                    Outcome::Failed(failure(status, &stderr))
                }
            }
        }
    }

    fn end(&mut self, grace: Duration) -> (io::Result<ExitStatus>, Vec<u8>) {
        drop(self.channel.take());
        let until = Instant::now() + grace;
        while matches!(self.process.try_wait(), Ok(None)) && Instant::now() < until {
            thread::sleep(EXIT_POLL);
        }
        let _ = self.process.kill();
        let status = self.process.wait();
        let stderr = self
            .tail
            .take()
            .and_then(|tail| tail.join().ok())
            .unwrap_or_default();
        (status, stderr)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if matches!(self.process.try_wait(), Ok(None)) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

pub(crate) fn run_once(
    program: &Path,
    limit: MemoryLimit,
    kind: &str,
    settings: &[u8],
    job: &[&[u8]],
    deadline: Option<Instant>,
    max_payload: u64,
) -> Outcome {
    if !fits(limit, job) {
        return Outcome::MemoryStop;
    }
    match Child::start(program, limit, kind, settings, max_payload) {
        Ok(mut child) => child.run(job, deadline, &|| false),
        Err(error) => Outcome::Failed(weavon_ast::join_text!(
            "the conversion process did not start: ",
            error
        )),
    }
}

pub(crate) fn log(message: &str) {
    let _ = io::stderr().write_all(weavon::terminal_text(message).as_bytes());
}

pub(crate) fn fits(limit: MemoryLimit, job: &[&[u8]]) -> bool {
    job.iter().map(|part| part.len() as u64).sum::<u64>() <= limit.bytes()
}

fn split_reply(mut frame: Vec<u8>) -> Option<(u64, u64, bool, Vec<u8>)> {
    let mut fields = Decoder(&frame);
    let number = fields.u64().ok()?;
    let peak = fields.u64().ok()?;
    let last = fields.flag().ok()?;
    frame.drain(..REPLY_HEAD);
    Some((number, peak, last, frame))
}

fn is_memory_stop(code: Option<i32>, aborted: bool, stderr: &[u8]) -> bool {
    let holds = |part: &[u8]| stderr.windows(part.len()).any(|window| window == part);
    (code == Some(MEMORY_EXIT_CODE) && holds(STOP_MARK))
        || (aborted && holds(ALLOCATION_FAILURE.as_bytes()))
}

#[cfg(unix)]
fn aborted(status: &ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    const SIGABRT: i32 = 6;
    status.signal() == Some(SIGABRT)
}

#[cfg(not(unix))]
fn aborted(status: &ExitStatus) -> bool {
    !status.success()
}

fn failure(status: io::Result<ExitStatus>, stderr: &[u8]) -> String {
    let last_line = String::from_utf8_lossy(stderr)
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(str::to_owned);
    let end = match status {
        Ok(status) => status.code().map_or_else(
            || "the conversion process stopped".to_owned(),
            |code| weavon_ast::join_text!("the conversion process ended with code ", code),
        ),
        Err(error) => weavon_ast::join_text!("the conversion process did not end: ", error),
    };
    match last_line {
        Some(line) => weavon_ast::join_text!(end, ": ", line),
        None => end,
    }
}

fn read_tail(mut stream: impl Read) -> Vec<u8> {
    let mut tail = Vec::new();
    let mut buffer = [0_u8; 1024];
    while let Ok(read) = stream.read(&mut buffer) {
        if read == 0 {
            break;
        }
        tail.extend_from_slice(buffer.at(..read));
        if tail.len() > 2 * STDERR_TAIL {
            tail.drain(..tail.len() - STDERR_TAIL);
        }
    }
    if tail.len() > STDERR_TAIL {
        tail.drain(..tail.len() - STDERR_TAIL);
    }
    tail
}

pub(crate) fn write_frame(output: &mut dyn Write, parts: &[&[u8]]) -> io::Result<()> {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    output.write_all(&(length as u64).to_le_bytes())?;
    parts.iter().try_for_each(|part| output.write_all(part))
}

pub(crate) fn read_frame(input: &mut dyn BufRead, max: u64) -> io::Result<Option<Vec<u8>>> {
    if input.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut length = [0_u8; 8];
    input.read_exact(&mut length)?;
    let length = u64::from_le_bytes(length);
    if length > max {
        return Err(invalid("a frame is larger than its limit"));
    }
    let length =
        usize::try_from(length).map_err(|_| invalid("a frame is larger than the address space"))?;
    let mut payload = Vec::new();
    input.take(length as u64).read_to_end(&mut payload)?;
    if payload.len() != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(payload))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Default)]
pub(crate) struct Encoder(pub(crate) Vec<u8>);

impl Encoder {
    pub(crate) fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        self.u64(bytes.len() as u64);
        self.0.extend_from_slice(bytes);
    }

    pub(crate) fn str(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    pub(crate) fn flag(&mut self, flag: bool) {
        self.u64(u64::from(flag));
    }
}

pub(crate) struct Decoder<'a>(pub(crate) &'a [u8]);

impl<'a> Decoder<'a> {
    pub(crate) fn u64(&mut self) -> io::Result<u64> {
        let (head, rest) = self
            .0
            .split_first_chunk::<8>()
            .ok_or_else(|| invalid("a payload ends early"))?;
        self.0 = rest;
        Ok(u64::from_le_bytes(*head))
    }

    pub(crate) fn bytes(&mut self) -> io::Result<&'a [u8]> {
        let length = usize::try_from(self.u64()?).map_err(|_| invalid("a field is too long"))?;
        if length > self.0.len() {
            return Err(invalid("a payload ends early"));
        }
        let (head, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(head)
    }

    pub(crate) fn str(&mut self) -> io::Result<&'a str> {
        std::str::from_utf8(self.bytes()?).map_err(|_| invalid("a text field is not UTF-8"))
    }

    pub(crate) fn flag(&mut self) -> io::Result<bool> {
        Ok(self.u64()? != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name of the test that is the child of
    /// `bytes_that_a_job_writes_to_its_standard_streams_do_not_reach_the_parent`.
    /// The parent gives it as the kind, so the test harness of the child
    /// runs only this test.
    const NOISY_CHILD: &str = "a_noisy_child_serves_its_jobs";

    struct Noisy;

    impl Job for Noisy {
        fn run(&mut self, payload: &[u8]) -> Reply {
            let mut fake = Encoder::default();
            fake.u64(0);
            fake.u64(0);
            fake.u64(0);
            fake.bytes(b"a reply that the job wrote");
            let mut stdout = io::stdout();
            let _ = write_frame(&mut stdout, &[&fake.0]);
            let _ = stdout.write_all(b"printed text\n");
            let _ = stdout.flush();
            let _ = write_frame(&mut io::stderr(), &[&fake.0]);
            Reply {
                payload: payload.to_vec(),
                body: Vec::new(),
                last: false,
            }
        }
    }

    struct Unwatched;

    impl Guard for Unwatched {
        fn arm(&self) {}
        fn finish(&self) -> Option<u64> {
            Some(0)
        }
        fn rest(&self) {}
    }

    #[test]
    fn a_noisy_child_serves_its_jobs() {
        if std::env::args().any(|argument| argument == WORKER_ARGUMENT) {
            let served = serve(&mut |_| Ok(Box::new(Noisy)), &Unwatched);
            process::exit(i32::from(served.is_err()));
        }
    }

    #[test]
    fn bytes_that_a_job_writes_to_its_standard_streams_do_not_reach_the_parent() {
        let program = std::env::current_exe().unwrap();
        let limit = MemoryLimit::from_bytes(1 << 30);
        let mut child = Child::start(&program, limit, NOISY_CHILD, b"", u64::MAX).unwrap();
        for job in [b"first job".as_slice(), b"second job", b"third job"] {
            match child.run(&[job], None, &|| false) {
                Outcome::Reply { payload, .. } => assert_eq!(payload, job),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_reply_over_its_limit_is_a_failure() {
        let program = std::env::current_exe().unwrap();
        let limit = MemoryLimit::from_bytes(1 << 30);
        let mut child = Child::start(&program, limit, NOISY_CHILD, b"", 9).unwrap();
        match child.run(&[b"nine byte"], None, &|| false) {
            Outcome::Reply { payload, .. } => assert_eq!(payload, b"nine byte"),
            other => panic!("{other:?}"),
        }
        match child.run(&[b"ten bytes."], None, &|| false) {
            Outcome::Failed(message) => assert_eq!(
                message,
                "the conversion process sent a bad reply: a frame is larger than its limit"
            ),
            other => panic!("{other:?}"),
        }
    }

    const OTHER_VERSION_CHILD: &str = "a_child_of_another_version_sends_its_version";

    #[test]
    fn a_child_of_another_version_sends_its_version() {
        if std::env::args().any(|argument| argument == WORKER_ARGUMENT) {
            let value = std::env::var(CHANNEL_VARIABLE).unwrap();
            let (port, key) = value.split_once(' ').unwrap();
            let mut channel =
                TcpStream::connect((Ipv4Addr::LOCALHOST, port.parse().unwrap())).unwrap();
            channel.write_all(key.as_bytes()).unwrap();
            write_frame(&mut channel, &[b"weavon 0.0.1 (worker protocol 1)"]).unwrap();
            let _ = read_frame(&mut BufReader::new(channel), MAX_SETTINGS);
            process::exit(0);
        }
    }

    #[test]
    fn a_child_of_another_version_does_not_start() {
        let program = std::env::current_exe().unwrap();
        let limit = MemoryLimit::from_bytes(1 << 30);
        let Err(error) = Child::start(&program, limit, OTHER_VERSION_CHILD, b"", u64::MAX) else {
            panic!("a child of another version started");
        };
        assert!(
            error
                .to_string()
                .contains("weavon 0.0.1 (worker protocol 1)"),
            "{error}"
        );
    }

    const SLOW_EXIT_CHILD: &str = "a_slow_exit_child_closes_its_channel";

    #[test]
    fn a_slow_exit_child_closes_its_channel() {
        if std::env::args().any(|argument| argument == WORKER_ARGUMENT) {
            let mut channel = BufReader::new(connect().unwrap());
            let _settings = read_frame(&mut channel, MAX_SETTINGS);
            let _job = read_frame(&mut channel, MAX_SETTINGS);
            drop(channel);
            thread::sleep(Duration::from_millis(200));
            let _ = io::stderr().write_all(STOP_MARK);
            process::exit(MEMORY_EXIT_CODE);
        }
    }

    #[test]
    fn a_child_that_closes_its_channel_before_its_exit_gets_time_to_exit() {
        let program = std::env::current_exe().unwrap();
        let limit = MemoryLimit::from_bytes(1 << 30);
        let mut child = Child::start(&program, limit, SLOW_EXIT_CHILD, b"", u64::MAX).unwrap();
        let outcome = child.run(&[b"job"], None, &|| false);
        assert!(matches!(outcome, Outcome::MemoryStop), "{outcome:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_child_with_only_its_process_ends_the_process_when_it_drops() {
        let process = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let id = process.id().to_string();
        drop(Child {
            process,
            channel: None,
            replies: None,
            tail: None,
            job: 0,
        });
        let exists = Command::new("kill")
            .args(["-0", &id])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!exists, "the process {id} still exists");
    }

    const EXIT_251_CHILD: &str = "a_child_that_exits_with_251_writes_no_mark";

    #[test]
    fn a_child_that_exits_with_251_writes_no_mark() {
        if std::env::args().any(|argument| argument == WORKER_ARGUMENT) {
            let mut channel = BufReader::new(connect().unwrap());
            let _settings = read_frame(&mut channel, MAX_SETTINGS);
            let _job = read_frame(&mut channel, MAX_SETTINGS);
            let _ = io::stderr().write_all(b"a filter ends the program\n");
            process::exit(MEMORY_EXIT_CODE);
        }
    }

    #[test]
    fn an_exit_with_251_and_no_mark_of_the_watcher_is_a_failure() {
        let program = std::env::current_exe().unwrap();
        let limit = MemoryLimit::from_bytes(1 << 30);
        let mut child = Child::start(&program, limit, EXIT_251_CHILD, b"", u64::MAX).unwrap();
        match child.run(&[b"job"], None, &|| false) {
            Outcome::Failed(message) => assert_eq!(
                message,
                "the conversion process ended with code 251: a filter ends the program"
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_child_that_writes_a_secret_to_standard_error() {
        if std::env::args().any(|argument| argument == WORKER_ARGUMENT) {
            let mut channel = BufReader::new(connect().unwrap());
            let _settings = read_frame(&mut channel, MAX_SETTINGS);
            let _job = read_frame(&mut channel, u64::MAX);
            let _ = io::stderr().write_all(b"/home/secret/.ssh/id TOKEN=hunter2\n");
            process::exit(3);
        }
    }

    #[test]
    fn the_mark_of_the_watcher_and_an_abort_after_the_allocation_message_are_memory_stops() {
        let mut marked = b"text\n".to_vec();
        marked.extend_from_slice(STOP_MARK);
        let refused = b"memory allocation of 536870912 bytes failed\n";
        assert!(is_memory_stop(Some(MEMORY_EXIT_CODE), false, &marked));
        assert!(is_memory_stop(None, true, refused));
        assert!(!is_memory_stop(Some(MEMORY_EXIT_CODE), false, b"text\n"));
        assert!(!is_memory_stop(Some(1), false, refused));
        assert!(!is_memory_stop(Some(62), false, b"thread panicked"));
        assert!(!is_memory_stop(Some(0), false, b""));
    }

    #[test]
    fn the_tail_of_standard_error_keeps_the_last_bytes() {
        let mut text = vec![b'a'; 3 * STDERR_TAIL];
        text.extend_from_slice(b"last line");
        let tail = read_tail(text.as_slice());
        assert_eq!(tail.len(), STDERR_TAIL);
        assert!(tail.ends_with(b"last line"));
    }

    #[test]
    fn fields_and_frames_come_back_in_order() {
        let mut encoder = Encoder::default();
        encoder.u64(7);
        encoder.str("ü");
        encoder.flag(true);
        encoder.bytes(&[]);
        let mut stream = Vec::new();
        write_frame(&mut stream, &[&encoder.0]).unwrap();
        write_frame(&mut stream, &[b"sec", b"ond"]).unwrap();
        let mut input = stream.as_slice();
        let first = read_frame(&mut input, u64::MAX).unwrap().unwrap();
        let mut decoder = Decoder(&first);
        assert_eq!(decoder.u64().unwrap(), 7);
        assert_eq!(decoder.str().unwrap(), "ü");
        assert!(decoder.flag().unwrap());
        assert_eq!(decoder.bytes().unwrap(), b"");
        assert!(decoder.u64().is_err());
        assert_eq!(read_frame(&mut input, 6).unwrap().unwrap(), b"second");
        assert!(read_frame(&mut input, 6).unwrap().is_none());
    }

    #[test]
    fn a_frame_cut_in_two_is_an_error() {
        let mut stream = Vec::new();
        write_frame(&mut stream, &[b"payload"]).unwrap();
        assert!(read_frame(&mut stream.as_slice(), 6).is_err());
        stream.truncate(stream.len() - 1);
        assert!(read_frame(&mut stream.as_slice(), u64::MAX).is_err());
    }
}
