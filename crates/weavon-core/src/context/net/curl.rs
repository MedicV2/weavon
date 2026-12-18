use std::io;
use std::net::IpAddr;
use std::time::Duration;

use weavon_ast::Text;

use crate::context::{FetchRequest, FetchResponse, Host, ProcessRequest};
use crate::error::Result;

use super::{
    AddressPolicy, MARK, MAX_STDERR_BYTES, Pin, USER_AGENT, header_lines, http_error, http_scheme,
    now, pin_address, system_resolve,
};

/// The arguments of `curl` for one request without redirects. With `pin`,
/// `curl` connects to the checked address only and uses no proxy.
pub(super) fn curl_arguments(
    request: &FetchRequest<'_>,
    idle_timeout: Option<Duration>,
    has_headers: bool,
    pin: Option<&Pin>,
) -> Vec<Text> {
    use crate::shared::{text_from, text_owned, text_words};
    // `-q` must be first: it stops `curl` from reading `.curlrc`.
    let mut arguments = text_words(
        "-q --silent --show-error --globoff --compressed --proto =http,https --proto-redir =http,https --max-redirs 0 --max-filesize",
    );
    arguments.push(text_owned(request.max_bytes.to_string()));
    if idle_timeout.is_some() {
        arguments.push(text_from("--no-buffer"));
    }
    if !request
        .headers
        .iter()
        .any(|(name, _)| name.trim().eq_ignore_ascii_case("user-agent"))
    {
        arguments.push(text_from("--user-agent"));
        arguments.push(text_from(USER_AGENT));
    }
    let mut push_pair = |flag: &str, val: Text| {
        arguments.push(text_from(flag));
        arguments.push(val);
    };
    if let Some(timeout) = request.timeout {
        let seconds = timeout.as_secs_f64().max(0.001);
        push_pair("--max-time", text_owned(format!("{seconds:.3}")));
    }
    let connect_limit = match (request.timeout, idle_timeout) {
        (Some(t), Some(i)) => Some(t.min(i)),
        (Some(t), None) => Some(t),
        (None, Some(i)) => Some(i),
        (None, None) => None,
    };
    if let Some(limit) = connect_limit {
        let seconds = limit.as_secs_f64().clamp(0.001, 30.0);
        push_pair("--connect-timeout", text_owned(format!("{seconds:.3}")));
    }
    if has_headers {
        push_pair("--header", text_from("@-"));
    }
    if request.addresses != AddressPolicy::Any {
        push_pair("--noproxy", text_from("*"));
    }
    if let Some(pin) = pin.filter(|p| !p.is_literal) {
        push_pair("--resolve", text_owned(pin.resolve_argument()));
    }
    push_pair(
        "--write-out",
        text_owned(format!(
            "%{{stderr}}\n{MARK}%{{http_code}}\t%{{content_type}}\t%{{redirect_url}}\t%{{remote_ip}}\n"
        )),
    );
    push_pair("--url", text_from(request.url));
    arguments
}

/// [`curl_arguments`] for the tests of the module `context`.
#[cfg(test)]
pub(crate) fn curl_arguments_for_test(
    request: &FetchRequest<'_>,
    idle_timeout: Option<Duration>,
    pin: Option<&Pin>,
) -> Vec<Text> {
    curl_arguments(request, idle_timeout, false, pin)
}

/// The metadata that `curl -w` gives.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Metadata {
    pub(super) status: u16,
    pub(super) content_type: Option<Text>,
    pub(super) redirect: Option<Text>,
    pub(super) remote_ip: Option<Text>,
}

/// Splits standard error of `curl` into its messages and the metadata.
pub(super) fn split_stderr(stderr: &[u8]) -> (String, Option<Metadata>) {
    let text = String::from_utf8_lossy(stderr);
    let Some(start) = text.rfind(MARK) else {
        return (text.trim().to_owned(), None);
    };
    let (messages, line) = text.split_at(start);
    let mut fields = line
        .get(MARK.len()..)
        .unwrap_or_default()
        .trim_end_matches(['\r', '\n'])
        .split('\t');
    let status = fields
        .next()
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let non_empty = |field: Option<&str>| field.filter(|f| !f.is_empty()).map(Text::from);
    let content_type = non_empty(fields.next());
    let redirect = non_empty(fields.next());
    let remote_ip = non_empty(fields.next());
    (
        messages.trim().to_owned(),
        Some(Metadata {
            status,
            content_type,
            redirect,
            remote_ip,
        }),
    )
}

/// Resolves a host name with the system resolver, enforcing `timeout` when
/// given so a stalled DNS lookup cannot bypass [`FetchRequest::timeout`].
pub(crate) fn system_resolve_with_timeout(
    host: &str,
    port: u16,
    timeout: Option<Duration>,
) -> io::Result<Vec<IpAddr>> {
    let Some(limit) = timeout else {
        return system_resolve(host, port);
    };
    if limit.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the request timed out during host resolution",
        ));
    }
    let host_owned = host.to_owned();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("weavon-dns".to_owned())
        .spawn(move || {
            let _ = tx.send(system_resolve(&host_owned, port));
        })?;
    match rx.recv_timeout(limit) {
        Ok(result) => result,
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the request timed out during host resolution",
        )),
    }
}

/// Sends one request through `curl`, without a redirect. A redirect
/// response gives its absolute target in [`FetchResponse::location`].
///
/// `host` starts the process, so its environment changes (for example a
/// proxy variable) apply. The [`FetchRequest::addresses`] check resolves
/// the host name with the system resolver under [`FetchRequest::timeout`],
/// or under `idle_timeout` without one. `curl` stops when no data arrives
/// for `idle_timeout`.
pub(crate) fn curl_fetch_once<H: Host + ?Sized>(
    host: &mut H,
    request: &FetchRequest<'_>,
    idle_timeout: Option<Duration>,
) -> Result<FetchResponse> {
    let timeout = request.timeout.or(idle_timeout);
    curl_fetch_once_with(host, request, idle_timeout, move |h, p| {
        system_resolve_with_timeout(h, p, timeout)
    })
}

/// [`curl_fetch_once`] with the resolver `resolve`.
pub(crate) fn curl_fetch_once_with<H: Host + ?Sized>(
    host: &mut H,
    request: &FetchRequest<'_>,
    idle_timeout: Option<Duration>,
    resolve: impl FnOnce(&str, u16) -> io::Result<Vec<IpAddr>>,
) -> Result<FetchResponse> {
    let url = request.url;
    if http_scheme(url).is_none() {
        return Err(http_error(url, "only http and https URLs can be fetched"));
    }
    let started = now();
    let pin = pin_address(url, request.addresses, resolve)?;
    let mut effective_request = *request;
    if let (Some(limit), Some(start)) = (request.timeout, started) {
        let elapsed = now().map_or(Duration::ZERO, |t| t.saturating_duration_since(start));
        let left = limit.saturating_sub(elapsed);
        if left.is_zero() {
            return Err(http_error(url, "the request timed out"));
        }
        effective_request.timeout = Some(left);
    }
    let mut headers = header_lines(url, effective_request.headers)?;
    if !effective_request
        .headers
        .iter()
        .any(|(name, _)| name.trim().eq_ignore_ascii_case("accept-encoding"))
    {
        headers.extend_from_slice(b"Accept-Encoding: gzip\n");
    }
    let arguments = curl_arguments(
        &effective_request,
        idle_timeout,
        !headers.is_empty(),
        pin.as_ref(),
    );
    let path_variable = host.environment_variable("PATH").unwrap_or_default();
    let curl = crate::context::start::find_on_absolute_path("curl", &path_variable, host)
        .ok_or_else(|| http_error(url, "the curl program is not available"))?;
    let output = host
        .run_process_with_idle(
            &ProcessRequest {
                program: &curl,
                arguments: &arguments,
                input: &headers,
                working_directory: None,
                environment: &[],
                max_stdout_bytes: Some(request.max_bytes),
                max_stderr_bytes: Some(MAX_STDERR_BYTES),
            },
            idle_timeout,
        )
        .map_err(|error| match error.kind() {
            io::ErrorKind::FileTooLarge => http_error(
                url,
                weavon_ast::join_text!("the response exceeds ", request.max_bytes, " bytes"),
            ),
            io::ErrorKind::TimedOut => http_error(url, error.to_string()),
            io::ErrorKind::NotFound => http_error(url, "the curl program is not available"),
            _ => http_error(url, weavon_ast::join_text!("curl: ", error)),
        })?;
    let (messages, metadata) = split_stderr(&output.stderr);
    if output.exit_code != 0 {
        let message = match output.exit_code {
            63 => weavon_ast::join_text!("the response exceeds ", request.max_bytes, " bytes"),
            _ if messages.is_empty() => {
                weavon_ast::join_text!("curl failed with exit code ", output.exit_code)
            }
            _ => messages,
        };
        return Err(http_error(url, message));
    }
    let metadata =
        metadata.ok_or_else(|| http_error(url, "curl did not report the response status"))?;
    if let Some(pin) = &pin {
        let peer = metadata
            .remote_ip
            .as_deref()
            .and_then(|ip| ip.parse::<IpAddr>().ok());
        if peer != Some(pin.ip) {
            return Err(http_error(
                url,
                "curl connected to an address that was not checked",
            ));
        }
    }
    let location = if (300..400).contains(&metadata.status) {
        metadata.redirect
    } else {
        None
    };
    Ok(FetchResponse {
        status: metadata.status,
        body: output.stdout,
        content_type: metadata.content_type,
        final_url: crate::shared::text_from(url),
        location,
    })
}
