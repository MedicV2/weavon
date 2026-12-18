//! RFC 3986 URI parsing and relative reference resolution.

use weavon_ast::Text;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

/// The parts of a URI reference (RFC 3986, section 3).
pub struct UriParts<'a> {
    scheme: Option<&'a str>,
    authority: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

/// Returns whether each character of `text` is unreserved, a sub-delimiter,
/// one of `extra`, or the start of a percent escape with two hexadecimal
/// digits (RFC 3986, section 2).
fn is_uri_component(text: &str, extra: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if byte == b'%' {
            let escape = bytes.get(at + 1..at + 3);
            if !escape.is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit)) {
                return false;
            }
            at += 3;
            continue;
        }
        let allowed = byte.is_ascii_alphanumeric()
            || b"-._~!$&'()*+,;=".contains(&byte)
            || extra.as_bytes().contains(&byte);
        if !allowed {
            return false;
        }
        at += 1;
    }
    true
}

/// An IPv6 address of RFC 3986: eight groups of one to four hexadecimal
/// digits, at most one `::` for one or more groups of zeros, and an IPv4
/// address in the place of the last two groups.
fn is_ipv6(text: &str) -> bool {
    let (head, tail, compressed) = match text.split_once("::") {
        Some((head, tail)) => (head, tail, true),
        None => (text, "", false),
    };
    let groups = |part: &str| -> Option<usize> {
        if part.is_empty() {
            return Some(0);
        }
        let pieces: Vec<&str> = part.split(':').collect();
        let mut count = 0;
        for (index, piece) in pieces.iter().enumerate() {
            let last = index + 1 == pieces.len();
            if last && piece.contains('.') {
                is_ipv4(piece).then_some(())?;
                count += 2;
            } else if (1..=4).contains(&piece.len())
                && piece.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                count += 1;
            } else {
                return None;
            }
        }
        Some(count)
    };
    if compressed && (tail.contains("::") || head.contains('.')) {
        return false;
    }
    match (groups(head), groups(tail)) {
        (Some(head), Some(tail)) if compressed => head + tail <= 7,
        (Some(head), Some(_)) => head == 8,
        _ => false,
    }
}

fn is_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 3
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && part.parse::<u16>().is_ok_and(|value| value <= 255)
        })
}

/// An authority of RFC 3986: an optional user part and `@`, a host (a name,
/// or an IP literal in brackets), and an optional `:` with a port of digits.
fn is_authority(authority: &str) -> bool {
    let (user, host_port) = match authority.split_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, authority),
    };
    if user.is_some_and(|user| !is_uri_component(user, ":")) {
        return false;
    }
    let (host_ok, port) = match host_port.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((literal, port)) => (is_ip_literal(literal), port),
            None => return false,
        },
        None => match host_port.split_once(':') {
            Some((host, _)) => (is_uri_component(host, ""), host_port.at(host.len()..)),
            None => (is_uri_component(host_port, ""), ""),
        },
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()));
    host_ok && port_ok
}

/// An IPv6 address or a future IP literal: `v`, one hexadecimal digit, `.`,
/// then unreserved characters or sub-delimiters. Found with the oracle: a
/// second digit or a `:` makes the reference one that Pandoc keeps.
fn is_ip_literal(literal: &str) -> bool {
    if let Some(rest) = literal.strip_prefix('v') {
        return rest.split_once('.').is_some_and(|(version, address)| {
            version.len() == 1
                && version.bytes().all(|byte| byte.is_ascii_hexdigit())
                && !address.is_empty()
                && !address.contains('%')
                && is_uri_component(address, "")
        });
    }
    is_ipv6(literal)
}

/// Writes an authority as the URI library of Pandoc shows it: a password
/// after the user name is `...`.
fn push_authority(out: &mut Text, authority: &str) {
    match authority.split_once('@') {
        Some((user, host)) => {
            match user.split_once(':') {
                Some((name, password)) if !password.is_empty() => {
                    out.push_str(name);
                    out.push_str(":...");
                }
                _ => out.push_str(user),
            }
            out.push('@');
            out.push_str(host);
        }
        None => out.push_str(authority),
    }
}

/// Splits a URI reference into its parts. `None` when a part has a
/// character or a form that RFC 3986 does not permit there, or a colon in
/// its first segment that does not end a scheme.
pub fn uri_parts(text: &str) -> Option<UriParts<'_>> {
    #[cfg(any(test, feature = "test-hooks"))]
    URI_CHARS.with(|chars| chars.set(chars.get() + text.len() as u64));
    let (rest, fragment) = match text.split_once('#') {
        Some((rest, fragment)) => (rest, Some(fragment)),
        None => (text, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((rest, query)) => (rest, Some(query)),
        None => (rest, None),
    };
    let first_segment = rest.split('/').next().unwrap_or_default();
    let (scheme, rest) = match first_segment.split_once(':') {
        Some((scheme, _)) => {
            let is_scheme = scheme
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
            if !is_scheme {
                return None;
            }
            (Some(scheme), rest.at(scheme.len() + 1..))
        }
        None => (None, rest),
    };
    let (authority, path) = match rest.strip_prefix("//") {
        Some(rest) => {
            let end = rest.find('/').unwrap_or(rest.len());
            (Some(rest.at(..end)), rest.at(end..))
        }
        None => (None, rest),
    };
    let valid = authority.is_none_or(is_authority)
        && is_uri_component(path, ":@/")
        && query.is_none_or(|query| is_uri_component(query, ":@/?"))
        && fragment.is_none_or(|fragment| is_uri_component(fragment, ":@/?"));
    valid.then_some(UriParts {
        scheme,
        authority,
        path,
        query,
        fragment,
    })
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    /// The characters that `uri_parts` read on this thread.
    pub static URI_CHARS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The parts of the URI of a `base` element, read once for all links.
pub struct BaseUri {
    scheme: Option<Text>,
    authority: Option<Text>,
    path: Text,
    query: Option<Text>,
}

impl BaseUri {
    /// Copies the borrowed URI parts into an owned [`BaseUri`].
    pub fn new(parts: &UriParts<'_>) -> Self {
        BaseUri {
            scheme: parts.scheme.map(Text::new),
            authority: parts.authority.map(Text::new),
            path: text_from(parts.path),
            query: parts.query.map(Text::new),
        }
    }

    /// Borrows the stored URI parts for relative resolution.
    pub fn parts(&self) -> UriParts<'_> {
        UriParts {
            scheme: self.scheme.as_deref(),
            authority: self.authority.as_deref(),
            path: &self.path,
            query: self.query.as_deref(),
            fragment: None,
        }
    }
}

/// Resolves a reference against a base URI (RFC 3986, section 5.2). The
/// base can be relative. Returns `None` when the base or the reference is
/// not a URI reference.
#[cfg(test)]
fn resolve_reference(base: &str, reference: &str) -> Option<Text> {
    resolve_against(&uri_parts(base)?, reference)
}

/// Resolves a reference against the parts of a base URI. Returns `None`
/// when the reference is not a URI reference.
pub fn resolve_against(base: &UriParts<'_>, reference: &str) -> Option<Text> {
    let mut reference = uri_parts(reference)?;
    // A reference with the scheme of the base is relative to it.
    if reference.scheme.is_some() && reference.scheme == base.scheme {
        reference.scheme = None;
    }
    let (scheme, authority, path, query) = if reference.scheme.is_some() {
        (
            reference.scheme,
            reference.authority,
            remove_dot_segments(reference.path),
            reference.query,
        )
    } else if reference.authority.is_some() {
        (
            base.scheme,
            reference.authority,
            remove_dot_segments(reference.path),
            reference.query,
        )
    } else if reference.path.is_empty() {
        (
            base.scheme,
            base.authority,
            remove_dot_segments(base.path),
            reference.query.or(base.query),
        )
    } else if reference.path.starts_with('/') {
        (
            base.scheme,
            base.authority,
            remove_dot_segments(reference.path),
            reference.query,
        )
    } else {
        let merged = if base.authority.is_some() && base.path.is_empty() {
            weavon_ast::join_text!("/", reference.path)
        } else {
            let directory = base.path.rfind('/').map_or("", |end| base.path.at(..=end));
            format!("{directory}{}", reference.path)
        };
        (
            base.scheme,
            base.authority,
            remove_dot_segments(&merged),
            reference.query,
        )
    };
    let mut out = Text::default();
    if let Some(scheme) = scheme {
        out.push_str(scheme);
        out.push(':');
    }
    if let Some(authority) = authority {
        out.push_str("//");
        push_authority(&mut out, authority);
    }
    out.push_str(&path);
    if let Some(query) = query {
        out.push('?');
        out.push_str(query);
    }
    if let Some(fragment) = reference.fragment {
        out.push('#');
        out.push_str(fragment);
    }
    Some(out)
}

fn remove_dot_segments(path: &str) -> String {
    let mut output: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    let last = segments.len().saturating_sub(1);
    for (index, segment) in segments.iter().enumerate() {
        match *segment {
            "." => {
                if index == last {
                    output.push("");
                }
            }
            ".." => {
                if output.last().is_some_and(|last| !last.is_empty()) || output.len() > 1 {
                    output.pop();
                }
                if index == last {
                    output.push("");
                }
            }
            _ => output.push(segment),
        }
    }
    output.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_a_reference_against_a_base() {
        let base = "http://e.com/a/b/c.html";
        let resolve = |reference: &str| resolve_reference(base, reference);
        assert_eq!(resolve("../x").as_deref(), Some("http://e.com/a/x"));
        assert_eq!(resolve("/y").as_deref(), Some("http://e.com/y"));
        assert_eq!(resolve("#f").as_deref(), Some("http://e.com/a/b/c.html#f"));
        assert_eq!(resolve("?q").as_deref(), Some("http://e.com/a/b/c.html?q"));
        assert_eq!(resolve("").as_deref(), Some("http://e.com/a/b/c.html"));
        assert_eq!(resolve("//p.com/w").as_deref(), Some("http://p.com/w"));
        assert_eq!(resolve("mailto:a@b").as_deref(), Some("mailto:a@b"));
        assert_eq!(resolve("./d/../e").as_deref(), Some("http://e.com/a/b/e"));
        assert_eq!(resolve("z z.html"), None);
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: an empty segment before `..` is the segment that goes.
        assert_eq!(resolve("/a//../b").as_deref(), Some("http://e.com/a/b"));
    }

    #[test]
    fn an_invalid_reference_is_not_resolved() {
        let resolve = |reference: &str| resolve_reference("/", reference);
        for invalid in [
            "[x]",
            "%x",
            "%4",
            "a#b#c",
            "//u@h@x/",
            "//[::g]/a",
            "//[V1.x]/a",
            "//[1::2::3]/a",
            "//[::1.2.3.256]/a",
            "//h:8a/x",
            "a\\b",
            "x[y",
        ] {
            assert_eq!(resolve(invalid), None, "{invalid}");
        }
        assert_eq!(resolve("%41").as_deref(), Some("/%41"));
        assert_eq!(resolve("a?b?c").as_deref(), Some("/a?b?c"));
        assert_eq!(resolve("//[v1.x]/a").as_deref(), Some("//[v1.x]/a"));
        assert_eq!(
            resolve("//[::1.2.3.4]/a").as_deref(),
            Some("//[::1.2.3.4]/a")
        );
        assert_eq!(
            resolve("//[1:2:3:4:5:6:7:8]/a").as_deref(),
            Some("//[1:2:3:4:5:6:7:8]/a")
        );
        assert_eq!(resolve("//u:p@h/a").as_deref(), Some("//u:...@h/a"));
        assert_eq!(resolve("//u:@h/a").as_deref(), Some("//u:@h/a"));
    }
}
