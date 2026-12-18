//! Escaping of text for LaTeX output.

use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::ucd::{GeneralCategory, general_category_15_1};

/// The context of a string. Each context has its own escaping rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringContext {
    /// Normal text.
    Text,
    /// Inline code in `\texttt`.
    Code,
    /// A URL in `\href` or `\url`.
    Url,
}

/// Lookup table of ASCII bytes that never need escaping in [`StringContext::Text`]
/// when `prefer_ascii` is `false`.
const PLAIN_TEXT_RUN: [bool; 256] = {
    let mut table = [false; 256];
    let mut b = b'0';
    while b <= b'9' {
        table[b as usize] = true;
        b += 1;
    }
    let mut b = b'A';
    while b <= b'Z' {
        table[b as usize] = true;
        b += 1;
    }
    let mut b = b'a';
    while b <= b'z' {
        table[b as usize] = true;
        b += 1;
    }
    let extra = *b" .,;:()*+=/@\"";
    let mut i = 0;
    while i < extra.len() {
        table[extra[i] as usize] = true;
        i += 1;
    }
    table
};

/// Escapes a string for LaTeX.
///
/// `ligatures` is `true` when the `smart` extension is on. Then curly quotes
/// and dashes become the TeX ligatures.
pub fn string_to_latex(context: StringContext, input: &str, ligatures: bool) -> String {
    escape_string(context, input, ligatures, false)
}

/// Escapes `input` for LaTeX into a newly allocated [`String`].
pub fn escape_string(
    context: StringContext,
    input: &str,
    ligatures: bool,
    prefer_ascii: bool,
) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    escape_into(context, input, ligatures, prefer_ascii, &mut out);
    out
}

/// Appends the LaTeX-escaped form of `input` into `out` without allocating
/// when `out` has sufficient capacity.
pub fn escape_into(
    context: StringContext,
    input: &str,
    ligatures: bool,
    prefer_ascii: bool,
    out: &mut String,
) {
    if context == StringContext::Url {
        escape_url_into(input, out);
        return;
    }
    let mut chars = input.chars();
    let code = context == StringContext::Code;
    loop {
        // A plain ASCII byte needs an escape only before an accent in
        // `prefer_ascii` mode, so a run of them is copied as is.
        if !prefer_ascii {
            let rest = chars.as_str();
            let bytes = rest.as_bytes();
            let mut plain = 0;
            while plain < bytes.len() && PLAIN_TEXT_RUN[usize::from(bytes[plain])] {
                plain += 1;
            }
            if plain > 0 {
                out.push_str(rest.at(..plain));
                chars = rest.at(plain..).chars();
            }
        }
        let Some(c) = chars.next() else { break };
        let next = chars.clone().next();
        if prefer_ascii
            && !code
            && let Some(accent) = next.and_then(accent_command)
            && c.is_alphabetic()
            && ascii_command(c).is_none()
            && latin_decomposition(c).is_none()
        {
            chars.next();
            out.extend(['\\', accent, '{', c, '}']);
            continue;
        }
        let command_next = || {
            if prefer_ascii
                && !code
                && next.is_some_and(|c| {
                    ascii_command(c).is_some()
                        || latin_decomposition(c).is_some()
                        || c.is_alphabetic()
                            && chars.clone().nth(1).and_then(accent_command).is_some()
                })
            {
                Some('\\')
            } else {
                next
            }
        };
        match c {
            '{' | '}' | '$' | '%' | '&' | '_' | '#' => {
                out.push('\\');
                out.push(c);
            }
            '-' => {
                out.push('-');
                if next == Some('-') || ligatures && !code && matches!(next, Some('–' | '—')) {
                    out.push_str("\\/");
                }
            }
            '~' => command(out, "\\textasciitilde", command_next(), code),
            '^' => out.push_str("\\^{}"),
            '\\' => command(out, "\\textbackslash", command_next(), code),
            '|' => command(out, "\\textbar", command_next(), code),
            '<' => command(out, "\\textless", command_next(), code),
            '>' => command(out, "\\textgreater", command_next(), code),
            '[' => out.push_str("{[}"),
            ']' => out.push_str("{]}"),
            '\'' => command(out, "\\textquotesingle", command_next(), code),
            '`' if code => out.push_str("\\textasciigrave{}"),
            '\u{a0}' => out.push('~'),
            '\u{200b}' => out.push_str("\\hspace{0pt}"),
            '\u{202f}' => out.push_str("\\,"),
            '\u{ad}' => out.push_str("\\-"),
            // `!` or `?` before a backquote would be a Spanish ligature.
            '!' | '?' if ligatures && !code && matches!(next, Some('`' | '‘' | '“')) => {
                out.push(c);
                out.push_str("{\\kern0pt}");
            }
            '\u{2026}' if ligatures && !code => command(out, "\\ldots", command_next(), false),
            '\u{2018}' if ligatures && !code => quote(out, "`", next),
            '\u{2019}' if ligatures && !code => quote(out, "'", next),
            '\u{201C}' if ligatures && !code => quote(out, "``", next),
            '\u{201D}' if ligatures && !code => quote(out, "''", next),
            '\u{2013}' if ligatures && !code => out.push_str("--"),
            '\u{2014}' if ligatures && !code => out.push_str("---"),
            _ if prefer_ascii && !c.is_ascii() => escape_ascii(out, c, command_next, code),
            _ => out.push(c),
        }
    }
}

/// Appends the `StringContext::Url`-escaped form of `input` into `out`.
fn escape_url_into(input: &str, out: &mut String) {
    let bytes = input.as_bytes();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let replacement = match b {
            b'%' => "\\%",
            b'#' => "\\#",
            b'\\' => "/",
            _ => continue,
        };
        out.push_str(input.at(start..i));
        out.push_str(replacement);
        start = i + 1;
    }
    out.push_str(input.at(start..));
}

/// Borrows `input` when it needs neither URI percent-encoding nor LaTeX URL
/// escaping; otherwise returns the escaped string.
pub fn escape_url_cow(input: &str) -> Cow<'_, str> {
    let needs_work = input.bytes().any(|b| {
        b <= b' '
            || b >= 0x80
            || matches!(
                b,
                b'<' | b'>'
                    | b'|'
                    | b'"'
                    | b'{'
                    | b'}'
                    | b'['
                    | b']'
                    | b'^'
                    | b'`'
                    | b'%'
                    | b'#'
                    | b'\\'
            )
    });
    if !needs_work {
        return Cow::Borrowed(input);
    }
    let uri = escape_uri_cow(input);
    if !uri.bytes().any(|b| matches!(b, b'%' | b'#' | b'\\')) {
        return uri;
    }
    let mut out = String::with_capacity(uri.len() + 8);
    escape_url_into(&uri, &mut out);
    Cow::Owned(out)
}

/// Escapes inline code for `\texttt{...}`, turning spaces into `\ ` without
/// intermediate allocations when `input` is plain.
pub fn escape_code_cow<'a>(
    input: &'a str,
    ligatures: bool,
    prefer_ascii: bool,
    buf: &'a mut String,
) -> &'a str {
    if !prefer_ascii
        && input
            .bytes()
            .all(|b| b != b' ' && PLAIN_TEXT_RUN[usize::from(b)])
    {
        return input;
    }
    buf.clear();
    let mut chars = input.chars();
    loop {
        if !prefer_ascii {
            let rest = chars.as_str();
            let bytes = rest.as_bytes();
            let mut plain = 0;
            while plain < bytes.len()
                && bytes[plain] != b' '
                && PLAIN_TEXT_RUN[usize::from(bytes[plain])]
            {
                plain += 1;
            }
            if plain > 0 {
                buf.push_str(rest.at(..plain));
                chars = rest.at(plain..).chars();
            }
        }
        let Some(c) = chars.next() else { break };
        if c == ' ' {
            buf.push_str("\\ ");
            continue;
        }
        let next = chars.clone().next();
        let command_next = || next;
        match c {
            '{' | '}' | '$' | '%' | '&' | '_' | '#' => {
                buf.push('\\');
                buf.push(c);
            }
            '-' => {
                buf.push('-');
                if next == Some('-') {
                    buf.push_str("\\/");
                }
            }
            '~' => command(buf, "\\textasciitilde", command_next(), true),
            '^' => buf.push_str("\\^{}"),
            '\\' => command(buf, "\\textbackslash", command_next(), true),
            '|' => command(buf, "\\textbar", command_next(), true),
            '<' => command(buf, "\\textless", command_next(), true),
            '>' => command(buf, "\\textgreater", command_next(), true),
            '[' => buf.push_str("{[}"),
            ']' => buf.push_str("{]}"),
            '\'' => command(buf, "\\textquotesingle", command_next(), true),
            '`' => buf.push_str("\\textasciigrave{}"),
            '\u{a0}' => buf.push('~'),
            '\u{200b}' => buf.push_str("\\hspace{0pt}"),
            '\u{202f}' => buf.push_str("\\,"),
            '\u{ad}' => buf.push_str("\\-"),
            _ if prefer_ascii && !c.is_ascii() => escape_ascii(buf, c, command_next, true),
            _ => buf.push(c),
        }
    }
    let _ = ligatures;
    buf.as_str()
}

fn escape_ascii(out: &mut String, c: char, next: impl FnOnce() -> Option<char>, code: bool) {
    if let Some(name) = ascii_command(c) {
        command(out, name, next(), code);
    } else if let Some((base, mark)) = latin_decomposition(c) {
        if code {
            out.extend([base, mark]);
        } else if let Some(accent) = accent_command(mark) {
            out.extend(['\\', accent, '{', base, '}']);
        } else {
            out.push(c);
        }
    } else {
        out.push(c);
    }
}

fn ascii_command(c: char) -> Option<&'static str> {
    Some(match c {
        'Æ' => "\\AE",
        'æ' => "\\ae",
        'Ø' => "\\O",
        'ø' => "\\o",
        'Ł' => "\\L",
        'ł' => "\\l",
        'Œ' => "\\OE",
        'œ' => "\\oe",
        'ß' => "\\ss",
        'ı' => "\\i",
        '€' => "\\euro",
        '£' => "\\pounds",
        '©' => "\\copyright",
        _ => return None,
    })
}

fn accent_command(mark: char) -> Option<char> {
    Some(match mark {
        '\u{0300}' => '`',
        '\u{0301}' => '\'',
        '\u{0302}' => '^',
        '\u{0303}' => '~',
        '\u{0304}' => '=',
        '\u{0306}' => 'u',
        '\u{0307}' => '.',
        '\u{0308}' => '"',
        '\u{0309}' => 'h',
        '\u{030a}' => 'r',
        '\u{030b}' => 'H',
        '\u{030c}' => 'v',
        '\u{030d}' => '|',
        '\u{030e}' => 'U',
        '\u{030f}' => 'G',
        '\u{0311}' => 'f',
        '\u{0323}' => 'd',
        '\u{0327}' => 'c',
        '\u{0328}' => 'k',
        '\u{0331}' => 'b',
        '\u{0340}' => '`',
        '\u{0341}' => '\'',
        '\u{0361}' => 't',
        _ => return None,
    })
}

// Each row pairs composed Latin letters with their ASCII base letters.
// These canonical decompositions come from the Unicode data in weavon-core.
const LATIN_ACCENTS: &[(char, &str, &[u8])] = &[
    ('\u{0300}', "ÀÈÌÒÙàèìòùǸǹẀẁỲỳ", b"AEIOUaeiouNnWwYy"),
    (
        '\u{0301}',
        "ÁÉÍÓÚÝáéíóúýĆćĹĺŃńŔŕŚśŹźǴǵḰḱḾḿṔṕẂẃ",
        b"AEIOUYaeiouyCcLlNnRrSsZzGgKkMmPpWw",
    ),
    (
        '\u{0302}',
        "ÂÊÎÔÛâêîôûĈĉĜĝĤĥĴĵŜŝŴŵŶŷẐẑ",
        b"AEIOUaeiouCcGgHhJjSsWwYyZz",
    ),
    ('\u{0303}', "ÃÑÕãñõĨĩŨũṼṽẼẽỸỹ", b"ANOanoIiUuVvEeYy"),
    ('\u{0304}', "ĀāĒēĪīŌōŪūȲȳḠḡ", b"AaEeIiOoUuYyGg"),
    ('\u{0306}', "ĂăĔĕĞğĬĭŎŏŬŭ", b"AaEeGgIiOoUu"),
    (
        '\u{0307}',
        "ĊċĖėĠġİŻżȦȧȮȯḂḃḊḋḞḟḢḣṀṁṄṅṖṗṘṙṠṡṪṫẆẇẊẋẎẏ",
        b"CcEeGgIZzAaOoBbDdFfHhMmNnPpRrSsTtWwXxYy",
    ),
    ('\u{0308}', "ÄËÏÖÜäëïöüÿŸḦḧẄẅẌẍẗ", b"AEIOUaeiouyYHhWwXxt"),
    ('\u{0309}', "ẢảẺẻỈỉỎỏỦủỶỷ", b"AaEeIiOoUuYy"),
    ('\u{030a}', "ÅåŮůẘẙÅ", b"AaUuwyA"),
    ('\u{030b}', "ŐőŰű", b"OoUu"),
    (
        '\u{030c}',
        "ČčĎďĚěĽľŇňŘřŠšŤťŽžǍǎǏǐǑǒǓǔǦǧǨǩǰȞȟ",
        b"CcDdEeLlNnRrSsTtZzAaIiOoUuGgKkjHh",
    ),
    ('\u{030f}', "ȀȁȄȅȈȉȌȍȐȑȔȕ", b"AaEeIiOoRrUu"),
    ('\u{0311}', "ȂȃȆȇȊȋȎȏȒȓȖȗ", b"AaEeIiOoRrUu"),
    (
        '\u{0323}',
        "ḄḅḌḍḤḥḲḳḶḷṂṃṆṇṚṛṢṣṬṭṾṿẈẉẒẓẠạẸẹỊịỌọỤụỴỵ",
        b"BbDdHhKkLlMmNnRrSsTtVvWwZzAaEeIiOoUuYy",
    ),
    (
        '\u{0327}',
        "ÇçĢģĶķĻļŅņŖŗŞşŢţȨȩḐḑḨḩ",
        b"CcGgKkLlNnRrSsTtEeDdHh",
    ),
    ('\u{0328}', "ĄąĘęĮįŲųǪǫ", b"AaEeIiUuOo"),
    ('\u{0331}', "ḆḇḎḏḴḵḺḻṈṉṞṟṮṯẔẕẖ", b"BbDdKkLlNnRrTtZzh"),
];

fn latin_decomposition(c: char) -> Option<(char, char)> {
    if !matches!(c, '\u{00c0}'..='\u{024f}' | '\u{1e00}'..='\u{1eff}' | 'Å') {
        return None;
    }
    LATIN_ACCENTS.iter().find_map(|(mark, letters, bases)| {
        let index = letters.chars().position(|letter| letter == c)?;
        Some((char::from(*bases.get(index)?), *mark))
    })
}

/// Writes a control word. In text, a following letter of Unicode 15.1 needs
/// a space, and a following space or the end of the string needs `{}`. A
/// no-break space is not a space here, because it becomes `~` or `\,`.
fn command(out: &mut String, name: &str, next: Option<char>, always_braces: bool) {
    out.push_str(name);
    if always_braces {
        out.push_str("{}");
        return;
    }
    match next {
        Some(c) if general_category_15_1(c).is_letter() => out.push(' '),
        None => out.push_str("{}"),
        Some(c) if is_space(c) && !matches!(c, '\u{a0}' | '\u{202f}') => out.push_str("{}"),
        Some(_) => {}
    }
}

/// The `isSpace` function of GHC: the controls from tab to carriage return, and Zs.
fn is_space(c: char) -> bool {
    matches!(c, '\t'..='\r') || general_category_15_1(c) == GeneralCategory::Space
}

fn quote(out: &mut String, ligature: &str, next: Option<char>) {
    out.push_str(ligature);
    if matches!(
        next,
        Some('\u{2018}' | '\u{2019}' | '\u{201C}' | '\u{201D}')
    ) {
        out.push_str("\\,");
    }
}

/// Percent-encodes the characters that are not safe in a URI, as Pandoc's
/// `escapeURI` does: white space and ``<>|"{}[]^` ``.
pub fn escape_uri(input: &str) -> String {
    escape_uri_cow(input).into_owned()
}

/// Percent-encodes URI-unsafe characters, borrowing `input` when unchanged.
pub fn escape_uri_cow(input: &str) -> Cow<'_, str> {
    let needs_escape = input
        .chars()
        .any(|c| is_space(c) || "<>|\"{}[]^`".contains(c));
    if !needs_escape {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len() + 8);
    for c in input.chars() {
        if is_space(c) || "<>|\"{}[]^`".contains(c) {
            let mut buffer = [0u8; 4];
            for byte in c.encode_utf8(&mut buffer).bytes() {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(char::from(HEX[usize::from(byte >> 4)]));
                out.push(char::from(HEX[usize::from(byte & 0xf)]));
            }
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// Makes a LaTeX label from an identifier, as Pandoc does: the characters
/// ``[]^`{|}`` become a percent code, the text gets the escapes of a URL
/// (`\#`, `\%`, and `/` for `\`), and then each character that is not an
/// ASCII letter, a digit or one of `_-+=:;.` becomes `ux` and a hexadecimal
/// number.
pub fn to_label(identifier: &str) -> String {
    to_label_cow(identifier).into_owned()
}

/// Borrows `identifier` when it is already a valid LaTeX label.
pub fn to_label_cow(identifier: &str) -> Cow<'_, str> {
    let plain = identifier.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'=' | b':' | b';' | b'.')
    });
    if plain {
        return Cow::Borrowed(identifier);
    }
    let mut out = String::with_capacity(identifier.len() + 8);
    for c in identifier.chars() {
        match c {
            '[' | ']' | '^' | '`' | '{' | '|' | '}' => {
                out.push_str(&format!("ux5cux25{:02X}", u32::from(c)));
            }
            '#' | '%' => out.push_str(&format!("ux5cux{:x}", u32::from(c))),
            '\\' => out.push_str("ux2f"),
            _ if c.is_ascii_alphanumeric() || "_-+=:;.".contains(c) => out.push(c),
            _ => out.push_str(&format!("ux{:x}", u32::from(c))),
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> String {
        string_to_latex(StringContext::Text, s, true)
    }

    #[test]
    fn text_commands_take_a_space_before_letters_and_braces_at_the_end() {
        // Oracle: `<'a>` gives `\textless\textquotesingle a\textgreater{}`.
        assert_eq!(text("<'a>"), "\\textless\\textquotesingle a\\textgreater{}");
        assert_eq!(text("'1"), "\\textquotesingle1");
        assert_eq!(text("~ "), "\\textasciitilde{} ");
        assert_eq!(text("\\x"), "\\textbackslash x");
        assert_eq!(text("…"), "\\ldots{}");
    }

    #[test]
    fn text_escapes_specials_and_breaks_dash_ligatures() {
        assert_eq!(text("{}$%&_#^[]"), "\\{\\}\\$\\%\\&\\_\\#\\^{}{[}{]}");
        assert_eq!(text("a--b"), "a-\\/-b");
        assert_eq!(text("–-"), "---");
        assert_eq!(text("‘‘x’’"), "`\\,`x'\\,'");
        assert_eq!(text("“x”"), "``x''");
        assert_eq!(text("a\u{a0}b"), "a~b");
        // Oracle: `x\u{200b}y\u{ad}z\u{202f}w` and the Spanish ligatures.
        assert_eq!(
            text("x\u{200b}y\u{ad}z\u{202f}w"),
            "x\\hspace{0pt}y\\-z\\,w"
        );
        assert_eq!(text("!`e?`f!x"), "!{\\kern0pt}`e?{\\kern0pt}`f!x");
        assert_eq!(string_to_latex(StringContext::Text, "!`", false), "!`");
        assert_eq!(string_to_latex(StringContext::Text, "“x”—", false), "“x”—");
    }

    #[test]
    fn literal_hyphens_before_smart_dashes_stay_separate() {
        for (input, expected) in [
            ("--", r"-\/-"),
            ("-–", r"-\/--"),
            ("-—", r"-\/---"),
            ("a -– b", r"a -\/-- b"),
            ("---", r"-\/-\/-"),
            ("–-", "---"),
        ] {
            assert_eq!(text(input), expected);
        }
        assert_eq!(string_to_latex(StringContext::Text, "-–", false), "-–");
        assert_eq!(string_to_latex(StringContext::Code, "-—", true), "-—");
    }

    #[test]
    fn code_commands_always_take_braces() {
        let code = |s| string_to_latex(StringContext::Code, s, true);
        assert_eq!(code("'a`b"), "\\textquotesingle{}a\\textasciigrave{}b");
        assert_eq!(
            code("~a\\b|<>"),
            "\\textasciitilde{}a\\textbackslash{}b\\textbar{}\\textless{}\\textgreater{}"
        );
        assert_eq!(code("“–"), "“–");
        assert_eq!(
            code("a\u{a0}b\u{200b}c!`"),
            "a~b\\hspace{0pt}c!\\textasciigrave{}"
        );
    }

    #[test]
    fn urls_keep_most_characters() {
        let url = |s: &str| string_to_latex(StringContext::Url, &escape_uri(s), true);
        assert_eq!(url("u'a~$&_@"), "u'a~$&_@");
        assert_eq!(url("a b%#\\\"{"), "a\\%20b\\%\\#/\\%22\\%7B");
        assert_eq!(url("…"), "…");
    }

    #[test]
    fn labels_encode_other_characters() {
        assert_eq!(to_label("a_b-c:d"), "a_b-c:d");
        assert_eq!(to_label("a b/é"), "aux20bux2fuxe9");
        // Oracle: a span with each identifier and a link to it.
        assert_eq!(to_label("a[b"), "aux5cux255Bb");
        assert_eq!(to_label("a%b#c\\d`"), "aux5cux25bux5cux23cux2fdux5cux2560");
    }
}
