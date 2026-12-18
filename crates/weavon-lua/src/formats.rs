//! The module `pandoc.format`, from the extension tables of `weavon-core`
//! and the oracle matrix `tests/replay/modules.txt`.

use mlua::Value;
use weavon_ast::SortCold as _;
use weavon_core::{Extension, Extensions, FormatId, default_extensions, supported_extensions};

use crate::construct::Call;
use crate::peek::{Peek, PeekError, all_choices};
use crate::push;

/// Runs the function `name` of `pandoc.format`.
pub(crate) fn call(call: &Call, name: &str) -> Peek<Vec<Value>> {
    let cx = call.cx;
    let lua = cx.lua;
    let names = |extensions: Extensions| -> Peek<Vec<Value>> {
        let mut values = Vec::new();
        for name in extension_names(extensions) {
            values.push(push::text(lua, name)?);
        }
        Ok(vec![push::list_of(lua, "List", values)?])
    };
    match name {
        "default_extensions" => names(default_extensions_of(&call.text(0, "format")?)),
        "all_extensions" => {
            let format = call.text(0, "format")?;
            names(all(&format))
        }
        "extensions" => {
            let format = call.text(0, "format")?;
            let on = default_extensions_of(&format);
            let table = lua.create_table()?;
            let mut keys = all(&format);
            for extension in on.iter() {
                keys.enable(extension);
            }
            for extension in keys.iter() {
                push::set_value(
                    &table,
                    extension.name(),
                    Value::Boolean(on.contains(extension)),
                )?;
            }
            Ok(vec![Value::Table(table)])
        }
        "from_path" => {
            let paths = call.required(0, "path", |v| {
                all_choices(match cx.text(v) {
                    Ok(path) => Ok(vec![path]),
                    Err(err) if err.is_failure() => cx.list(v, |item| cx.text(item)),
                    Err(thrown) => Err(thrown),
                })
            })?;
            match paths.iter().find_map(|path| from_path(path)) {
                Some(format) => Ok(vec![push::text(lua, format)?]),
                None => Ok(vec![Value::Nil]),
            }
        }
        other => Err(PeekError::throw(weavon_ast::join_text!(
            "internal error: unknown function ",
            other
        ))),
    }
}

/// The extension names in the order of the `Extension` type of Pandoc:
/// the order of the names, except three names that Pandoc declares later.
pub(crate) fn extension_names(extensions: Extensions) -> Vec<&'static str> {
    let key = |name: &'static str| -> (&'static str, bool) {
        match name {
            "table_attributes" => ("header_attributes", true),
            "table_captions" => ("task_lists", true),
            "raw_markdown" => ("raw_tex", true),
            other => (other, false),
        }
    };
    let mut names: Vec<&'static str> = extensions.iter().map(Extension::name).collect();
    names.sort_cold_by_key(|name| key(name));
    names
}

/// The default extensions of `getDefaultExtensions` of Pandoc. They are
/// the defaults of the extension tables, with the differences that the
/// oracle matrix shows; each other format gets `auto_identifiers`.
pub(crate) fn default_extensions_of(format: &str) -> Extensions {
    let mut defaults = default_extensions(format);
    match FormatId::from_name(format) {
        Some(FormatId::Gfm) => defaults.enable(Extension::AutoIdentifiers),
        Some(FormatId::Textile) => defaults.enable(Extension::RawHtml),
        Some(FormatId::Markua) => return Extensions::empty(),
        _ => {}
    }
    if defaults.is_empty() {
        Extensions::from_list(&[Extension::AutoIdentifiers])
    } else {
        defaults
    }
}

/// All extensions of a format; an unknown format gets
/// `east_asian_line_breaks`.
pub(crate) fn all(format: &str) -> Extensions {
    let all = supported_extensions(format);
    if all.is_empty() {
        Extensions::from_list(&[Extension::EastAsianLineBreaks])
    } else {
        all
    }
}

/// A string of `EXTENSION_TEXT`: its start and end byte offsets.
type Span = (u16, u16);

fn extension_text((start, end): Span) -> &'static str {
    EXTENSION_TEXT
        .get(usize::from(start)..usize::from(end))
        .unwrap_or_default()
}

/// The text of `BY_EXTENSION`.
const EXTENSION_TEXT: &str = concat!(
    "mediawikiasciidocbiblatexdokuwikimarkdowncontextdocbooktexinfotextilemarkuanativeipynbmd",
    "owntypstxhtmladocdjotdocxepubicmljsonmdwnmkdnmuseopmlpptxroffxlsxcsvctxfb2lhsltxodpodsod",
    "torgpdfrisrstrtft2tteitsvtxtxmlzipdbmss5",
);

/// The formats of file extensions, from the oracle.
static BY_EXTENSION: [(Span, Span); 59] = [
    ((101, 105), (9, 17)),
    ((9, 17), (9, 17)),
    ((17, 20), (17, 25)),
    ((41, 48), (41, 48)),
    ((156, 159), (41, 48)),
    ((153, 156), (153, 156)),
    ((210, 212), (48, 55)),
    ((105, 107), (105, 109)),
    ((14, 17), (14, 17)),
    ((109, 113), (109, 113)),
    ((25, 33), (25, 33)),
    ((113, 117), (113, 117)),
    ((159, 162), (159, 162)),
    ((97, 100), (97, 101)),
    ((97, 101), (97, 101)),
    ((96, 101), (97, 101)),
    ((117, 121), (117, 121)),
    ((81, 86), (81, 86)),
    ((121, 125), (121, 125)),
    ((20, 25), (20, 25)),
    ((165, 168), (20, 25)),
    ((22, 25), (20, 25)),
    ((162, 165), (33, 41)),
    ((86, 88), (33, 41)),
    ((33, 41), (33, 41)),
    ((129, 132), (33, 41)),
    ((129, 133), (33, 41)),
    ((125, 129), (33, 41)),
    ((86, 91), (33, 41)),
    ((44, 48), (33, 41)),
    ((201, 204), (33, 41)),
    ((212, 214), (212, 214)),
    ((145, 149), (212, 214)),
    ((133, 137), (133, 137)),
    ((75, 81), (75, 81)),
    ((174, 177), (174, 177)),
    ((137, 141), (137, 141)),
    ((177, 180), (177, 180)),
    ((180, 183), (180, 183)),
    ((170, 173), (170, 173)),
    ((141, 145), (141, 145)),
    ((149, 153), (149, 153)),
    ((186, 189), (186, 189)),
    ((189, 192), (189, 192)),
    ((214, 216), (214, 216)),
    ((192, 195), (192, 195)),
    ((195, 198), (195, 198)),
    ((55, 59), (55, 62)),
    ((55, 62), (55, 62)),
    ((62, 69), (62, 69)),
    ((198, 201), (198, 201)),
    ((91, 94), (91, 96)),
    ((5, 9), (0, 9)),
    ((204, 207), (204, 207)),
    ((69, 75), (69, 75)),
    ((183, 186), (183, 186)),
    ((207, 210), (207, 210)),
    ((168, 171), (168, 171)),
    ((171, 174), (171, 174)),
];

/// The format of a file path, from its extension. An absolute URI gives
/// the extension of its path; an empty path or `/` gives `html`.
fn from_path(path: &str) -> Option<&'static str> {
    let path = match uri_path(path) {
        Some("" | "/") => return Some("html"),
        Some(uri_path) => uri_path,
        None => path,
    };
    let file = path.rsplit('/').next().unwrap_or_default();
    let (_, extension) = file.rsplit_once('.')?;
    let extension = extension.to_ascii_lowercase();
    if extension.len() == 1 && matches!(extension.as_bytes().first(), Some(b'1'..=b'9')) {
        return Some("man");
    }
    BY_EXTENSION
        .iter()
        .find(|&&(known, _)| extension_text(known) == extension)
        .map(|&(_, format)| extension_text(format))
}

/// The path of an absolute URI of RFC 3986 with an optional fragment, or
/// `None` when the text is not such a URI.
fn uri_path(text: &str) -> Option<&str> {
    let (scheme, rest) = text.split_once(':')?;
    let scheme_ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (hierarchy, query) = rest.split_once('?').unwrap_or((rest, ""));
    let tail_ok = |part: &str| uri_text(part, |b| is_pchar(b) || matches!(b, b'/' | b'?'));
    if !scheme_ok || !tail_ok(fragment) || !tail_ok(query) {
        return None;
    }
    let path = match hierarchy.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/').unwrap_or(after.len());
            let (authority, path) = after.split_at(end);
            authority_ok(authority).then_some(path)?
        }
        None => hierarchy,
    };
    uri_text(path, |b| is_pchar(b) || b == b'/').then_some(path)
}

/// `[userinfo@]host[:port]` of RFC 3986.
fn authority_ok(authority: &str) -> bool {
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((user, host_port)) => (Some(user), host_port),
        None => (None, authority),
    };
    let user_ok = user
        .is_none_or(|user| uri_text(user, |b| is_unreserved(b) || is_sub_delim(b) || b == b':'));
    let (host, port) = match host_port.strip_prefix('[') {
        Some(literal) => match literal.split_once(']') {
            Some((address, after)) if ip_literal_ok(address) => ("", after),
            _ => return false,
        },
        None => match host_port.split_once(':') {
            Some((host, port)) => (host, host_port.get(host.len()..).unwrap_or(port)),
            None => (host_port, ""),
        },
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit()));
    user_ok && port_ok && uri_text(host, |b| is_unreserved(b) || is_sub_delim(b))
}

/// An IPv6 address or an `IPvFuture` literal, without its brackets.
fn ip_literal_ok(address: &str) -> bool {
    if let Some(future) = address.strip_prefix(['v', 'V']) {
        return future.split_once('.').is_some_and(|(version, rest)| {
            !version.is_empty()
                && version.bytes().all(|b| b.is_ascii_hexdigit())
                && !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| is_unreserved(b) || is_sub_delim(b) || b == b':')
        });
    }
    address.parse::<std::net::Ipv6Addr>().is_ok()
}

/// The text is made of the bytes that `allowed` accepts and of
/// percent-encoded bytes.
fn uri_text(text: &str, allowed: impl Fn(u8) -> bool) -> bool {
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        let ok = if byte == b'%' {
            bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
                && bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
        } else {
            allowed(byte)
        };
        if !ok {
            return false;
        }
    }
    true
}

fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

fn is_sub_delim(byte: u8) -> bool {
    matches!(
        byte,
        b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
    )
}

fn is_pchar(byte: u8) -> bool {
    is_unreserved(byte) || is_sub_delim(byte) || matches!(byte, b':' | b'@')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn by_extension_table_matches_pre_pack_fingerprint() {
        let mut fp: u64 = 0xcbf2_9ce4_8422_2325;
        for &(k, v) in &BY_EXTENSION {
            let ks = EXTENSION_TEXT
                .get(usize::from(k.0)..usize::from(k.1))
                .expect("span");
            let vs = EXTENSION_TEXT
                .get(usize::from(v.0)..usize::from(v.1))
                .expect("span");
            assert_eq!(from_path(&format!("doc.{ks}")), Some(vs));
            for byte in ks.bytes().chain([0xFF]).chain(vs.bytes()).chain([0xFF]) {
                fp = (fp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_eq!(fp, 0x1827_53fd_19e2_8cfd);
        assert_eq!(from_path("doc.unknownext"), None);
    }
}
