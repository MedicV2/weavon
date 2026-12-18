//! Escapes of text for HTML and for a part of a URL.

use weavon_ast::slicing::SliceExt as _;

/// The quotation marks that [`escape_html_into`] replaces with a character reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quotes {
    /// No quotation mark, for text content.
    None,
    /// `"` as `&quot;`, for a double-quoted attribute value.
    Double,
    /// `"` as `&quot;` and `'` as `&#39;`.
    Both,
}

/// Appends `text` to `out` with `&`, `<`, `>` and the quotation marks that
/// `quotes` selects replaced by character references.
pub fn escape_html_into(text: &str, quotes: Quotes, out: &mut String) {
    let reference = |ch: char| match ch {
        '&' => Some("&amp;"),
        '<' => Some("&lt;"),
        '>' => Some("&gt;"),
        '"' if quotes != Quotes::None => Some("&quot;"),
        '\'' if quotes == Quotes::Both => Some("&#39;"),
        _ => None,
    };
    let mut plain = 0;
    for (i, ch) in text.char_indices() {
        if let Some(entity) = reference(ch) {
            out.push_str(text.at(plain..i));
            out.push_str(entity);
            plain = i + ch.len_utf8();
        }
    }
    out.push_str(text.at(plain..));
}

/// Returns `text` with the replacements of [`escape_html_into`].
pub fn escape_html(text: &str, quotes: Quotes) -> String {
    let mut out = String::with_capacity(text.len());
    escape_html_into(text, quotes, &mut out);
    out
}

/// Appends `text` to `out` with each byte percent-encoded in uppercase hex,
/// except an ASCII letter, an ASCII digit and the bytes of `keep`.
///
/// For example, `percent_encode("a b/c", b"-._~", out)` appends `a%20b%2Fc`.
pub fn percent_encode(text: &str, keep: &[u8], out: &mut String) {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || keep.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            weavon_data::push_hex(out, u64::from(byte), 2, true);
        }
    }
}

/// Returns `text` with each `%XX` escape of two hex digits decoded, as the
/// Pandoc `unEscapeString` does. Any other `%` and each `+` stay as they are,
/// and bytes that are not UTF-8 become U+FFFD.
///
/// For example, `percent_decode("a%20b+c%zz")` returns `a b+c%zz`.
pub fn percent_decode(text: &str) -> String {
    let hex = |byte: &u8| {
        char::from(*byte)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    let mut raw = text.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    while let Some((&byte, rest)) = raw.split_first() {
        if let [b'%', high, low, after @ ..] = raw
            && let (Some(high), Some(low)) = (hex(high), hex(low))
        {
            out.push(high * 16 + low);
            raw = after;
        } else {
            out.push(byte);
            raw = rest;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The image source that the LaTeX, ConTeXt and Texinfo writers print, as
/// TeX reads a file name: `url` with its escapes decoded, or `url` as it is
/// when it starts with a known URI scheme such as `https:` or `file:`.
///
/// For example, `a%20b.png` gives `a b.png`, and `zzz:a%20b.png` gives
/// `zzz:a b.png` because `zzz` is no known scheme.
pub fn image_file_name(url: &str) -> String {
    let keeps_url = url
        .split_once(':')
        .is_some_and(|(scheme, _)| super::is_uri_scheme(scheme));
    if keeps_url {
        url.to_owned()
    } else {
        percent_decode(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_keeps_what_is_not_an_escape() {
        for (text, decoded) in [
            ("Split%20Images_%E5%B7%A5", "Split Images_工"),
            ("a+b%2Bc", "a+b+c"),
            ("100%25.png", "100%.png"),
            ("100%_done%ZZ%4%", "100%_done%ZZ%4%"),
            ("%2e%2E%2f%5C", "../\\"),
            ("%FF.png", "\u{fffd}.png"),
            ("a%00b", "a\0b"),
            ("%+1", "%+1"),
        ] {
            assert_eq!(percent_decode(text), decoded, "{text}");
        }
    }

    #[test]
    fn image_file_name_keeps_a_url_with_a_known_scheme() {
        for (url, name) in [
            ("./a%20b/1.png", "./a b/1.png"),
            ("C:/a%20b.png", "C:/a b.png"),
            ("//h/a%20b.png", "//h/a b.png"),
            ("zzz:a%20b.png", "zzz:a b.png"),
            ("file:a%20b.png", "file:a%20b.png"),
            ("https://x.test/a%20b.png", "https://x.test/a%20b.png"),
        ] {
            assert_eq!(image_file_name(url), name, "{url}");
        }
    }
}
