//! HTTP and HTTPS fetches through a `curl` child process.
//!
//! The transport starts `curl` without a shell, for one request at a time.
//! It never lets `curl` follow a redirect: [`follow_redirects`] follows each
//! redirect in Rust, so that a host that checks URLs, such as
//! [`super::PolicyHost`], checks each hop.
//!
//! The headers go to `curl` on standard input (`-H @-`), so that a token in
//! a header does not show in the process list. The status, the content type,
//! the redirect target and the peer address come back on standard error
//! (`-w %{stderr}`).
//!
//! A request with an [`AddressPolicy`] other than [`AddressPolicy::Any`]
//! gets SSRF (server-side request forgery) protection: the host resolves
//! the host name itself, refuses a private, loopback, link-local or
//! metadata address, and makes `curl` connect to the checked address only
//! (`--resolve`, no proxy).

use std::borrow::Cow;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::Text;

use crate::compat::CompatMode;
use crate::error::{Error, Result};

use super::{FetchRequest, FetchResponse};

mod curl;

pub(crate) use curl::curl_fetch_once;
#[cfg(test)]
pub(crate) use curl::{curl_arguments_for_test, curl_fetch_once_with};

/// The network addresses that a fetch can reach.
///
/// ```
/// use std::net::IpAddr;
/// use weavon_core::{AddressPolicy, check_address};
///
/// let ip = |text: &str| text.parse::<IpAddr>().unwrap();
/// assert!(check_address(ip("93.184.216.34"), AddressPolicy::Public));
/// assert!(!check_address(ip("169.254.169.254"), AddressPolicy::Public));
/// assert!(!check_address(ip("::ffff:127.0.0.1"), AddressPolicy::Public));
/// assert!(check_address(ip("127.0.0.1"), AddressPolicy::PublicOrLoopback));
/// assert!(!check_address(ip("10.0.0.1"), AddressPolicy::PublicOrLoopback));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AddressPolicy {
    /// Each address, through the proxy of the environment. This is the
    /// default, as in Pandoc.
    #[default]
    Any,
    /// Public addresses only. The host resolves the host name, refuses the
    /// request when one address is not public, and connects to the checked
    /// address without a proxy, so that a second DNS answer cannot change
    /// the target.
    Public,
    /// Public addresses and loopback addresses (`127.0.0.0/8`, `::1`), with
    /// the checks of [`AddressPolicy::Public`]. Use it only for a page on
    /// the local computer, for example a test server on `127.0.0.1`.
    PublicOrLoopback,
}

/// Host-level address guard enforced on every hop of every HTTP(S) fetch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NetworkGuard {
    /// Permit any address unless a caller requests a stricter [`AddressPolicy`]
    /// (compatibility mode, matching <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->).
    #[default]
    AllowAny,
    /// Native-mode SSRF guard: permit only public addresses on every hop,
    /// except that an exact literal loopback authority (`127.0.0.0/8` or
    /// `[::1]`, exact `host:port`, no trailing dot or alternate IP encodings)
    /// listed here may be reached at that exact authority.
    PublicExceptLoopback(Vec<Text>),
}

impl NetworkGuard {
    /// Builds the network guard for a conversion in `mode` with command-line
    /// `inputs`.
    pub fn for_mode(mode: CompatMode, inputs: &[String]) -> Self {
        if !mode.is_native() {
            return NetworkGuard::AllowAny;
        }
        let mut allowed = Vec::new();
        for input in inputs {
            if let Some(auth) = literal_loopback_authority(input)
                && !allowed
                    .iter()
                    .any(|existing: &Text| existing.as_str() == auth)
            {
                allowed.push(crate::shared::text_owned(auth));
            }
        }
        NetworkGuard::PublicExceptLoopback(allowed)
    }
}

/// Extracts the canonical `(ip, port)` key only when `url` is an `http` or
/// `https` URL whose host is an exact standard literal loopback IP
/// (`127.0.0.0/8` or `[::1]`) with no credentials, trailing dot, percent
/// encoding, numeric shorthand, or IPv4-mapped IPv6 form.
fn literal_loopback_authority(url: &str) -> Option<String> {
    let scheme = http_scheme(url)?;
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains(['@', '%', '\\']) {
        return None;
    }
    let default_port: u16 = if scheme == "https" { 443 } else { 80 };
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']')?;
        let port = match after {
            "" => default_port,
            _ => {
                let digits = after.strip_prefix(':')?;
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let p: u16 = digits.parse().ok()?;
                if p == 0 {
                    return None;
                }
                p
            }
        };
        let ip: Ipv6Addr = host.parse().ok()?;
        if !ip.is_loopback() {
            return None;
        }
        Some(weavon_ast::join_text!("[", ip, "]:", port))
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((h, digits)) => {
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let p: u16 = digits.parse().ok()?;
                if p == 0 {
                    return None;
                }
                (h, p)
            }
            None => (authority, default_port),
        };
        if host.ends_with('.') {
            return None;
        }
        let ip: Ipv4Addr = host.parse().ok()?;
        if !ip.is_loopback() {
            return None;
        }
        Some(weavon_ast::join_text!(ip, ":", port))
    }
}

/// Single decision point for the [`AddressPolicy`] of every network hop.
///
/// Under [`NetworkGuard::PublicExceptLoopback`] (native mode), callers can
/// tighten the policy (for example to [`AddressPolicy::Public`]), never weaken
/// it: any hop whose authority does not match a permitted literal loopback
/// authority receives [`AddressPolicy::Public`].
pub fn effective_address_policy(
    guard: &NetworkGuard,
    requested: AddressPolicy,
    url: &str,
) -> AddressPolicy {
    match guard {
        NetworkGuard::AllowAny => requested,
        NetworkGuard::PublicExceptLoopback(allowed) => {
            if requested == AddressPolicy::Public {
                return AddressPolicy::Public;
            }
            if literal_loopback_authority(url)
                .is_some_and(|auth| allowed.iter().any(|item| item.as_str() == auth))
            {
                AddressPolicy::PublicOrLoopback
            } else {
                AddressPolicy::Public
            }
        }
    }
}

/// Rejects credentials and blocked loopback/metadata hostnames under a native
/// [`NetworkGuard`] before any DNS query or network connection is made.
pub(crate) fn check_native_url_guard(guard: &NetworkGuard, url: &str) -> Result<()> {
    let NetworkGuard::PublicExceptLoopback(_) = guard else {
        return Ok(());
    };
    let Some(rest) = url.split_once("://").map(|(_, rest)| rest) else {
        return Err(http_error(url, "only http and https URLs can be fetched"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err(http_error(url, "URL has an empty host"));
    }
    if authority.contains('@') {
        return Err(http_error(url, "URL must not contain credentials"));
    }
    if authority.contains(['%', '\\']) {
        return Err(http_error(
            url,
            "URL host contains a character that is not permitted",
        ));
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed
            .split_once(']')
            .map(|(h, _)| h)
            .ok_or_else(|| http_error(url, "URL has an invalid host"))?
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(http_error(url, "URL has an empty host"));
    }
    if normalized == "localhost" || normalized.ends_with(".localhost") {
        return Err(http_error(
            url,
            weavon_ast::join_text!("blocked loopback host '", host, "'"),
        ));
    }
    if weavon_ast::is_name!(
        normalized.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "instance-data.ec2.internal"
    ) || normalized.ends_with(".internal")
        || normalized.ends_with(".local")
    {
        return Err(http_error(
            url,
            weavon_ast::join_text!("blocked metadata host '", host, "'"),
        ));
    }
    Ok(())
}

/// Resolves a relative resource reference (such as `img.png`, `sub/a.png`,
/// `/a.png`, or `//host/a.png`) against `source_url` when `source_url` is an
/// `http://` or `https://` URL and `source` has no URI scheme.
pub fn resolve_resource_url(source_url: Option<&str>, source: &str) -> Option<String> {
    let base = source_url.filter(|url| http_scheme(url).is_some())?;
    let has_scheme = source.split_once(':').is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    });
    if has_scheme {
        return None;
    }
    resolve_redirect(base, source).filter(|url| http_scheme(url).is_some())
}

/// Result of classifying a non-web resource reference for local lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalResource {
    /// A plain relative or absolute path with `%XX` escapes decoded.
    Path(String),
    /// A path extracted from a valid `file:` URI.
    FileUri {
        /// The filesystem path to open.
        path: String,
        /// `true` when the URI carried an authority (`file://...`) or an
        /// absolute path.
        absolute: bool,
    },
    /// A `file:` URI that cannot resolve to a local file (malformed percent
    /// escape, missing path after authority, or non-local authority in native
    /// mode).
    InvalidFileUri,
    /// A syntactically valid URI with an unsupported non-web, non-file scheme
    /// (for example `zzz:a%20b.png`).
    InvalidScheme,
}

impl LocalResource {
    /// Returns the filesystem path when the reference resolved to a local file.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Path(path) | Self::FileUri { path, .. } => Some(path),
            Self::InvalidFileUri | Self::InvalidScheme => None,
        }
    }

    /// Returns the path used to infer the file extension and MIME type of a
    /// local resource.
    ///
    /// For a plain local reference (`a%2epng`), extension inference reads the
    /// decoded name (`a.png`). For a `file:` URI in compat mode
    /// (`file:///w/a%20b.png?q#f`), <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->
    /// inspects the raw URI including any query or fragment, while native mode
    /// inspects the decoded path.
    pub fn mime_source<'a>(&'a self, raw: &'a str, mode: CompatMode) -> &'a str {
        match self {
            Self::Path(path) => path,
            Self::FileUri { path, .. } => {
                if mode.is_native() {
                    path
                } else {
                    raw
                }
            }
            Self::InvalidFileUri | Self::InvalidScheme => raw,
        }
    }
}

/// Returns Pandoc's `InvalidUrlException` detail for an unsupported URI scheme.
pub fn invalid_scheme_message(url: &str) -> String {
    weavon_ast::join_text!(
        "InvalidUrlException ",
        crate::shared::show_string(url),
        " \"Invalid scheme\""
    )
}

/// Classifies a non-web resource reference for local filesystem lookup, as
/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> and RFC 8089 specify.
///
/// A plain reference has each `%XX` escape decoded so `a%20b/1.png` names
/// `a b/1.png` and `a%2epng` names `a.png`. Single-letter prefixes such as
/// `C:/a%20b.png` and colons after a path separator (`sub/a:b.png`) stay plain
/// local paths.
///
/// A `file:` URI requires valid `%XX` escapes. Compat mode drops the authority
/// and keeps percent escapes as Pandoc does. Native mode enforces RFC 8089
/// authority rules (only an empty authority or `localhost`, case-insensitive,
/// refers to the local filesystem) and decodes `%XX` escapes.
///
/// Any other syntactically valid URI scheme of two or more characters returns
/// [`LocalResource::InvalidScheme`].
pub fn local_resource(source: &str, mode: CompatMode) -> LocalResource {
    let scheme_parts = source.split_once(':').filter(|(scheme, _)| {
        scheme.len() > 1
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    });
    let Some((scheme, rest)) = scheme_parts else {
        return LocalResource::Path(crate::shared::percent_decode(source));
    };
    if !scheme.eq_ignore_ascii_case("file") {
        if has_valid_uri_escapes(rest) {
            return LocalResource::InvalidScheme;
        }
        return LocalResource::Path(crate::shared::percent_decode(source));
    }
    if !has_valid_uri_escapes(rest) {
        return LocalResource::InvalidFileUri;
    }
    let path_part = rest.split(['?', '#']).next().unwrap_or(rest);
    let (raw_path, has_authority) = if let Some(after_slashes) = path_part.strip_prefix("//") {
        let Some(start) = after_slashes.find('/') else {
            return LocalResource::InvalidFileUri;
        };
        let authority = after_slashes.at(..start);
        if mode.is_native() && !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost")
        {
            return LocalResource::InvalidFileUri;
        }
        (after_slashes.at(start..), true)
    } else {
        (path_part, false)
    };
    let raw_path = without_root_before_drive(raw_path);
    let path = if mode.is_native() {
        crate::shared::percent_decode(raw_path)
    } else {
        raw_path.replace(' ', "%20")
    };
    let absolute =
        has_authority || path.starts_with('/') || std::path::Path::new(&path).is_absolute();
    LocalResource::FileUri { path, absolute }
}

fn has_valid_uri_escapes(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if !bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                || !bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit)
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

/// On Windows the path `/C:/a` of `file:///C:/a` names `C:/a`.
fn without_root_before_drive(path: &str) -> &str {
    match path.as_bytes() {
        [b'/', drive, b':', ..] if cfg!(windows) && drive.is_ascii_alphabetic() => &path[1..],
        _ => path,
    }
}

/// Returns `true` when `policy` permits a connection to `ip`.
///
/// [`AddressPolicy::Public`] refuses the unspecified, private, shared
/// (`100.64.0.0/10`), loopback, link-local (also the cloud metadata
/// address `169.254.169.254`), documentation, benchmark, multicast and
/// reserved ranges. An IPv6 address that holds an IPv4 address (mapped,
/// compatible, NAT64 or 6to4) gets the check of that IPv4 address.
pub fn check_address(ip: IpAddr, policy: AddressPolicy) -> bool {
    let loopback = policy == AddressPolicy::PublicOrLoopback;
    match policy {
        AddressPolicy::Any => true,
        AddressPolicy::Public | AddressPolicy::PublicOrLoopback => match ip {
            IpAddr::V4(v4) => public_ipv4(v4, loopback),
            IpAddr::V6(v6) => public_ipv6(v6, loopback),
        },
    }
}

fn public_ipv4(ip: Ipv4Addr, loopback: bool) -> bool {
    if ip.is_loopback() {
        return loopback;
    }
    let [a, b, c, _] = ip.octets();
    let blocked = a == 0
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240;
    !blocked
}

fn public_ipv6(ip: Ipv6Addr, loopback: bool) -> bool {
    if ip.is_loopback() {
        return loopback;
    }
    if ip.is_unspecified() {
        return false;
    }
    let segments = ip.segments();
    let [s0, s1, ..] = segments;
    let embedded = |high: u16, low: u16| {
        let [a, b] = high.to_be_bytes();
        let [c, d] = low.to_be_bytes();
        Ipv4Addr::new(a, b, c, d)
    };
    // `::ffff:a.b.c.d` (mapped) and `::a.b.c.d` (compatible).
    if segments[..5] == [0; 5] && (segments[5] == 0xffff || segments[5] == 0) {
        return public_ipv4(embedded(segments[6], segments[7]), loopback);
    }
    // NAT64 `64:ff9b::/96`.
    if s0 == 0x64 && s1 == 0xff9b && segments[2..6] == [0; 4] {
        return public_ipv4(embedded(segments[6], segments[7]), loopback);
    }
    // 6to4 `2002::/16` holds the IPv4 address in the next 32 bits.
    if s0 == 0x2002 {
        return public_ipv4(embedded(s1, segments[2]), loopback);
    }
    let blocked = (s0 & 0xfe00) == 0xfc00 // unique local
        || (s0 & 0xffc0) == 0xfe80 // link-local
        || (s0 & 0xffc0) == 0xfec0 // site-local
        || (s0 & 0xff00) == 0xff00 // multicast
        || (s0 == 0x64 && s1 == 0xff9b) // local NAT64
        || (s0 == 0x100 && segments[1..4] == [0; 3]) // discard
        || (s0 == 0x2001 && s1 == 0) // Teredo
        || (s0 == 0x2001 && s1 == 0x0db8); // documentation
    !blocked
}

/// The host and the port of an `http` or `https` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    /// The host as `curl` sees it: lowercase, an IPv6 address without
    /// brackets.
    host: String,
    port: u16,
    /// The address, when the host is an IP address.
    literal: Option<IpAddr>,
}

/// Returns the host and the port of `url`, or the reason why the URL is
/// not safe for a request with SSRF protection: a `%` in the host (for
/// example the IPv6 zone `[fe80::1%25en0]`), a host that is not ASCII, or
/// a number that `curl` reads as an IPv4 address in a form other than
/// `a.b.c.d` (for example `0x7f000001`, `2130706433` or `127.1`).
fn target(url: &str) -> std::result::Result<Target, String> {
    let scheme = http_scheme(url).ok_or("only http and https URLs can be fetched")?;
    let rest = url.split_once("://").map_or("", |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    if host_port.contains(['%', '\\']) {
        return Err(weavon_ast::join_text!(
            "the host of ",
            url,
            " has a character that is not permitted"
        ));
    }
    let (host, port) = if let Some(bracketed) = host_port.strip_prefix('[') {
        let (address, after) = bracketed
            .split_once(']')
            .ok_or_else(|| weavon_ast::join_text!("the host of ", url, " is not valid"))?;
        let port = match after {
            "" => None,
            _ => Some(
                after
                    .strip_prefix(':')
                    .ok_or_else(|| weavon_ast::join_text!("the host of ", url, " is not valid"))?,
            ),
        };
        (address, port)
    } else {
        match host_port.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        }
    };
    let port = match port {
        None | Some("") => {
            if scheme == "https" {
                443
            } else {
                80
            }
        }
        Some(digits) => digits
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0 && digits.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| weavon_ast::join_text!("the port of ", url, " is not valid"))?,
    };
    if host.is_empty() || !host.is_ascii() {
        return Err(weavon_ast::join_text!("the host of ", url, " is not valid"));
    }
    let host = host.to_ascii_lowercase();
    if host_port.starts_with('[') {
        let ip: Ipv6Addr = host
            .parse()
            .map_err(|_| weavon_ast::join_text!("the host of ", url, " is not valid"))?;
        return Ok(Target {
            host,
            port,
            literal: Some(IpAddr::V6(ip)),
        });
    }
    let bare = host.trim_end_matches('.');
    if let Ok(ip) = bare.parse::<Ipv4Addr>() {
        return Ok(Target {
            host,
            port,
            literal: Some(IpAddr::V4(ip)),
        });
    }
    // As the URL standard and `curl` do, a host whose last label is a
    // number is an IPv4 address; only the form `a.b.c.d` is permitted.
    let last = bare.rsplit('.').next().unwrap_or_default();
    let numeric = !last.is_empty()
        && (last.bytes().all(|b| b.is_ascii_digit())
            || last
                .strip_prefix("0x")
                .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit())));
    if numeric {
        return Err(weavon_ast::join_text!(
            "the host of ",
            url,
            " is an IP address in a form that is not permitted"
        ));
    }
    Ok(Target {
        host,
        port,
        literal: None,
    })
}

/// The address that `curl` must connect to for a host name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pin {
    host: String,
    port: u16,
    ip: IpAddr,
    is_literal: bool,
}

impl Pin {
    /// The value of `curl --resolve`: `host:port:address` (used only for DNS
    /// hostnames, never for literal IP addresses).
    fn resolve_argument(&self) -> String {
        match self.ip {
            IpAddr::V4(ip) => format!("{}:{}:{ip}", self.host, self.port),
            IpAddr::V6(ip) => format!("{}:{}:[{ip}]", self.host, self.port),
        }
    }
}

/// Checks the target of `url` with `policy` and returns the address that
/// the request must use. `resolve` gives the addresses of a host name.
/// [`AddressPolicy::Any`] gives `None` without a check. Each address of
/// the name must pass, so that a DNS answer with one private address
/// cannot reach it.
pub(crate) fn pin_address(
    url: &str,
    policy: AddressPolicy,
    resolve: impl FnOnce(&str, u16) -> io::Result<Vec<IpAddr>>,
) -> Result<Option<Pin>> {
    if policy == AddressPolicy::Any {
        return Ok(None);
    }
    let target = target(url).map_err(|message| http_error(url, message))?;
    let is_literal = target.literal.is_some();
    let addresses = match target.literal {
        Some(ip) => vec![ip],
        None => resolve(target.host.trim_end_matches('.'), target.port).map_err(|error| {
            http_error(
                url,
                weavon_ast::join_text!("cannot resolve the host: ", error),
            )
        })?,
    };
    let first = *addresses
        .first()
        .ok_or_else(|| http_error(url, "the host has no address"))?;
    if let Some(blocked) = addresses.iter().find(|ip| !check_address(**ip, policy)) {
        return Err(http_error(
            url,
            weavon_ast::join_text!(
                "the address ",
                blocked,
                " of the host is not a public address"
            ),
        ));
    }
    Ok(Some(Pin {
        host: target.host,
        port: target.port,
        ip: first,
        is_literal,
    }))
}

/// Resolves a host name with the resolver of the system.
pub(crate) fn system_resolve(host: &str, port: u16) -> io::Result<Vec<IpAddr>> {
    use std::net::ToSocketAddrs;
    Ok((host, port)
        .to_socket_addrs()?
        .map(|address| address.ip())
        .collect())
}

/// The non-credential request headers kept across a cross-origin redirect.
/// All other caller-supplied headers (`Authorization`, `Cookie`,
/// `Proxy-Authorization`, and custom headers such as `X-Api-Key`) are dropped
/// when a redirect crosses scheme, host, or port.
const SAFE_CROSS_ORIGIN_HEADERS: [&str; 6] = [
    "accept",
    "accept-language",
    "accept-encoding",
    "user-agent",
    "cache-control",
    "pragma",
];

/// The scheme, the host and the port of a URL, in lowercase, with the
/// default port of the scheme. `None` for a URL without them.
fn origin(url: &str) -> Option<(String, String, u16)> {
    let scheme = http_scheme(url)?;
    let target = target(url).ok();
    match target {
        Some(target) => Some((scheme.to_owned(), target.host, target.port)),
        // A host that SSRF protection refuses still has an origin.
        None => {
            let rest = url.split_once("://")?.1;
            let authority = rest.split(['/', '?', '#']).next()?;
            Some((scheme.to_owned(), authority.to_ascii_lowercase(), 0))
        }
    }
}

/// Returns the current time, or `None` where the platform has no clock
/// (WebAssembly without a system interface). Without a clock, each hop
/// keeps the full time limit.
fn now() -> Option<Instant> {
    if cfg!(all(target_arch = "wasm32", target_os = "unknown")) {
        None
    } else {
        Some(Instant::now())
    }
}

/// The `User-Agent` of a request that has no such header.
pub(crate) const USER_AGENT: &str = concat!("weavon/", env!("CARGO_PKG_VERSION"));

/// The start of the line that `curl -w` writes with the metadata.
const MARK: &str = "\u{1}weavon-fetch\t";

/// The largest number of standard error bytes from `curl`.
const MAX_STDERR_BYTES: u64 = 64 << 10;

/// Returns an HTTP error for `url` with `message`.
pub(crate) fn http_error(url: &str, message: impl AsRef<str>) -> Error {
    http_error_str(url, message.as_ref())
}

#[inline(never)]
fn http_error_str(url: &str, message: &str) -> Error {
    Error::Http {
        url: crate::shared::text_from(url),
        message: crate::shared::text_from(message),
    }
}

/// Returns the lowercase scheme of an absolute `http` or `https` URL, or
/// `None` for each other text. A URL with white space or an ASCII control
/// character gives `None`.
pub(crate) fn http_scheme(url: &str) -> Option<&'static str> {
    if url.contains(|c: char| c.is_ascii_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if rest.is_empty() {
        return None;
    }
    if scheme.eq_ignore_ascii_case("http") {
        Some("http")
    } else if scheme.eq_ignore_ascii_case("https") {
        Some("https")
    } else {
        None
    }
}

/// Fetches `request` and follows each redirect in Rust, up to
/// [`FetchRequest::max_redirects`].
///
/// `check` approves each URL before its request, also the first one, and
/// `hop` sends one request without a redirect. A redirect target is
/// resolved against the URL of its response. A redirect to a scheme other
/// than `http` or `https` fails.
///
/// [`FetchRequest::timeout`] is the limit of the full chain: each hop gets
/// the time that is left. A redirect to another origin (scheme, host or
/// port) removes the headers `Authorization`, `Cookie` and
/// `Proxy-Authorization` from that hop and from each next hop.
///
/// ```
/// use weavon_core::{FetchRequest, FetchResponse, follow_redirects};
///
/// let request = FetchRequest::new("https://a.example/start", &[]);
/// let response = follow_redirects(
///     &request,
///     |hop| {
///         let location = (hop.url == "https://a.example/start").then(|| "/end".into());
///         Ok(FetchResponse {
///             status: if location.is_some() { 302 } else { 200 },
///             body: Vec::new(),
///             content_type: None,
///             final_url: hop.url.into(),
///             location,
///         })
///     },
///     |_url| Ok(()),
/// )
/// .unwrap();
/// assert_eq!(response.final_url, "https://a.example/end");
/// ```
///
/// # Errors
///
/// Gives the error of `check` or `hop`, or [`Error::Http`] for a bad
/// redirect target or for too many redirects.
pub fn follow_redirects(
    request: &FetchRequest<'_>,
    mut hop: impl FnMut(&FetchRequest<'_>) -> Result<FetchResponse>,
    mut check: impl FnMut(&str) -> Result<()>,
) -> Result<FetchResponse> {
    let mut url = request.url.to_owned();
    let mut redirects = 0u32;
    let mut headers = Cow::Borrowed(request.headers);
    let deadline = request
        .timeout
        .and_then(|timeout| now().and_then(|start| start.checked_add(timeout)));
    loop {
        check(&url)?;
        let timeout = match deadline {
            Some(deadline) => {
                let left = now().map_or(Duration::ZERO, |now| {
                    deadline.saturating_duration_since(now)
                });
                if left.is_zero() {
                    return Err(http_error(request.url, "the fetch exceeded its time limit"));
                }
                Some(left)
            }
            None => request.timeout,
        };
        let mut response = hop(&FetchRequest {
            url: &url,
            headers: &headers,
            timeout,
            ..request.no_redirects()
        })?;
        response.final_url = crate::shared::text_from(url.as_str());
        if !response.is_redirect() {
            response.location = None;
            return Ok(response);
        }
        if request.max_redirects == 0 {
            return Ok(response);
        }
        let location = response.location.clone().unwrap_or_default();
        if redirects >= request.max_redirects {
            return Err(http_error(
                request.url,
                weavon_ast::join_text!(
                    "too many redirects (more than ",
                    request.max_redirects,
                    ")"
                ),
            ));
        }
        let next = resolve_redirect(&url, &location)
            .filter(|next| http_scheme(next).is_some())
            .ok_or_else(|| {
                http_error(
                    &url,
                    weavon_ast::join_text!("the redirect target ", location, " is not valid"),
                )
            })?;
        redirects += 1;
        if origin(&next) != origin(&url) {
            let kept: Vec<(Text, Text)> = headers
                .iter()
                .filter(|(name, _)| {
                    SAFE_CROSS_ORIGIN_HEADERS
                        .iter()
                        .any(|safe| name.trim().eq_ignore_ascii_case(safe))
                })
                .cloned()
                .collect();
            headers = Cow::Owned(kept);
        }
        url = next;
    }
}

/// Resolves the redirect target `location` against the absolute URL
/// `base`, as RFC 3986 section 5.2 resolves a reference. Returns `None`
/// when `base` has no scheme and authority or when `location` has white
/// space or a control character.
///
/// ```
/// use weavon_core::resolve_redirect;
///
/// let base = "https://example.org/a/b?q";
/// assert_eq!(resolve_redirect(base, "c").as_deref(), Some("https://example.org/a/c"));
/// assert_eq!(resolve_redirect(base, "../d").as_deref(), Some("https://example.org/d"));
/// assert_eq!(resolve_redirect(base, "//other.org/").as_deref(), Some("https://other.org/"));
/// assert_eq!(resolve_redirect(base, "http://x.org").as_deref(), Some("http://x.org"));
/// ```
pub fn resolve_redirect(base: &str, location: &str) -> Option<String> {
    let location = location.trim_matches(|c: char| c == ' ' || c == '\t');
    if location.contains(|c: char| c.is_ascii_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, after_scheme) = base.split_once("://")?;
    // A reference with its own scheme is absolute.
    if let Some((target_scheme, _)) = location.split_once(':')
        && !target_scheme.is_empty()
        && target_scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        && target_scheme.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return Some(location.to_owned());
    }
    if let Some(rest) = location.strip_prefix("//") {
        return Some(format!("{scheme}://{rest}"));
    }
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let (authority, base_rest) = after_scheme.split_at(authority_end);
    let base_path_end = base_rest.find(['?', '#']).unwrap_or(base_rest.len());
    let (base_path, base_tail) = base_rest.split_at(base_path_end);
    let base_query = base_tail.split('#').next().unwrap_or_default();
    let origin = format!("{scheme}://{authority}");
    let (path, tail) = match location.find(['?', '#']) {
        Some(index) => location.split_at(index),
        None => (location, ""),
    };
    let merged = if path.is_empty() {
        let tail = if tail.is_empty() || tail.starts_with('#') {
            weavon_ast::join_text!(base_query, tail)
        } else {
            tail.to_owned()
        };
        return Some(format!("{origin}{base_path}{tail}"));
    } else if path.starts_with('/') {
        path.to_owned()
    } else if base_path.is_empty() {
        weavon_ast::join_text!("/", path)
    } else {
        let directory = base_path.rsplit_once('/').map_or("", |(dir, _)| dir);
        weavon_ast::join_text!(directory, "/", path)
    };
    Some(format!("{origin}{}{tail}", remove_dot_segments(&merged)))
}

/// Removes each `.` and `..` segment of an absolute path, as RFC 3986
/// section 5.2.4 does.
fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    let last = segments.len().saturating_sub(1);
    let mut ends_with_directory = false;
    for (index, segment) in segments.iter().enumerate() {
        ends_with_directory = false;
        match *segment {
            "." => ends_with_directory = index == last,
            ".." => {
                out.pop();
                ends_with_directory = index == last;
            }
            other => out.push(other),
        }
    }
    let mut result = String::with_capacity(path.len());
    for segment in &out {
        result.push('/');
        result.push_str(segment);
    }
    if ends_with_directory || result.is_empty() {
        result.push('/');
    }
    result
}

/// Returns the header lines for `curl -H @-`, one `Name: value` per line.
/// A header name must be an HTTP token; a value must not have a line
/// break or NUL, so that a header cannot add another header.
fn header_lines(url: &str, headers: &[(Text, Text)]) -> Result<Vec<u8>> {
    let mut lines = Vec::new();
    for (name, value) in headers {
        let token = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
        if !token || value.contains(['\r', '\n', '\0']) {
            return Err(http_error(
                url,
                weavon_ast::join_text!("the request header ", name, " is not valid"),
            ));
        }
        lines.extend_from_slice(name.as_bytes());
        lines.extend_from_slice(b": ");
        lines.extend_from_slice(value.trim().as_bytes());
        lines.push(b'\n');
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::curl::{Metadata, curl_arguments, split_stderr};
    use super::*;
    use crate::context::Host;

    fn response(status: u16, location: Option<&str>) -> FetchResponse {
        FetchResponse {
            status,
            body: b"body".to_vec(),
            content_type: None,
            final_url: Text::default(),
            location: location.map(Text::from),
        }
    }

    #[test]
    fn redirect_targets_resolve_as_rfc_3986_references() {
        let base = "http://a/b/c/d;p?q";
        for (reference, expected) in [
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("#s", "http://a/b/c/d;p?q#s"),
            ("g#s", "http://a/b/c/g#s"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("./", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../g", "http://a/g"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("g.", "http://a/b/c/g."),
            ("https://x.org/p", "https://x.org/p"),
            ("file:///etc/passwd", "file:///etc/passwd"),
        ] {
            assert_eq!(
                resolve_redirect(base, reference).as_deref(),
                Some(expected),
                "{reference}"
            );
        }
        assert_eq!(
            resolve_redirect("http://a", "b").as_deref(),
            Some("http://a/b")
        );
        assert_eq!(resolve_redirect("no-scheme", "b"), None);
        assert_eq!(resolve_redirect(base, "a\nb"), None);
    }

    #[test]
    fn each_hop_passes_the_check_and_a_bad_target_fails() {
        let request = FetchRequest::new("https://a.example/1", &[]);
        let mut checked = Vec::new();
        let result = follow_redirects(
            &request,
            |hop| {
                assert_eq!(hop.max_redirects, 0);
                Ok(match hop.url {
                    "https://a.example/1" => response(301, Some("https://b.example/2")),
                    "https://b.example/2" => response(302, Some("/3")),
                    _ => response(200, None),
                })
            },
            |url| {
                checked.push(url.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(result.final_url, "https://b.example/3");
        assert_eq!(
            checked,
            [
                "https://a.example/1",
                "https://b.example/2",
                "https://b.example/3"
            ]
        );

        let denied = follow_redirects(
            &request,
            |_| Ok(response(302, Some("http://169.254.169.254/latest"))),
            |url| {
                if url.contains("169.254") {
                    Err(http_error(url, "denied"))
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(denied, Err(Error::Http { message, .. }) if message == "denied"));

        let file = follow_redirects(
            &request,
            |_| Ok(response(302, Some("file:///etc/passwd"))),
            |_| Ok(()),
        );
        assert!(file.is_err());

        let endless =
            follow_redirects(&request, |hop| Ok(response(302, Some(hop.url))), |_| Ok(()));
        let Err(Error::Http { message, .. }) = endless else {
            panic!("an endless redirect must fail");
        };
        assert!(message.contains("too many redirects"));

        let single = follow_redirects(
            &request.no_redirects(),
            |_| Ok(response(302, Some("https://c.example/"))),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(single.location.as_deref(), Some("https://c.example/"));
    }

    #[test]
    fn a_header_cannot_add_a_line_and_the_url_stays_last() {
        let ok = header_lines("u", &[("Authorization".into(), "Bearer t".into())]).unwrap();
        assert_eq!(ok, b"Authorization: Bearer t\n");
        assert!(header_lines("u", &[("A".into(), "x\r\nB: y".into())]).is_err());
        assert!(header_lines("u", &[("A: b".into(), "x".into())]).is_err());
        assert!(header_lines("u", &[("".into(), "x".into())]).is_err());

        let request = FetchRequest::new("https://example.org/-o", &[]);
        let arguments = curl_arguments(
            &request,
            Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
            true,
            None,
        );
        assert!(arguments.iter().any(|arg| arg == "--user-agent"));

        let custom_ua = [(Text::from("User-Agent"), Text::from("pandoc/3.14"))];
        let custom_req = FetchRequest::new("https://example.org/a", &custom_ua);
        let custom_args = curl_arguments(
            &custom_req,
            Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
            true,
            None,
        );
        assert!(!custom_args.iter().any(|arg| arg == "--user-agent"));
        assert_eq!(arguments.first().map(Text::as_str), Some("-q"));
        assert_eq!(
            arguments.iter().rev().take(2).collect::<Vec<_>>(),
            ["https://example.org/-o", "--url"]
        );
        assert!(arguments.iter().any(|a| a == "@-"));
        assert!(!arguments.iter().any(|a| a.contains("Bearer")));
        assert!(http_scheme("ftp://x").is_none());
        assert!(http_scheme("http://x y").is_none());
        assert_eq!(http_scheme("HTTPS://x"), Some("https"));
    }

    #[test]
    fn the_metadata_line_is_split_from_the_messages() {
        let stderr = format!("curl: warning\n\n{MARK}302\ttext/html\thttps://x/\n");
        let (messages, metadata) = split_stderr(stderr.as_bytes());
        assert_eq!(messages, "curl: warning");
        assert_eq!(
            metadata,
            Some(Metadata {
                status: 302,
                content_type: Some("text/html".into()),
                redirect: Some("https://x/".into()),
                remote_ip: None,
            })
        );
        assert_eq!(split_stderr(b"curl: (6) no host").1, None);
    }

    #[test]
    fn literal_ip_pins_omit_resolve_argument_for_ipv6_and_ipv4() {
        let v6_pin = pin_address(
            "http://[::1]:8080/a",
            AddressPolicy::PublicOrLoopback,
            |_, _| unreachable!("literal IPv6 must not call DNS"),
        )
        .unwrap()
        .unwrap();
        assert!(v6_pin.is_literal);
        let req = FetchRequest::new("http://[::1]:8080/a", &[])
            .with_addresses(AddressPolicy::PublicOrLoopback);
        let args = curl_arguments(
            &req,
            Some(FetchRequest::DEFAULT_IDLE_TIMEOUT),
            false,
            Some(&v6_pin),
        );
        assert!(!args.iter().any(|a| a == "--resolve"), "{args:?}");
        assert!(args.iter().any(|a| a == "--noproxy"), "{args:?}");
    }

    #[test]
    fn effective_address_policy_blocks_alternate_local_forms_and_cross_port() {
        let guard = NetworkGuard::for_mode(
            CompatMode::Native,
            &["http://127.0.0.1:18671/a.md".to_owned()],
        );
        assert_eq!(
            effective_address_policy(&guard, AddressPolicy::Any, "http://127.0.0.1:18671/b.md"),
            AddressPolicy::PublicOrLoopback
        );
        // Caller can tighten to Public, never weaken.
        assert_eq!(
            effective_address_policy(&guard, AddressPolicy::Public, "http://127.0.0.1:18671/b.md"),
            AddressPolicy::Public
        );
        for blocked in [
            "http://127.0.0.1:18672/secret.md",
            "http://2130706433:18672/secret.md",
            "http://0x7f000001:18672/secret.md",
            "http://0177.0.0.1:18672/secret.md",
            "http://[::ffff:127.0.0.1]:18672/secret.md",
            "http://127.0.0.1.:18671/secret.md",
            "http://localhost.:18671/secret.md",
        ] {
            assert_eq!(
                effective_address_policy(&guard, AddressPolicy::Any, blocked),
                AddressPolicy::Public,
                "{blocked}"
            );
        }
    }

    #[test]
    fn resolve_resource_url_resolves_relative_and_protocol_relative_only() {
        let base = Some("http://127.0.0.1:18671/dir/a.md");
        assert_eq!(
            resolve_resource_url(base, "img.png").as_deref(),
            Some("http://127.0.0.1:18671/dir/img.png")
        );
        assert_eq!(
            resolve_resource_url(base, "/img.png").as_deref(),
            Some("http://127.0.0.1:18671/img.png")
        );
        assert_eq!(
            resolve_resource_url(base, "//cdn.example/p.png").as_deref(),
            Some("http://cdn.example/p.png")
        );
        assert_eq!(resolve_resource_url(base, "data:image/png;base64,AA"), None);
        assert_eq!(resolve_resource_url(base, "https://x.example/a.png"), None);
        assert_eq!(resolve_resource_url(None, "img.png"), None);
    }

    #[test]
    fn local_resource_classifies_plain_file_uri_and_invalid_schemes() {
        let compat = CompatMode::Pandoc3_14;
        let native = CompatMode::Native;
        for (source, expected_compat, expected_native) in [
            (
                "./%E6%88%AA/Split%20Images.png",
                LocalResource::Path("./截/Split Images.png".into()),
                LocalResource::Path("./截/Split Images.png".into()),
            ),
            (
                "a+b%25.png?v=1#x",
                LocalResource::Path("a+b%.png?v=1#x".into()),
                LocalResource::Path("a+b%.png?v=1#x".into()),
            ),
            (
                "a%2epng",
                LocalResource::Path("a.png".into()),
                LocalResource::Path("a.png".into()),
            ),
            (
                "%2e%2e%2fsecret.png",
                LocalResource::Path("../secret.png".into()),
                LocalResource::Path("../secret.png".into()),
            ),
            (
                "%252e%252e%252f",
                LocalResource::Path("%2e%2e%2f".into()),
                LocalResource::Path("%2e%2e%2f".into()),
            ),
            (
                "C:/a%20b.png",
                LocalResource::Path("C:/a b.png".into()),
                LocalResource::Path("C:/a b.png".into()),
            ),
            (
                "sub/a:b.png",
                LocalResource::Path("sub/a:b.png".into()),
                LocalResource::Path("sub/a:b.png".into()),
            ),
            (
                "file:///w/a%20b/1.png",
                LocalResource::FileUri {
                    path: "/w/a%20b/1.png".into(),
                    absolute: true,
                },
                LocalResource::FileUri {
                    path: "/w/a b/1.png".into(),
                    absolute: true,
                },
            ),
            (
                "FILE://LOCALHOST/w/a b.png?q#f",
                LocalResource::FileUri {
                    path: "/w/a%20b.png".into(),
                    absolute: true,
                },
                LocalResource::FileUri {
                    path: "/w/a b.png".into(),
                    absolute: true,
                },
            ),
            (
                "file://server.example/w/a%20b.png",
                LocalResource::FileUri {
                    path: "/w/a%20b.png".into(),
                    absolute: true,
                },
                LocalResource::InvalidFileUri,
            ),
            (
                "file://host",
                LocalResource::InvalidFileUri,
                LocalResource::InvalidFileUri,
            ),
            (
                "file:///w/%ZZ.png",
                LocalResource::InvalidFileUri,
                LocalResource::InvalidFileUri,
            ),
            (
                "file:///w/a%2.png",
                LocalResource::InvalidFileUri,
                LocalResource::InvalidFileUri,
            ),
            (
                "file:%ZZ.png",
                LocalResource::InvalidFileUri,
                LocalResource::InvalidFileUri,
            ),
            (
                "file:a%20b.png",
                LocalResource::FileUri {
                    path: "a%20b.png".into(),
                    absolute: false,
                },
                LocalResource::FileUri {
                    path: "a b.png".into(),
                    absolute: false,
                },
            ),
            (
                "zzz:a%20b.png",
                LocalResource::InvalidScheme,
                LocalResource::InvalidScheme,
            ),
            (
                "zzz:a%ZZ.png",
                LocalResource::Path("zzz:a%ZZ.png".into()),
                LocalResource::Path("zzz:a%ZZ.png".into()),
            ),
        ] {
            assert_eq!(local_resource(source, compat), expected_compat, "{source}");
            assert_eq!(local_resource(source, native), expected_native, "{source}");
        }
        let drive = if cfg!(windows) {
            "C:/a%20b"
        } else {
            "/C:/a%20b"
        };
        assert_eq!(
            local_resource("file:///C:/a%20b", compat),
            LocalResource::FileUri {
                path: drive.into(),
                absolute: true,
            }
        );
        let file_q = local_resource("file:///w/a%20b.png?q#f", compat);
        assert_eq!(
            file_q.mime_source("file:///w/a%20b.png?q#f", compat),
            "file:///w/a%20b.png?q#f"
        );
        let file_q_native = local_resource("file:///w/a%20b.png?q#f", native);
        assert_eq!(
            file_q_native.mime_source("file:///w/a%20b.png?q#f", native),
            "/w/a b.png"
        );
    }

    #[test]
    fn idle_timeout_aborts_hang_and_allows_slow_stream() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        if !std::process::Command::new("curl")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_s = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_s.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                if stop_s.load(Ordering::Acquire) {
                    break;
                }
                let stop_c = Arc::clone(&stop_s);
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.contains("GET /hang ") {
                        for _ in 0..50 {
                            if stop_c.load(Ordering::Acquire) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    } else if req.contains("GET /slow ") {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n",
                        );
                        for _ in 0..6 {
                            if stream.write_all(b"a").is_err() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(300));
                        }
                    }
                });
            }
        });

        let mut host =
            crate::context::ConfiguredNativeHost::new(crate::context::NetworkPolicy::Enabled);
        let hang_url = format!("http://127.0.0.1:{port}/hang");
        let hang_req = FetchRequest::new(&hang_url, &[]);
        let t0 = Instant::now();
        let err = host
            .fetch_with_idle(&hang_req, Some(Duration::from_secs(1)))
            .unwrap_err();
        assert_eq!(err.exit_code(), 61, "{err}");
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(
                t0.elapsed() < Duration::from_secs(5),
                "took {:?}",
                t0.elapsed()
            );
        }

        // /slow sends 6 bytes over 1.8s (> 1s idle timeout) and must succeed!
        let slow_url = format!("http://127.0.0.1:{port}/slow");
        let mut slow_req = FetchRequest::new(&slow_url, &[]);
        slow_req.timeout = None;
        let resp = host
            .fetch_with_idle(&slow_req, Some(Duration::from_secs(1)))
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"aaaaaa");

        stop.store(true, Ordering::Release);
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        let _ = server.join();
    }
}
