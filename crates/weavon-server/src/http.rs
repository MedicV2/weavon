use std::borrow::Cow;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv6Addr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use weavon_ast::slicing::SliceExt as _;

use weavon_core::CompatMode;

pub(crate) const LUA_FILTER_HEADER: &str = "x-weavon-lua-filter";
const LUA_HEADER_BYTES: usize =
    crate::MAX_LUA_FILTER_BYTES.div_ceil(3) * 4 + LUA_FILTER_HEADER.len() + 4;
const MAX_HEADER_BYTES: usize = 64 << 10;
const MAX_HEADER_COUNT: usize = 128;
const MAX_FRAMING_BYTES: usize = 64 << 10;
const MAX_TRAILER_COUNT: usize = 128;
/// The longest socket wait in [`RequestReader::wait_for_request`], so that
/// a server stop ends an idle wait soon.
const IDLE_SLICE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub(crate) struct Deadline {
    started: Instant,
    timeout: Duration,
}

impl Deadline {
    pub(crate) fn new(timeout: Duration) -> Self {
        Self {
            started: Instant::now(),
            timeout,
        }
    }

    /// Creates a deadline that expires at `end` without taking a second clock
    /// reading. Returns `None` if `end` is already at or before `now`.
    pub(crate) fn until_from(now: Instant, end: Instant) -> Option<Self> {
        let timeout = end.checked_duration_since(now)?;
        (!timeout.is_zero()).then_some(Self {
            started: now,
            timeout,
        })
    }

    pub(crate) fn remaining(self) -> Duration {
        self.timeout.saturating_sub(self.started.elapsed())
    }

    pub(crate) fn timeout(self) -> Duration {
        self.timeout
    }

    pub(crate) fn instant(self) -> Option<Instant> {
        self.started.checked_add(self.timeout)
    }

    fn socket_timeout(self) -> io::Result<Duration> {
        let timeout = self.remaining();
        if timeout.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(timeout.min(Duration::from_secs(3600)))
    }
}

pub(crate) struct Request {
    pub method: String,
    pub target: String,
    pub(crate) headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// `true` when the client permits a next request on the connection: an
    /// `HTTP/1.1` request without the `close` option in `Connection`.
    pub keep_alive: bool,
    /// `true` when the request line specified `HTTP/1.1`.
    pub http_1_1: bool,
}

impl Request {
    #[cfg(test)]
    pub(crate) fn test_get(target: &str) -> Self {
        Self {
            method: "GET".into(),
            target: target.into(),
            headers: Vec::new(),
            body: Vec::new(),
            keep_alive: false,
            http_1_1: true,
        }
    }

    pub(crate) fn header<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.headers(name).next()
    }

    pub(crate) fn headers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers
            .iter()
            .filter_map(move |(key, value)| (key == name).then_some(value.as_str()))
    }
}

pub(crate) struct Response {
    pub status: u16,
    pub headers: Vec<(Cow<'static, str>, Cow<'static, str>)>,
    pub body: Vec<u8>,
}

impl Response {
    pub(crate) fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            406 => "Not Acceptable",
            413 => "Content Too Large",
            415 => "Unsupported Media Type",
            417 => "Expectation Failed",
            431 => "Request Header Fields Too Large",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            504 => "Gateway Timeout",
            _ => "Unknown",
        }
    }

    pub(crate) fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub(crate) fn with_body(
        status: u16,
        content_type: &'static str,
        body: impl Into<Vec<u8>>,
    ) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), content_type.into())],
            body: body.into(),
        }
    }

    /// Returns the status line and the header fields, with the empty line
    /// after them, for a response after which the server closes the connection.
    pub(crate) fn head(&self) -> String {
        self.head_for(false)
    }

    /// Returns the status line and the header fields, with the empty line
    /// after them. With `keep_alive`, the head has no `Connection: close`:
    /// an `HTTP/1.1` connection stays open by default.
    pub(crate) fn head_for(&self, keep_alive: bool) -> String {
        let connection = if keep_alive {
            ""
        } else {
            "Connection: close\r\n"
        };
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\n{connection}",
            self.status,
            self.reason(),
            self.body.len(),
        );
        for (name, value) in &self.headers {
            // A CR or LF in a value would start a new header field. No caller
            // passes one, and a release build drops such a field.
            debug_assert!(
                !value.contains(['\r', '\n']),
                "header {name} has a line break"
            );
            if value.contains(['\r', '\n']) {
                continue;
            }
            head.push_str(&weavon_ast::join_text!(name, ": ", value, "\r\n"));
        }
        head.push_str("\r\n");
        head
    }

    /// Adds the CORS headers of `cors`.
    pub(crate) fn cors(&mut self, cors: Cors<'_>) {
        match cors.origin {
            Some(AllowedOrigin::Wildcard) => {
                self.headers
                    .push(("Access-Control-Allow-Origin".into(), "*".into()));
            }
            Some(AllowedOrigin::Exact(origin)) => {
                self.headers.push((
                    "Access-Control-Allow-Origin".into(),
                    origin.to_owned().into(),
                ));
            }
            None => {}
        }
        if cors.vary {
            self.headers.push(("Vary".into(), "Origin".into()));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AllowedOrigin<'a> {
    Wildcard,
    Exact(&'a str),
}

/// The CORS headers of one response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Cors<'a> {
    /// The value of `Access-Control-Allow-Origin`, when the request origin
    /// is allowed.
    pub origin: Option<AllowedOrigin<'a>>,
    /// Set when the response depends on the `Origin` header, so that a
    /// cache keeps one response for each origin.
    pub vary: bool,
}

/// Returns the CORS headers of the response to `request`. A native server
/// with an exact origin in `allowlist` gives `Vary: Origin` on each
/// response, also when the request origin is not allowed.
pub(crate) fn cors<'a>(request: &Request, compat: CompatMode, allowlist: &'a [String]) -> Cors<'a> {
    Cors {
        origin: allowed_origin(request, compat, allowlist),
        vary: compat.is_native() && allowlist.iter().any(|allowed| allowed != "*"),
    }
}

/// Why a native server refuses a request before it reads the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The `Host` of a request to a loopback server names another host.
    /// A DNS rebinding page sends such a request.
    Host,
    /// A browser page of an origin that `allowlist` does not hold sent the
    /// request.
    Origin,
}

/// Returns the reason to refuse `request` on a native server. `loopback`
/// is set when the server listens on a loopback address. A `*` in
/// `allowlist` permits each `Host`. A preflight request goes to the router.
pub(crate) fn refusal(request: &Request, allowlist: &[String], loopback: bool) -> Option<Refusal> {
    let wildcard = allowlist.iter().any(|allowed| allowed == "*");
    if loopback
        && !wildcard
        && request
            .headers("host")
            .any(|host| !crate::sse::is_loopback_authority(host))
    {
        return Some(Refusal::Host);
    }
    (request.method != "OPTIONS"
        && request.header("origin").is_some()
        && allowed_origin(request, CompatMode::Native, allowlist).is_none())
    .then_some(Refusal::Origin)
}

pub(crate) fn is_valid_cors_origin(origin: &str) -> bool {
    if origin == "*" {
        return true;
    }
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let (host_ok, port) = match rest.strip_prefix('[') {
        Some(inner) => match inner.split_once(']') {
            Some((host, port)) => (host.parse::<Ipv6Addr>().is_ok(), port),
            None => return false,
        },
        None => {
            let (host, port) = rest.split_at(rest.find(':').unwrap_or(rest.len()));
            let ok = !host.is_empty()
                && !host.starts_with('.')
                && !host.ends_with('.')
                && !host.contains("..")
                && host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'));
            (ok, port)
        }
    };
    let port_ok = port.is_empty()
        || port.strip_prefix(':').is_some_and(|digits| {
            (1..=5).contains(&digits.len())
                && digits.bytes().all(|byte| byte.is_ascii_digit())
                && digits.parse::<u16>().is_ok_and(|value| value > 0)
        });
    host_ok && port_ok
}

fn allowed_origin<'a>(
    request: &Request,
    compat: CompatMode,
    allowlist: &'a [String],
) -> Option<AllowedOrigin<'a>> {
    if !compat.is_native() {
        return request.header("origin").map(|_| AllowedOrigin::Wildcard);
    }
    let mut origins = request.headers("origin");
    let origin = origins.next()?;
    if origins.next().is_some() {
        return None;
    }
    if let Some(allowed) = allowlist.iter().find(|allowed| {
        allowed.as_str() == origin && *allowed != "*" && is_valid_cors_origin(allowed)
    }) {
        return Some(AllowedOrigin::Exact(allowed.as_str()));
    }
    allowlist
        .iter()
        .any(|allowed| allowed == "*")
        .then_some(AllowedOrigin::Wildcard)
}

struct Socket<'a> {
    stream: &'a TcpStream,
    deadline: Deadline,
}

impl Read for Socket<'_> {
    /// Waits for data until the request deadline. A socket timeout can end
    /// a wait early, so a timeout before the deadline waits again.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.stream
                .set_read_timeout(Some(self.deadline.socket_timeout()?))?;
            match self.stream.read(buf) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) && !self.deadline.remaining().is_zero() => {}
                result => return result,
            }
        }
    }
}

impl Write for Socket<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream
            .set_write_timeout(Some(self.deadline.socket_timeout()?))?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    BadRequest,
    NullTarget,
    HeaderLimit,
    LuaHeaderLimit,
    BodyLimit,
    Expectation,
    Timeout,
    Closed,
}

/// Returns the status of a request that runs past its time limit.
/// pandoc-server answers `503`, and the native interface answers `504`.
pub(crate) fn timeout_status(native: bool) -> u16 {
    if native { 504 } else { 503 }
}

impl ReadError {
    pub(crate) fn status(&self, native: bool) -> Option<u16> {
        Some(match self {
            Self::BadRequest | Self::NullTarget | Self::LuaHeaderLimit => 400,
            Self::HeaderLimit => 431,
            Self::BodyLimit => 413,
            Self::Expectation => 417,
            Self::Timeout => timeout_status(native),
            Self::Closed => return None,
        })
    }
}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Self::Timeout,
            _ => Self::Closed,
        }
    }
}

type ReadResult<T> = Result<T, ReadError>;

pub(crate) struct RequestReader<'a>(BufReader<Socket<'a>>);

impl<'a> RequestReader<'a> {
    pub(crate) fn new(stream: &'a TcpStream, deadline: Deadline) -> Self {
        Self(BufReader::new(Socket { stream, deadline }))
    }

    pub(crate) fn head(&mut self, allow_inline_lua: bool) -> ReadResult<Request> {
        read_head(&mut self.0, allow_inline_lua)
    }

    /// Sets the deadline of the next request on the connection.
    pub(crate) fn set_deadline(&mut self, deadline: Deadline) {
        self.0.get_mut().deadline = deadline;
    }

    /// Waits up to `idle` for the first byte of a next request. Returns
    /// `false` when the client closes the connection, the wait ends, or
    /// `stop` is set. Bytes of a pipelined request that the reader holds
    /// already count.
    pub(crate) fn wait_for_request(&mut self, idle: Duration, stop: &AtomicBool) -> bool {
        let started = Instant::now();
        loop {
            if !self.0.buffer().is_empty() {
                return true;
            }
            let remaining = idle.saturating_sub(started.elapsed());
            if remaining.is_zero() || stop.load(Ordering::Acquire) {
                return false;
            }
            self.set_deadline(Deadline::new(remaining.min(IDLE_SLICE)));
            match self.0.fill_buf() {
                Ok(bytes) => return !bytes.is_empty(),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return false,
            }
        }
    }

    pub(crate) fn body(&mut self, request: &Request, limit: usize) -> ReadResult<Vec<u8>> {
        let framing = framing(request, limit)?;
        let mut expect = request.headers("expect");
        if let Some(value) = expect.next() {
            if !value.eq_ignore_ascii_case("100-continue") || expect.next().is_some() {
                return Err(ReadError::Expectation);
            }
            if framing != Framing::Length(0) {
                self.0
                    .get_mut()
                    .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            }
        }
        match framing {
            Framing::Length(length) => {
                let mut body = Vec::new();
                append_bytes(&mut self.0, &mut body, length)?;
                Ok(body)
            }
            Framing::Chunked => read_chunks(&mut self.0, limit),
        }
    }
}

fn read_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    remaining: &mut usize,
    limit_error: ReadError,
) -> ReadResult<()> {
    line.clear();
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Err(ReadError::Closed);
        }
        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let take = newline.map_or(bytes.len(), |index| index + 1);
        if take > *remaining {
            return Err(limit_error);
        }
        line.extend_from_slice(bytes.at(..take));
        reader.consume(take);
        *remaining -= take;
        if newline.is_some() {
            if !line.ends_with(b"\r\n") {
                return Err(ReadError::BadRequest);
            }
            line.truncate(line.len() - 2);
            return Ok(());
        }
    }
}

fn read_head(reader: &mut impl BufRead, allow_inline_lua: bool) -> ReadResult<Request> {
    let mut line = Vec::new();
    let mut remaining = MAX_HEADER_BYTES;
    read_line(reader, &mut line, &mut remaining, ReadError::HeaderLimit)?;
    let request_line = std::str::from_utf8(&line).map_err(|_| ReadError::BadRequest)?;
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version @ ("HTTP/1.0" | "HTTP/1.1")), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(ReadError::BadRequest);
    };
    if !is_token(method.as_bytes()) {
        return Err(ReadError::BadRequest);
    }
    let target = request_target(method, target).ok_or_else(|| {
        if target.contains('\0') {
            ReadError::NullTarget
        } else {
            ReadError::BadRequest
        }
    })?;
    let lua_header = allow_inline_lua && method == "POST" && crate::v1::is_convert_target(&target);
    // Reserve space for Base64 expansion while keeping the regular header limit.
    let mut total_remaining = remaining + if lua_header { LUA_HEADER_BYTES } else { 0 };
    let require_host = version == "HTTP/1.1";
    let mut request = Request {
        method: method.to_owned(),
        target: target.into_owned(),
        headers: Vec::new(),
        body: Vec::new(),
        keep_alive: false,
        http_1_1: require_host,
    };
    loop {
        let result = read_line(
            reader,
            &mut line,
            &mut total_remaining,
            ReadError::HeaderLimit,
        );
        if result == Err(ReadError::HeaderLimit)
            && lua_header
            && line
                .get(..=LUA_FILTER_HEADER.len())
                .and_then(|prefix| prefix.strip_suffix(b":"))
                .is_some_and(|name| name.eq_ignore_ascii_case(LUA_FILTER_HEADER.as_bytes()))
        {
            return Err(ReadError::LuaHeaderLimit);
        }
        result?;
        if line.is_empty() {
            if remaining < 2 {
                return Err(ReadError::HeaderLimit);
            }
            break;
        }
        if request.headers.len() == MAX_HEADER_COUNT {
            return Err(ReadError::HeaderLimit);
        }
        let (name, value) = parse_field(&line)?;
        if !lua_header || name != LUA_FILTER_HEADER {
            remaining = remaining
                .checked_sub(line.len() + 2)
                .ok_or(ReadError::HeaderLimit)?;
        }
        request.headers.push((name, value));
    }
    {
        let mut host = request.headers("host");
        let first = host.next();
        if (require_host && first.is_none())
            || first.is_some_and(|value| !valid_host(value))
            || host.next().is_some()
        {
            return Err(ReadError::BadRequest);
        }
    }
    request.keep_alive = require_host
        && !request
            .headers("connection")
            .flat_map(|value| value.split(','))
            .any(|option| option.trim().eq_ignore_ascii_case("close"));
    Ok(request)
}

fn request_target<'a>(method: &str, target: &'a str) -> Option<Cow<'a, str>> {
    if !target
        .bytes()
        .all(|byte| matches!(byte, b'!'..=b'~') && byte != b'#')
    {
        return None;
    }
    if method == "CONNECT" {
        let port = target.rsplit_once(':')?.1;
        return (valid_host(target) && valid_port(port)).then_some(Cow::Borrowed(target));
    }
    if target.starts_with('/') || (target == "*" && method == "OPTIONS") {
        return Some(Cow::Borrowed(target));
    }
    let (scheme, absolute) = target.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let (authority, rest) = absolute.split_at(absolute.find(['/', '?']).unwrap_or(absolute.len()));
    if !valid_host(authority) {
        return None;
    }
    Some(match rest.as_bytes().first() {
        Some(b'/') => Cow::Borrowed(rest),
        Some(b'?') => Cow::Owned(weavon_ast::join_text!("/", rest)),
        _ => Cow::Borrowed("/"),
    })
}

fn valid_host(host: &str) -> bool {
    let (name, port) = if let Some(literal) = host.strip_prefix('[') {
        let Some((ip, rest)) = literal.split_once(']') else {
            return false;
        };
        return ip.parse::<Ipv6Addr>().is_ok()
            && (rest.is_empty() || rest.strip_prefix(':').is_some_and(valid_port));
    } else {
        host.split_once(':')
            .map_or((host, None), |(name, port)| (name, Some(port)))
    };
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~!$&'()*+;=%".contains(&byte))
        && port.is_none_or(valid_port)
}

fn valid_port(port: &str) -> bool {
    !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_token(value: &[u8]) -> bool {
    !value.is_empty() && value.iter().copied().all(token_byte)
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn parse_field(line: &[u8]) -> ReadResult<(String, String)> {
    let colon = line
        .iter()
        .position(|&byte| byte == b':')
        .ok_or(ReadError::BadRequest)?;
    let name = &line[..colon];
    let value = line.at(colon + 1..);
    if !is_token(name)
        || value
            .iter()
            .any(|&byte| byte != b'\t' && byte.is_ascii_control())
    {
        return Err(ReadError::BadRequest);
    }
    Ok((
        String::from_utf8_lossy(name).to_ascii_lowercase(),
        String::from_utf8_lossy(value)
            .trim_matches([' ', '\t'])
            .to_owned(),
    ))
}

#[derive(Debug, PartialEq, Eq)]
enum Framing {
    Length(usize),
    Chunked,
}

fn framing(request: &Request, limit: usize) -> ReadResult<Framing> {
    let has_length = request.header("content-length").is_some();
    let mut transfer = request.headers("transfer-encoding");
    if let Some(coding) = transfer.next() {
        if has_length || transfer.next().is_some() || !coding.eq_ignore_ascii_case("chunked") {
            return Err(ReadError::BadRequest);
        }
        return Ok(Framing::Chunked);
    }
    let mut lengths = request
        .headers("content-length")
        .flat_map(|value| value.split(','));
    let Some(length) = lengths.next() else {
        return Ok(Framing::Length(0));
    };
    let length = decimal_length(length)?;
    for other in lengths {
        if decimal_length(other)? != length {
            return Err(ReadError::BadRequest);
        }
    }
    if length.is_empty() {
        return Ok(Framing::Length(0));
    }
    let length: usize = length.parse().map_err(|_| ReadError::BodyLimit)?;
    if length > limit {
        return Err(ReadError::BodyLimit);
    }
    Ok(Framing::Length(length))
}

fn decimal_length(value: &str) -> ReadResult<&str> {
    let value = value.trim_matches([' ', '\t']);
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ReadError::BadRequest);
    }
    Ok(value.trim_start_matches('0'))
}

fn append_bytes(reader: &mut impl Read, body: &mut Vec<u8>, mut count: usize) -> ReadResult<()> {
    let mut buffer = [0; 8192];
    while count > 0 {
        let length = count.min(buffer.len());
        reader.read_exact(buffer.at_mut(..length))?;
        body.extend_from_slice(&buffer[..length]);
        count -= length;
    }
    Ok(())
}

fn read_chunks(reader: &mut impl BufRead, limit: usize) -> ReadResult<Vec<u8>> {
    let mut body = Vec::new();
    let mut line = Vec::new();
    let mut remaining = MAX_FRAMING_BYTES;
    loop {
        read_line(reader, &mut line, &mut remaining, ReadError::HeaderLimit)?;
        let size = chunk_size(&line)?;
        if size == 0 {
            read_trailers(reader, &mut remaining, &mut line)?;
            return Ok(body);
        }
        if size > limit.saturating_sub(body.len()) {
            return Err(ReadError::BodyLimit);
        }
        append_bytes(reader, &mut body, size)?;
        remaining = remaining.checked_sub(2).ok_or(ReadError::HeaderLimit)?;
        let mut end = [0; 2];
        reader.read_exact(&mut end)?;
        if end != *b"\r\n" {
            return Err(ReadError::BadRequest);
        }
    }
}

fn chunk_size(line: &[u8]) -> ReadResult<usize> {
    let (digits, extensions) = line.split_at(
        line.iter()
            .take_while(|byte| byte.is_ascii_hexdigit())
            .count(),
    );
    if digits.is_empty() || !valid_chunk_extensions(extensions) {
        return Err(ReadError::BadRequest);
    }
    let digits = std::str::from_utf8(digits).map_err(|_| ReadError::BadRequest)?;
    usize::from_str_radix(digits, 16).map_err(|_| ReadError::BodyLimit)
}

fn valid_chunk_extensions(mut bytes: &[u8]) -> bool {
    while !bytes.is_empty() {
        let Some(rest) = skip_space(bytes).strip_prefix(b";") else {
            return false;
        };
        let rest = skip_space(rest);
        let name_len = rest.iter().take_while(|&&b| token_byte(b)).count();
        if name_len == 0 {
            return false;
        }
        bytes = rest.at(name_len..);
        if let Some(value) = skip_space(bytes).strip_prefix(b"=") {
            let value = skip_space(value);
            if let Some(quoted) = value.strip_prefix(b"\"") {
                let Some(tail) = quoted_tail(quoted) else {
                    return false;
                };
                bytes = tail;
            } else {
                let length = value.iter().take_while(|&&b| token_byte(b)).count();
                if length == 0 {
                    return false;
                }
                bytes = value.at(length..);
            }
        }
    }
    true
}

fn skip_space(bytes: &[u8]) -> &[u8] {
    bytes.at(bytes
        .iter()
        .take_while(|&&byte| matches!(byte, b' ' | b'\t'))
        .count()..)
}

fn quoted_tail(mut bytes: &[u8]) -> Option<&[u8]> {
    while let Some((&byte, tail)) = bytes.split_first() {
        bytes = tail;
        match byte {
            b'"' => return Some(tail),
            b'\\' => {
                let (&escaped, tail) = tail.split_first()?;
                if escaped.is_ascii_control() && escaped != b'\t' {
                    return None;
                }
                bytes = tail;
            }
            b'\t' => {}
            byte if byte.is_ascii_control() => return None,
            _ => {}
        }
    }
    None
}

fn read_trailers(
    reader: &mut impl BufRead,
    remaining: &mut usize,
    line: &mut Vec<u8>,
) -> ReadResult<()> {
    for index in 0..=MAX_TRAILER_COUNT {
        read_line(reader, line, remaining, ReadError::HeaderLimit)?;
        if line.is_empty() {
            return Ok(());
        }
        if index == MAX_TRAILER_COUNT {
            break;
        }
        let (name, _) = parse_field(line)?;
        if weavon_ast::is_name!(
            name.as_str(),
            "transfer-encoding" | "content-length" | "host"
        ) {
            return Err(ReadError::BadRequest);
        }
    }
    Err(ReadError::HeaderLimit)
}

pub(crate) fn write_response(
    stream: &TcpStream,
    response: Response,
    head: bool,
    deadline: Deadline,
    keep_alive: bool,
) -> io::Result<()> {
    let mut output = Socket { stream, deadline };
    output.write_all(response.head_for(keep_alive).as_bytes())?;
    if !head {
        output.write_all(&response.body)?;
    }
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    /// Review Neon 1.3.1: a client that pauses for more than one second
    /// inside a request with a longer deadline gets its request read.
    #[test]
    fn a_pause_before_the_deadline_does_not_end_the_request() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut client = TcpStream::connect(address).unwrap();
            client.write_all(b"GET /version HTTP/1.1\r\n").unwrap();
            thread::sleep(Duration::from_millis(1_500));
            client.write_all(b"Host: localhost\r\n\r\n").unwrap();
            client
        });
        let (stream, _) = listener.accept().unwrap();
        let request =
            RequestReader::new(&stream, Deadline::new(Duration::from_secs(10))).head(false);
        assert_eq!(
            request.map(|request| request.target),
            Ok("/version".to_owned())
        );
        drop(client.join().unwrap());
    }

    #[test]
    fn only_http_11_without_close_keeps_the_connection() {
        for (bytes, keep_alive) in [
            ("GET / HTTP/1.1\r\nHost: a\r\n\r\n", true),
            (
                "GET / HTTP/1.1\r\nHost: a\r\nConnection: keep-alive\r\n\r\n",
                true,
            ),
            (
                "GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n",
                false,
            ),
            (
                "GET / HTTP/1.1\r\nHost: a\r\nConnection: Upgrade, CLOSE\r\n\r\n",
                false,
            ),
            (
                "GET / HTTP/1.1\r\nHost: a\r\nConnection: x\r\nConnection: close\r\n\r\n",
                false,
            ),
            ("GET / HTTP/1.0\r\n\r\n", false),
            ("GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n", false),
        ] {
            let request = read_head(&mut bytes.as_bytes(), false).unwrap();
            assert_eq!(request.keep_alive, keep_alive, "{bytes:?}");
        }
    }

    #[test]
    fn a_keep_alive_head_has_no_connection_field() {
        let response = Response::empty(200);
        assert_eq!(
            response.head_for(true),
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"
        );
        assert_eq!(
            response.head(),
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }

    #[test]
    fn an_idle_wait_ends_on_close_on_a_stop_and_after_the_idle_time() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut reader = RequestReader::new(&stream, Deadline::new(Duration::from_secs(10)));
        let started = Instant::now();
        assert!(!reader.wait_for_request(Duration::from_millis(250), &AtomicBool::new(false)));
        assert!(started.elapsed() >= Duration::from_millis(250));
        let started = Instant::now();
        assert!(!reader.wait_for_request(Duration::from_secs(10), &AtomicBool::new(true)));
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(started.elapsed() < Duration::from_secs(1));
        }
        (&client).write_all(b"G").unwrap();
        assert!(reader.wait_for_request(Duration::from_secs(5), &AtomicBool::new(false)));
        drop(client);
        let mut rest = Vec::new();
        assert!(reader.0.read_to_end(&mut rest).is_ok());
        assert!(!reader.wait_for_request(Duration::from_secs(5), &AtomicBool::new(false)));
    }

    #[test]
    fn a_pause_past_the_deadline_is_a_timeout() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let request =
            RequestReader::new(&stream, Deadline::new(Duration::from_millis(200))).head(false);
        assert_eq!(request.err(), Some(ReadError::Timeout));
        drop(client);
    }

    #[test]
    fn cors_origin_validation_accepts_schemes_and_wildcard_and_rejects_bad_forms() {
        for good in [
            "*",
            "https://app.example",
            "http://localhost:3000",
            "http://127.0.0.1:8080",
            "http://[::1]:3000",
        ] {
            assert!(is_valid_cors_origin(good), "{good}");
        }
        for bad in [
            "",
            "null",
            "https://app.example/",
            "https://app.example/path",
            "https://user@app.example",
            "https://app.example?a=1",
            "https://app.example#frag",
            "https://app.example:0",
            "https://app.example:70000",
            "https://app.example\r\nX-Injected: 1",
            "ftp://app.example",
            "http://",
            "http://.example",
            "http://example.",
            "http://a..b",
        ] {
            assert!(!is_valid_cors_origin(bad), "{bad}");
        }
    }

    #[test]
    fn cors_policy_omits_native_wildcard_by_default_and_preserves_compat_wildcard() {
        let with_origins = |origins: &[&str]| Request {
            method: "GET".into(),
            target: "/version".into(),
            headers: origins
                .iter()
                .map(|origin| ("origin".into(), (*origin).into()))
                .collect(),
            body: Vec::new(),
            keep_alive: false,
            http_1_1: true,
        };
        let single = with_origins(&["https://app.example"]);
        let duplicate = with_origins(&["https://app.example", "https://other.example"]);
        let none = with_origins(&[]);

        assert_eq!(
            allowed_origin(&single, CompatMode::Pandoc3_14, &[]),
            Some(AllowedOrigin::Wildcard)
        );
        assert_eq!(allowed_origin(&none, CompatMode::Pandoc3_14, &[]), None);

        assert_eq!(allowed_origin(&single, CompatMode::Native, &[]), None);
        let allowlist = vec!["https://app.example".to_owned()];
        assert_eq!(
            allowed_origin(&single, CompatMode::Native, &allowlist),
            Some(AllowedOrigin::Exact("https://app.example"))
        );
        assert_eq!(
            allowed_origin(&duplicate, CompatMode::Native, &allowlist),
            None
        );
        assert_eq!(
            allowed_origin(
                &with_origins(&["https://other.example"]),
                CompatMode::Native,
                &allowlist,
            ),
            None
        );
        let wildcard = vec!["*".to_owned()];
        assert_eq!(
            allowed_origin(&single, CompatMode::Native, &wildcard),
            Some(AllowedOrigin::Wildcard)
        );

        let mut exact = Response::empty(200);
        exact.cors(Cors {
            origin: Some(AllowedOrigin::Exact("https://app.example")),
            vary: true,
        });
        let exact_head = exact.head();
        assert!(
            exact_head.contains("Access-Control-Allow-Origin: https://app.example\r\n"),
            "{exact_head}"
        );
        assert!(exact_head.contains("Vary: Origin\r\n"), "{exact_head}");

        let mut star = Response::empty(200);
        star.cors(Cors {
            origin: Some(AllowedOrigin::Wildcard),
            vary: false,
        });
        let star_head = star.head();
        assert!(
            star_head.contains("Access-Control-Allow-Origin: *\r\n"),
            "{star_head}"
        );
        assert!(!star_head.contains("Vary: Origin\r\n"), "{star_head}");
    }
}
