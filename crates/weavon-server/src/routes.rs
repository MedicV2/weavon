use std::io::{self, Write};
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::json::{JsonError, JsonTape, JsonWriter};
use weavon_core::{CancelToken, Output};

use crate::convert::{self, Conversion, Message};
use crate::http::{self, Cors, Deadline, Request, Response};
use crate::params::Params;
use crate::{ServerConfig, ServerLimits};
use weavon_core::shared::{Quotes, escape_html};

pub(crate) mod ui;

const JSON: &str = "application/json;charset=utf-8";
const PLAIN: &str = "text/plain;charset=utf-8";
const RAW: &str = "application/octet-stream";
/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> `pandoc-server` sends this value, with a hyphen after
/// `charset`, for a CORS error.
const CORS_ERROR: &str = "text/html; charset-utf-8";
const CORS_METHODS: &str = "GET, HEAD, POST";
const CORS_HEADERS: &str = "Content-Type, Accept, Accept-Language, Content-Language";
const MAX_BATCH: usize = 256;

/// The settings of one request: the byte limits, the deadline, the cancel
/// token of its job, and the server mode.
pub(crate) struct Scope<'a> {
    pub limits: ServerLimits,
    pub deadline: Deadline,
    pub cancel: CancelToken,
    pub config: &'a ServerConfig,
}

pub(crate) fn is_conversion_request(request: &Request, native: bool) -> bool {
    let path = request
        .target
        .split_once('?')
        .map_or(request.target.as_str(), |(path, _)| path);
    let path = decode_path(path);
    match (request.method.as_str(), path.as_str()) {
        ("POST", "/" | "/batch") | ("GET" | "HEAD", "/babelmark") => true,
        ("POST", "/v1/convert" | "/v1/diff" | "/v1/chunk" | "/v1/lint") if native => true,
        _ => false,
    }
}

pub(crate) fn route(request: Request, scope: &Scope) -> Response {
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    route_path(&request, path, query, scope)
}

pub(crate) fn route_path(request: &Request, path: &str, query: &str, scope: &Scope) -> Response {
    let Scope {
        limits, deadline, ..
    } = *scope;
    let limit = limits.max_response_bytes;
    if request.method == "OPTIONS"
        && request.header("origin").is_some()
        && let Some(method) = request.header("access-control-request-method")
    {
        let cors = scope.config.cors(request);
        if cors.origin.is_none() {
            let response = if scope.config.compat.is_native() && crate::v1::handles(path) {
                crate::v1::forbidden_origin()
            } else {
                Response::empty(403)
            };
            let mut response = cap_response(response, limit);
            response.cors(cors);
            return response;
        }
        return cap_response(preflight(request, method, cors), limit);
    }

    let path = decode_path(path);
    let native = scope
        .config
        .compat
        .is_native()
        .then(|| crate::v1::route(request, &path, query, scope))
        .flatten();
    let structured = native.is_some();
    let response = match native {
        Some(response) => response,
        None => match (request.method.as_str(), path.as_str()) {
            ("GET" | "HEAD", "/version") => {
                match negotiate(request, &[Media::Plain, Media::Json]) {
                    Some(Media::Json) => json_response(limit, |w| {
                        w.str(weavon::PANDOC_VERSION);
                    }),
                    Some(Media::Plain) => Response::with_body(200, PLAIN, weavon::PANDOC_VERSION),
                    _ => Response::empty(406),
                }
            }
            ("GET" | "HEAD", "/babelmark") => {
                if negotiate(request, &[Media::Json]).is_some() {
                    babelmark(query, scope)
                } else {
                    Response::empty(406)
                }
            }
            ("POST", "/" | "/batch") => post(request, path == "/batch", scope),
            (_, "/" | "/batch" | "/version" | "/babelmark") => Response::empty(405),
            _ => Response::empty(404),
        },
    };

    if deadline.remaining().is_zero() {
        return if structured {
            crate::v1::timed_out()
        } else {
            Response::empty(http::timeout_status(scope.config.compat.is_native()))
        };
    }
    // A `/v1/` error body is a short JSON message, so it goes out even when
    // the response limit is smaller than the message.
    let mut response = if structured && response.status >= 400 {
        response
    } else {
        cap_response(response, limit)
    };
    if !matches!(response.status, 503 | 504) {
        let cors = scope.config.cors(request);
        response.cors(cors);
        if structured && cors.origin.is_some() {
            response.headers.push((
                "Access-Control-Expose-Headers".into(),
                crate::v1::EXPOSED_HEADERS.into(),
            ));
        }
    }
    response
}

pub(crate) fn decode_path(path: &str) -> String {
    let path = path
        .strip_suffix('/')
        .filter(|path| !path.is_empty())
        .unwrap_or(path);
    percent_decode(path, false)
}

fn cap_response(response: Response, limit: usize) -> Response {
    if response.body.len() > limit {
        Response::empty(500)
    } else {
        response
    }
}

fn preflight(request: &Request, method: &str, cors: Cors<'_>) -> Response {
    if !weavon_ast::is_name!(method, "GET" | "HEAD" | "POST") {
        return Response::with_body(
            400,
            CORS_ERROR,
            format!(
                "Method requested in Access-Control-Request-Method of CORS request is not supported; requested: {}; supported are {CORS_METHODS}.",
                escape_html(method, Quotes::Both),
            ),
        );
    }
    let requested: Vec<_> = request
        .headers("access-control-request-headers")
        .flat_map(|value| value.split(',').map(str::trim))
        .filter(|header| !header.is_empty())
        .filter(|header| {
            !CORS_HEADERS
                .split(", ")
                .any(|allowed| allowed.eq_ignore_ascii_case(header))
        })
        .collect();
    if !requested.is_empty() {
        return Response::with_body(
            400,
            CORS_ERROR,
            format!(
                "HTTP header requested in Access-Control-Request-Headers of CORS request is not supported; requested: {}; supported are {CORS_HEADERS}.",
                escape_html(&requested.join(", "), Quotes::Both),
            ),
        );
    }
    let mut response = Response::empty(200);
    response.cors(cors);
    response
        .headers
        .push(("Access-Control-Allow-Methods".into(), CORS_METHODS.into()));
    response
        .headers
        .push(("Access-Control-Allow-Headers".into(), CORS_HEADERS.into()));
    response
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Media {
    Raw,
    Plain,
    Json,
}

impl Media {
    fn mime(self) -> &'static str {
        match self {
            Self::Raw => RAW,
            Self::Plain => "text/plain",
            Self::Json => "application/json",
        }
    }
}

#[derive(Clone, Copy)]
struct Accept<'a> {
    media: &'a str,
    quality: f32,
    utf8: bool,
}

fn accept_fields(request: &Request) -> Vec<Accept<'_>> {
    let mut out = Vec::new();
    for value in request.headers("accept") {
        for item in value.split(',') {
            let mut parts = item.split(';');
            let Some(media) = parts.next().map(str::trim) else {
                continue;
            };
            let mut quality = 1.0;
            let mut utf8 = false;
            let mut ok = true;
            for parameter in parts {
                let Some((name, value)) = parameter.trim().split_once('=') else {
                    ok = false;
                    break;
                };
                if name.trim().eq_ignore_ascii_case("q") {
                    match value.trim().parse() {
                        Ok(q) => quality = q,
                        Err(_) => ok = false,
                    }
                    break;
                }
                if !name.trim().eq_ignore_ascii_case("charset")
                    || !value.trim().trim_matches('"').eq_ignore_ascii_case("utf-8")
                {
                    ok = false;
                    break;
                }
                utf8 = true;
            }
            if ok && (0.0..=1.0).contains(&quality) {
                out.push(Accept {
                    media,
                    quality,
                    utf8,
                });
            }
        }
    }
    out
}

fn specificity(media: &str, offer: &str) -> Option<u8> {
    if media.eq_ignore_ascii_case(offer) {
        Some(2)
    } else if media == "*/*" {
        Some(0)
    } else {
        let (kind, "*") = media.split_once('/')? else {
            return None;
        };
        offer
            .split_once('/')
            .filter(|(major, _)| kind.eq_ignore_ascii_case(major))
            .map(|_| 1)
    }
}

fn acceptable(fields: &[Accept<'_>], offer: Media) -> bool {
    fields
        .iter()
        .filter(|accept| !accept.utf8 || offer != Media::Raw)
        .filter_map(|accept| {
            let rank = specificity(accept.media, offer.mime())?;
            Some(((rank, accept.utf8), accept.quality))
        })
        .max_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.total_cmp(&right.1))
        })
        .is_some_and(|(_, quality)| quality > 0.0)
}

fn negotiate(request: &Request, offers: &[Media]) -> Option<Media> {
    if request.header("accept").is_none() {
        return offers.first().copied();
    }
    // Pandoc tries its representations in server order. A quality of zero
    // excludes a representation, even when a broader range accepts it.
    let fields = accept_fields(request);
    offers
        .iter()
        .copied()
        .find(|&offer| acceptable(&fields, offer))
}

fn post(request: &Request, batch: bool, scope: &Scope) -> Response {
    let limit = scope.limits.max_response_bytes;
    let has_json = request
        .header("content-type")
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
    let offers: &[_] = if batch {
        &[Media::Json]
    } else {
        &[Media::Raw, Media::Plain, Media::Json]
    };
    let Some(media) = negotiate(request, offers) else {
        return Response::empty(406);
    };
    if !has_json {
        let accepts_all = request.header("accept").is_none() || {
            let fields = accept_fields(request);
            offers.iter().all(|&offer| acceptable(&fields, offer))
        };
        return Response::empty(if accepts_all { 415 } else { 406 });
    }
    if batch
        && request
            .body
            .iter()
            .find(|byte| !matches!(byte, b' ' | b'\n' | b'\r' | b'\t'))
            == Some(&b'[')
    {
        let item_ranges = match parse_batch(&request.body) {
            Ok(ranges) => ranges,
            Err(error) => return error_response(400, error),
        };
        return batch_response(&request.body, &item_ranges, scope);
    }
    let tape = match request_json(&request.body, MAX_JSON_VALUES) {
        Ok(tape) => tape,
        Err(error) => return error_response(400, error),
    };
    let value = tape.root();
    if batch {
        return error_response(
            400,
            weavon_ast::join_text!(
                "Error in $: parsing [] failed, expected Array, but encountered ",
                value.type_name()
            ),
        );
    }
    let params = match Params::parse(value, "$") {
        Ok(params) => params,
        Err(error) => return error_response(400, error),
    };
    let output = convert::convert(
        params,
        &mut convert::file_budget(),
        limit,
        scope.limits.max_body_bytes,
        scope.deadline,
        Some(&scope.cancel),
    );
    match media {
        Media::Json => result_json(output, limit),
        Media::Raw | Media::Plain => match output {
            Ok(result) => output_bytes(result, media, limit),
            Err(error) => error_response(500, error.to_string()),
        },
    }
}

const BATCH_LIMIT_ERROR: &str = "The batch has more than 256 requests.";
const TOO_MANY_VALUES_ERROR: &str = "The JSON request has too many values.";

// Preserve the option diagnostics from Params while limiting the size of
// the intermediate JSON tree. A long text field uses only one work unit.
const MAX_JSON_VALUES: usize = 256 << 10;

fn map_json_error(error: JsonError) -> String {
    if error.is_too_many_values() {
        TOO_MANY_VALUES_ERROR.to_owned()
    } else {
        error.to_string()
    }
}

fn request_json(bytes: &[u8], max_values: usize) -> Result<JsonTape<'_>, String> {
    JsonTape::parse_with_max_values(bytes, max_values).map_err(map_json_error)
}

fn parse_batch(bytes: &[u8]) -> Result<Vec<(usize, usize)>, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let raw = text.as_bytes();
    let skip_ws = |mut pos: usize| -> usize {
        while let Some(b' ' | b'\n' | b'\r' | b'\t') = raw.get(pos) {
            pos += 1;
        }
        pos
    };
    let mut pos = skip_ws(0);
    if raw.get(pos) != Some(&b'[') {
        return Err(JsonTape::parse_with_max_values(bytes, MAX_JSON_VALUES)
            .err()
            .map_or_else(|| "expected '['".to_owned(), map_json_error));
    }
    pos = skip_ws(pos + 1);
    if raw.get(pos) == Some(&b']') {
        pos = skip_ws(pos + 1);
        if pos != raw.len() {
            return Err("Trailing garbage".to_owned());
        }
        return Ok(Vec::new());
    }
    if pos >= raw.len() {
        return Err("Unexpected end-of-input, expecting JSON value or ]".to_owned());
    }
    let mut item_ranges = Vec::new();
    let mut remaining = MAX_JSON_VALUES;
    loop {
        let start = pos;
        let (tape, consumed) = JsonTape::parse_prefix_with_max_values(raw.at(pos..), remaining)
            .map_err(map_json_error)?;
        if item_ranges.len() >= MAX_BATCH {
            return Err(BATCH_LIMIT_ERROR.to_owned());
        }
        remaining = remaining.saturating_sub(tape.value_count());
        drop(tape);
        item_ranges.push((start, start + consumed));
        pos = skip_ws(pos + consumed);
        match raw.get(pos) {
            Some(b',') => {
                pos = skip_ws(pos + 1);
            }
            Some(b']') => {
                pos = skip_ws(pos + 1);
                if pos != raw.len() {
                    return Err("Trailing garbage".to_owned());
                }
                return Ok(item_ranges);
            }
            None => return Err("Unexpected end-of-input, expecting , or ]".to_owned()),
            Some(_) => {
                return Err(JsonTape::parse_with_max_values(bytes, MAX_JSON_VALUES)
                    .err()
                    .map_or_else(|| "invalid JSON".to_owned(), map_json_error));
            }
        }
    }
}

fn batch_response(body: &[u8], item_ranges: &[(usize, usize)], scope: &Scope) -> Response {
    let Scope {
        limits, deadline, ..
    } = *scope;
    // Validate every batch item before converting any item, dropping each
    // item's JSON tape immediately so peak memory stays bounded to one item.
    for (index, &(start, end)) in item_ranges.iter().enumerate() {
        let tape = match JsonTape::parse_with_max_values(body.at(start..end), MAX_JSON_VALUES) {
            Ok(tape) => tape,
            Err(error) => return error_response(400, map_json_error(error)),
        };
        if let Err(error) = Params::parse(tape.root(), &weavon_ast::join_text!("$[", index, "]")) {
            return error_response(400, error);
        }
    }
    let mut bytes = BoundedBytes::new(limits.max_response_bytes);
    let mut budget = convert::file_budget();
    let mut write = || -> io::Result<()> {
        bytes.write_all(b"[")?;
        for (index, &(start, end)) in item_ranges.iter().enumerate() {
            if deadline.remaining().is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if index > 0 {
                bytes.write_all(b",")?;
            }
            let tape = JsonTape::parse_with_max_values(body.at(start..end), MAX_JSON_VALUES)
                .map_err(|error| io::Error::other(map_json_error(error)))?;
            let params = Params::parse(tape.root(), &weavon_ast::join_text!("$[", index, "]"))
                .map_err(io::Error::other)?;
            let output = convert::convert(
                params,
                &mut budget,
                bytes.remaining(),
                limits.max_body_bytes,
                deadline,
                Some(&scope.cancel),
            );
            drop(tape);
            let result = json_result(output, bytes.remaining()).ok_or_else(response_limit)?;
            let mut writer = JsonWriter::new();
            result.write_json(&mut writer);
            bytes.write_all(writer.as_str().as_bytes())?;
        }
        bytes.write_all(b"]")
    };
    match write() {
        Ok(()) => Response::with_body(200, JSON, bytes.body),
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            Response::empty(http::timeout_status(scope.config.compat.is_native()))
        }
        Err(_) => Response::empty(500),
    }
}

fn babelmark(query: &str, scope: &Scope) -> Response {
    let limit = scope.limits.max_response_bytes;
    let mut text_val: Option<Option<String>> = None;
    let mut from_val: Option<Option<String>> = None;
    let mut to_val: Option<Option<String>> = None;
    let mut standalone_val: Option<Option<String>> = None;
    for pair in query.split('&') {
        let (key, value) = pair
            .split_once('=')
            .map_or((pair, None), |(key, value)| (key, Some(value)));
        let key = form_decode(key);
        let slot = weavon_ast::match_name! { key.as_str(),
            "text" => &mut text_val,
            "from" => &mut from_val,
            "to" => &mut to_val,
            "standalone" => &mut standalone_val,
            _ => continue,
        };
        if slot.is_none() {
            *slot = Some(value.map(form_decode));
        }
    }
    let Some(text) = text_val.as_ref().and_then(Option::as_deref) else {
        return error_response(400, "Query parameter text is required");
    };
    let mut params = Params::new(text);
    if let Some(from) = from_val.as_ref().and_then(Option::as_deref) {
        params.from = from;
    }
    if let Some(to) = to_val.as_ref().and_then(Option::as_deref) {
        params.to = to;
    }
    params.reader.standalone = standalone_val
        .as_ref()
        .is_some_and(|value| matches!(value.as_deref(), None | Some("" | "1" | "true")));
    match convert::convert(
        params,
        &mut convert::file_budget(),
        limit,
        scope.limits.max_body_bytes,
        scope.deadline,
        Some(&scope.cancel),
    ) {
        Ok(result) if fits(&result.output, true, limit) => {
            let html = result.encoded().0;
            json_response(limit, |w| {
                w.object(|w| {
                    w.field_str("html", &html)
                        .field_str("version", weavon::PANDOC_VERSION);
                });
            })
        }
        Ok(_) => Response::empty(500),
        Err(error) => error_response(500, error.to_string()),
    }
}

fn form_decode(value: &str) -> String {
    percent_decode(value, true)
}

pub(crate) fn percent_decode(value: &str, plus_as_space: bool) -> String {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.as_bytes();
    while let Some((&byte, tail)) = bytes.split_first() {
        bytes = tail;
        match byte {
            b'+' if plus_as_space => decoded.push(b' '),
            b'%' if tail.len() >= 2 => {
                let high = (tail[0] as char).to_digit(16);
                let low = (tail[1] as char).to_digit(16);
                if let (Some(high), Some(low)) = (high, low) {
                    decoded.push((high * 16 + low) as u8);
                    bytes = tail.at(2..);
                } else {
                    decoded.push(byte);
                }
            }
            _ => decoded.push(byte),
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn output_bytes(result: Conversion, media: Media, limit: usize) -> Response {
    if !fits(&result.output, media != Media::Raw, limit) {
        return Response::empty(500);
    }
    match media {
        Media::Raw => Response::with_body(200, RAW, result.output.into_bytes()),
        Media::Plain => Response::with_body(200, PLAIN, result.encoded().0),
        Media::Json => Response::empty(500),
    }
}

fn fits(output: &Output, encode: bool, limit: usize) -> bool {
    match output {
        Output::Text(text) => text.len() <= limit,
        Output::Binary(bytes) if encode => bytes.len().div_ceil(3).saturating_mul(4) <= limit,
        Output::Binary(bytes) => bytes.len() <= limit,
    }
}

enum JsonResult {
    Success {
        output: String,
        base64: bool,
        messages: Vec<Message>,
    },
    Error {
        error: String,
    },
}

impl JsonResult {
    fn write_json(&self, writer: &mut JsonWriter) {
        match self {
            Self::Success {
                output,
                base64,
                messages,
            } => {
                writer.object(|w| {
                    w.field_str("output", output)
                        .field_bool("base64", *base64)
                        .field("messages", |w| {
                            w.array(|w| {
                                for msg in messages {
                                    w.item(|w| msg.write_json(w));
                                }
                            });
                        });
                });
            }
            Self::Error { error } => {
                writer.object(|w| {
                    w.field_str("error", error);
                });
            }
        }
    }
}

fn json_result(output: weavon_core::Result<Conversion>, limit: usize) -> Option<JsonResult> {
    match output {
        Ok(result) if fits(&result.output, true, limit) => {
            let (output, base64, messages) = result.encoded();
            Some(JsonResult::Success {
                output,
                base64,
                messages,
            })
        }
        Ok(_) => None,
        Err(error) => Some(JsonResult::Error {
            error: error.to_string(),
        }),
    }
}

fn result_json(output: weavon_core::Result<Conversion>, limit: usize) -> Response {
    json_result(output, limit).map_or_else(
        || Response::empty(500),
        |result| json_response(limit, |w| result.write_json(w)),
    )
}

fn error_response(status: u16, body: impl Into<Vec<u8>>) -> Response {
    Response {
        status,
        headers: Vec::new(),
        body: body.into(),
    }
}

fn json_response(limit: usize, write: impl FnOnce(&mut JsonWriter)) -> Response {
    let mut write = Some(write);
    json_response_dyn(limit, &mut |w| {
        if let Some(f) = write.take() {
            f(w);
        }
    })
}

#[inline(never)]
fn json_response_dyn(limit: usize, write: &mut dyn FnMut(&mut JsonWriter)) -> Response {
    let mut writer = JsonWriter::new();
    write(&mut writer);
    let body = writer.into_string();
    if body.len() <= limit {
        Response::with_body(200, JSON, body)
    } else {
        Response::empty(500)
    }
}

fn response_limit() -> io::Error {
    io::Error::other("The response exceeds the byte limit.")
}

struct BoundedBytes {
    body: Vec<u8>,
    limit: usize,
}

impl BoundedBytes {
    fn new(limit: usize) -> Self {
        Self {
            body: Vec::new(),
            limit,
        }
    }

    fn remaining(&self) -> usize {
        self.limit - self.body.len()
    }
}

impl Write for BoundedBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining() {
            return Err(response_limit());
        }
        self.body.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn json_value_budget_applies_to_nested_fields() {
    let result = request_json(br#"{"fields":[1,2,3]}"#, 4);
    assert!(matches!(result, Err(error) if error.starts_with(TOO_MANY_VALUES_ERROR)));
}

#[cfg(test)]
#[test]
fn cors_errors_escape_the_requested_method_and_headers() {
    let request = |method: &str, headers: &str| Request {
        method: "OPTIONS".into(),
        target: "/".into(),
        headers: vec![
            ("origin".into(), "http://example.org".into()),
            ("access-control-request-method".into(), method.into()),
            ("access-control-request-headers".into(), headers.into()),
        ],
        body: Vec::new(),
        keep_alive: false,
        http_1_1: true,
    };
    let body = |response: Response| {
        assert_eq!(response.status, 400);
        String::from_utf8(response.body).unwrap_or_default()
    };
    let wildcard = Cors {
        origin: Some(crate::http::AllowedOrigin::Wildcard),
        vary: false,
    };
    let method = body(preflight(&request("<script>", ""), "<script>", wildcard));
    assert!(method.contains("requested: &lt;script&gt;;"), "{method}");
    assert!(!method.contains("<script>"), "{method}");
    let headers = body(preflight(&request("GET", "<script>"), "GET", wildcard));
    assert!(headers.contains("requested: &lt;script&gt;;"), "{headers}");
    assert!(!headers.contains("<script>"), "{headers}");
}

#[cfg(test)]
#[test]
fn native_mode_omits_wildcard_cors_by_default_while_compat_preserves_it() {
    let scope = |config| Scope {
        limits: ServerLimits::default(),
        deadline: Deadline::new(std::time::Duration::from_secs(5)),
        cancel: CancelToken::new(),
        config,
    };
    let header = |response: &Response, key: &str| {
        response
            .headers
            .iter()
            .find_map(|(name, value)| name.eq_ignore_ascii_case(key).then_some(value.as_ref()))
            .map(str::to_owned)
    };
    let get_version = |origin: &str| Request {
        method: "GET".into(),
        target: "/version".into(),
        headers: vec![("origin".into(), origin.into())],
        body: Vec::new(),
        keep_alive: false,
        http_1_1: true,
    };
    let preflight_req = |target: &str, origin: &str| Request {
        method: "OPTIONS".into(),
        target: target.into(),
        headers: vec![
            ("origin".into(), origin.into()),
            ("access-control-request-method".into(), "POST".into()),
            (
                "access-control-request-headers".into(),
                "content-type".into(),
            ),
        ],
        body: Vec::new(),
        keep_alive: false,
        http_1_1: true,
    };

    let compat_cfg = ServerConfig::default();
    let compat_reply = route_path(
        &get_version("https://app.example"),
        "/version",
        "",
        &scope(&compat_cfg),
    );
    assert_eq!(compat_reply.status, 200);
    assert_eq!(
        header(&compat_reply, "Access-Control-Allow-Origin").as_deref(),
        Some("*")
    );
    assert_eq!(header(&compat_reply, "Vary"), None);

    let compat_preflight = route_path(
        &preflight_req("/", "https://app.example"),
        "/",
        "",
        &scope(&compat_cfg),
    );
    assert_eq!(compat_preflight.status, 200);
    assert_eq!(
        header(&compat_preflight, "Access-Control-Allow-Origin").as_deref(),
        Some("*")
    );

    let native_cfg = ServerConfig::default().with_compat(weavon_core::CompatMode::Native);
    let native_reply = route_path(
        &get_version("https://app.example"),
        "/version",
        "",
        &scope(&native_cfg),
    );
    assert_eq!(native_reply.status, 200);
    assert_eq!(header(&native_reply, "Access-Control-Allow-Origin"), None);
    assert_eq!(header(&native_reply, "Vary"), None);

    let native_preflight_root = route_path(
        &preflight_req("/", "https://app.example"),
        "/",
        "",
        &scope(&native_cfg),
    );
    assert_eq!(native_preflight_root.status, 403);
    assert_eq!(
        header(&native_preflight_root, "Access-Control-Allow-Origin"),
        None
    );

    let native_preflight_v1 = route_path(
        &preflight_req("/v1/convert", "https://app.example"),
        "/v1/convert",
        "",
        &scope(&native_cfg),
    );
    assert_eq!(native_preflight_v1.status, 403);
    assert_eq!(
        header(&native_preflight_v1, "Access-Control-Allow-Origin"),
        None
    );
    assert!(
        String::from_utf8_lossy(&native_preflight_v1.body).contains("\"error\""),
        "{}",
        String::from_utf8_lossy(&native_preflight_v1.body)
    );

    let mut allow_cfg = ServerConfig::default().with_compat(weavon_core::CompatMode::Native);
    allow_cfg.cors_allow_origins = vec!["https://app.example".into()];
    let allowed = route_path(
        &get_version("https://app.example"),
        "/version",
        "",
        &scope(&allow_cfg),
    );
    assert_eq!(allowed.status, 200);
    assert_eq!(
        header(&allowed, "Access-Control-Allow-Origin").as_deref(),
        Some("https://app.example")
    );
    assert_eq!(header(&allowed, "Vary").as_deref(), Some("Origin"));

    let allowed_preflight = route_path(
        &preflight_req("/v1/convert", "https://app.example"),
        "/v1/convert",
        "",
        &scope(&allow_cfg),
    );
    assert_eq!(allowed_preflight.status, 200);
    assert_eq!(
        header(&allowed_preflight, "Access-Control-Allow-Origin").as_deref(),
        Some("https://app.example")
    );
    assert_eq!(
        header(&allowed_preflight, "Vary").as_deref(),
        Some("Origin")
    );

    let blocked = route_path(
        &get_version("https://other.example"),
        "/version",
        "",
        &scope(&allow_cfg),
    );
    assert_eq!(blocked.status, 200);
    assert_eq!(header(&blocked, "Access-Control-Allow-Origin"), None);
    assert_eq!(header(&blocked, "Vary").as_deref(), Some("Origin"));

    let blocked_preflight = route_path(
        &preflight_req("/v1/convert", "https://other.example"),
        "/v1/convert",
        "",
        &scope(&allow_cfg),
    );
    assert_eq!(blocked_preflight.status, 403);
    assert_eq!(
        header(&blocked_preflight, "Access-Control-Allow-Origin"),
        None
    );
}
