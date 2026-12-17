use std::borrow::Cow;

use weavon_core::shared::{named_entity, numeric_entity};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Text(&'a [u8]),
    Start {
        name: &'a [u8],
        attrs: &'a [u8],
        closed: bool,
    },
    End {
        name: &'a [u8],
    },
}

const RAW_TEXT: [&[u8]; 2] = [b"script", b"style"];
const MAX_ENTITY_LEN: usize = 32;

pub(crate) fn find_byte(haystack: &[u8], needle: u8) -> Option<usize> {
    const ONES: u64 = u64::from_le_bytes([0x01; 8]);
    const HIGHS: u64 = u64::from_le_bytes([0x80; 8]);
    let pattern = ONES * u64::from(needle);
    let first = |word: &[u8; 8]| {
        let diff = u64::from_le_bytes(*word) ^ pattern;
        let zeros = diff.wrapping_sub(ONES) & !diff & HIGHS;
        (zeros != 0).then_some(zeros.trailing_zeros() as usize / 8)
    };
    let (words, tail) = haystack.as_chunks::<8>();
    for (index, word) in words.iter().enumerate() {
        if let Some(at) = first(word) {
            return Some(8 * index + at);
        }
    }
    let mut last = [!needle; 8];
    last[..tail.len()].copy_from_slice(tail);
    first(&last).map(|at| 8 * words.len() + at)
}

pub(crate) struct Tokens<'a> {
    html: &'a [u8],
    pos: usize,
    raw_end: Option<&'static [u8]>,
    no_double_quote_after: usize,
    no_single_quote_after: usize,
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(html: &'a [u8]) -> Self {
        Tokens {
            html,
            pos: 0,
            raw_end: None,
            no_double_quote_after: usize::MAX,
            no_single_quote_after: usize::MAX,
        }
    }

    fn search(&self, from: usize, needle: &[u8]) -> Option<usize> {
        let (&first, tail) = needle.split_first()?;
        let mut at = from;
        loop {
            at += find_byte(self.html.get(at..)?, first)?;
            if self.html[at + 1..].starts_with(tail) {
                return Some(at);
            }
            at += 1;
        }
    }

    fn skip_past(&mut self, from: usize, needle: &[u8]) {
        self.pos = self
            .search(from, needle)
            .map_or(self.html.len(), |at| at + needle.len());
    }

    /// Finds the end tag of the raw text element `name`: `</`, the name,
    /// and then white space, `/`, or `>`, as in the script data end tag
    /// name state of the WHATWG HTML tokenizer.
    fn raw_text_end(&self, from: usize, name: &[u8]) -> usize {
        let mut at = from;
        while let Some(found) = self.search(at, b"</") {
            let after = found + 2 + name.len();
            let named = self
                .html
                .get(found + 2..after)
                .is_some_and(|found| found.eq_ignore_ascii_case(name));
            let ends = self
                .html
                .get(after)
                .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>'));
            if named && ends {
                return found;
            }
            at = found + 2;
        }
        self.html.len()
    }

    fn name_end(&self, from: usize) -> usize {
        let is_name = |byte: &u8| byte.is_ascii_alphanumeric() || b":_-.".contains(byte);
        self.html
            .get(from..)
            .and_then(|rest| rest.iter().position(|byte| !is_name(byte)))
            .map_or(self.html.len(), |at| from + at)
    }

    fn tag_end(&mut self, from: usize) -> usize {
        let html = self.html;
        let mut at = from;
        while let Some(&byte) = html.get(at) {
            at += 1;
            match byte {
                b'>' => return at - 1,
                b'=' => {
                    while html.get(at).is_some_and(u8::is_ascii_whitespace) {
                        at += 1;
                    }
                    if let Some(&quote @ (b'"' | b'\'')) = html.get(at) {
                        match self.quote_end(at + 1, quote) {
                            Some(end) => at = end + 1,
                            None => return self.search(at, b">").unwrap_or(html.len()),
                        }
                    }
                }
                _ => {}
            }
        }
        html.len()
    }

    fn quote_end(&mut self, from: usize, quote: u8) -> Option<usize> {
        let missing = match quote {
            b'"' => &mut self.no_double_quote_after,
            _ => &mut self.no_single_quote_after,
        };
        if from >= *missing {
            return None;
        }
        let found = find_byte(&self.html[from..], quote);
        if found.is_none() {
            *missing = from;
        }
        found.map(|at| from + at)
    }

    fn name(&self, from: usize, to: usize) -> &'a [u8] {
        self.html.get(from..to).unwrap_or_default()
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = (usize, Token<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let html = self.html;
        loop {
            let start = self.pos;
            if start >= html.len() {
                return None;
            }
            if let Some(raw) = self.raw_end.take() {
                self.pos = self.raw_text_end(start, raw);
                continue;
            }
            let rest = html.get(start..).unwrap_or_default();
            if rest.first() != Some(&b'<') {
                let end = find_byte(rest, b'<').unwrap_or(rest.len());
                self.pos = start + end;
                return Some((start, Token::Text(&rest[..end])));
            }
            let second = rest.get(1).copied().unwrap_or_default();
            if second == b'!' && rest.starts_with(b"<!--") {
                self.skip_past(start + 4, b"-->");
            } else if second == b'!' && rest.starts_with(b"<![CDATA[") {
                let end = self.search(start + 9, b"]]>").unwrap_or(html.len());
                self.pos = (end + 3).min(html.len());
                return Some((start, Token::Text(&html[start + 9..end])));
            } else if second == b'!' || second == b'?' {
                self.skip_past(start + 2, b">");
            } else if second == b'/' && rest.get(2).is_some_and(u8::is_ascii_alphabetic) {
                let name_end = self.name_end(start + 2);
                let name = self.name(start + 2, name_end);
                self.skip_past(name_end, b">");
                return Some((start, Token::End { name }));
            } else if second.is_ascii_alphabetic() {
                let name_end = self.name_end(start + 1);
                let name = self.name(start + 1, name_end);
                let tag_end = self.tag_end(name_end);
                let attrs = html.get(name_end..tag_end).unwrap_or_default();
                let closed = attrs.trim_ascii_end().ends_with(b"/");
                self.pos = (tag_end + 1).min(html.len());
                if !closed {
                    self.raw_end = RAW_TEXT
                        .into_iter()
                        .find(|raw| raw.eq_ignore_ascii_case(name));
                }
                return Some((
                    start,
                    Token::Start {
                        name,
                        attrs,
                        closed,
                    },
                ));
            } else {
                self.pos = start + 1;
                return Some((start, Token::Text(&rest[..1])));
            }
        }
    }
}

pub(crate) fn attr<'a>(attrs: &'a [u8], wanted: &str) -> Option<&'a [u8]> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_ascii_start();
        while let Some(tail) = rest.strip_prefix(b"/") {
            rest = tail.trim_ascii_start();
        }
        if rest.is_empty() {
            return None;
        }
        let name_len = rest
            .iter()
            .position(|&byte| byte.is_ascii_whitespace() || b"=/>".contains(&byte))
            .unwrap_or(rest.len())
            .max(1);
        let (name, tail) = rest.split_at(name_len);
        rest = tail.trim_ascii_start();
        let mut value: &[u8] = &[];
        if let Some(tail) = rest.strip_prefix(b"=") {
            rest = tail.trim_ascii_start();
            match rest.first() {
                Some(&quote @ (b'"' | b'\'')) => {
                    let inner = &rest[1..];
                    let end = inner
                        .iter()
                        .position(|&byte| byte == quote)
                        .unwrap_or(inner.len());
                    value = &inner[..end];
                    rest = inner.get(end + 1..).unwrap_or_default();
                }
                _ => {
                    let end = rest
                        .iter()
                        .position(u8::is_ascii_whitespace)
                        .unwrap_or(rest.len());
                    value = &rest[..end];
                    rest = &rest[end..];
                }
            }
        }
        if name.eq_ignore_ascii_case(wanted.as_bytes()) {
            return Some(value);
        }
    }
}

const HTML4_ENTITIES: [(&str, char); 147] = [
    ("AElig", '\u{C6}'),
    ("Aacute", '\u{C1}'),
    ("Acirc", '\u{C2}'),
    ("Agrave", '\u{C0}'),
    ("Aring", '\u{C5}'),
    ("Atilde", '\u{C3}'),
    ("Auml", '\u{C4}'),
    ("Ccedil", '\u{C7}'),
    ("Dagger", '\u{2021}'),
    ("ETH", '\u{D0}'),
    ("Eacute", '\u{C9}'),
    ("Ecirc", '\u{CA}'),
    ("Egrave", '\u{C8}'),
    ("Euml", '\u{CB}'),
    ("Iacute", '\u{CD}'),
    ("Icirc", '\u{CE}'),
    ("Igrave", '\u{CC}'),
    ("Iuml", '\u{CF}'),
    ("Ntilde", '\u{D1}'),
    ("OElig", '\u{152}'),
    ("Oacute", '\u{D3}'),
    ("Ocirc", '\u{D4}'),
    ("Ograve", '\u{D2}'),
    ("Oslash", '\u{D8}'),
    ("Otilde", '\u{D5}'),
    ("Ouml", '\u{D6}'),
    ("Prime", '\u{2033}'),
    ("Scaron", '\u{160}'),
    ("THORN", '\u{DE}'),
    ("Uacute", '\u{DA}'),
    ("Ucirc", '\u{DB}'),
    ("Ugrave", '\u{D9}'),
    ("Uuml", '\u{DC}'),
    ("Yacute", '\u{DD}'),
    ("Yuml", '\u{178}'),
    ("aacute", '\u{E1}'),
    ("acirc", '\u{E2}'),
    ("acute", '\u{B4}'),
    ("aelig", '\u{E6}'),
    ("agrave", '\u{E0}'),
    ("amp", '\u{26}'),
    ("apos", '\u{27}'),
    ("aring", '\u{E5}'),
    ("atilde", '\u{E3}'),
    ("auml", '\u{E4}'),
    ("bdquo", '\u{201E}'),
    ("brvbar", '\u{A6}'),
    ("bull", '\u{2022}'),
    ("ccedil", '\u{E7}'),
    ("cedil", '\u{B8}'),
    ("cent", '\u{A2}'),
    ("circ", '\u{2C6}'),
    ("copy", '\u{A9}'),
    ("curren", '\u{A4}'),
    ("dagger", '\u{2020}'),
    ("darr", '\u{2193}'),
    ("deg", '\u{B0}'),
    ("divide", '\u{F7}'),
    ("eacute", '\u{E9}'),
    ("ecirc", '\u{EA}'),
    ("egrave", '\u{E8}'),
    ("emsp", '\u{2003}'),
    ("ensp", '\u{2002}'),
    ("eth", '\u{F0}'),
    ("euml", '\u{EB}'),
    ("euro", '\u{20AC}'),
    ("fnof", '\u{192}'),
    ("frac12", '\u{BD}'),
    ("frac14", '\u{BC}'),
    ("frac34", '\u{BE}'),
    ("frasl", '\u{2044}'),
    ("ge", '\u{2265}'),
    ("gt", '\u{3E}'),
    ("harr", '\u{2194}'),
    ("hellip", '\u{2026}'),
    ("iacute", '\u{ED}'),
    ("icirc", '\u{EE}'),
    ("iexcl", '\u{A1}'),
    ("igrave", '\u{EC}'),
    ("infin", '\u{221E}'),
    ("iquest", '\u{BF}'),
    ("iuml", '\u{EF}'),
    ("laquo", '\u{AB}'),
    ("larr", '\u{2190}'),
    ("ldquo", '\u{201C}'),
    ("le", '\u{2264}'),
    ("lrm", '\u{200E}'),
    ("lsaquo", '\u{2039}'),
    ("lsquo", '\u{2018}'),
    ("lt", '\u{3C}'),
    ("macr", '\u{AF}'),
    ("mdash", '\u{2014}'),
    ("micro", '\u{B5}'),
    ("middot", '\u{B7}'),
    ("minus", '\u{2212}'),
    ("nbsp", '\u{A0}'),
    ("ndash", '\u{2013}'),
    ("ne", '\u{2260}'),
    ("not", '\u{AC}'),
    ("ntilde", '\u{F1}'),
    ("oacute", '\u{F3}'),
    ("ocirc", '\u{F4}'),
    ("oelig", '\u{153}'),
    ("ograve", '\u{F2}'),
    ("oline", '\u{203E}'),
    ("ordf", '\u{AA}'),
    ("ordm", '\u{BA}'),
    ("oslash", '\u{F8}'),
    ("otilde", '\u{F5}'),
    ("ouml", '\u{F6}'),
    ("para", '\u{B6}'),
    ("permil", '\u{2030}'),
    ("plusmn", '\u{B1}'),
    ("pound", '\u{A3}'),
    ("prime", '\u{2032}'),
    ("quot", '\u{22}'),
    ("raquo", '\u{BB}'),
    ("rarr", '\u{2192}'),
    ("rdquo", '\u{201D}'),
    ("reg", '\u{AE}'),
    ("rlm", '\u{200F}'),
    ("rsaquo", '\u{203A}'),
    ("rsquo", '\u{2019}'),
    ("sbquo", '\u{201A}'),
    ("scaron", '\u{161}'),
    ("sect", '\u{A7}'),
    ("shy", '\u{AD}'),
    ("sup1", '\u{B9}'),
    ("sup2", '\u{B2}'),
    ("sup3", '\u{B3}'),
    ("szlig", '\u{DF}'),
    ("thinsp", '\u{2009}'),
    ("thorn", '\u{FE}'),
    ("tilde", '\u{2DC}'),
    ("times", '\u{D7}'),
    ("trade", '\u{2122}'),
    ("uacute", '\u{FA}'),
    ("uarr", '\u{2191}'),
    ("ucirc", '\u{FB}'),
    ("ugrave", '\u{F9}'),
    ("uml", '\u{A8}'),
    ("uuml", '\u{FC}'),
    ("yacute", '\u{FD}'),
    ("yen", '\u{A5}'),
    ("yuml", '\u{FF}'),
    ("zwj", '\u{200D}'),
    ("zwnj", '\u{200C}'),
];

fn html4_entity(name: &str) -> Option<char> {
    let index = HTML4_ENTITIES
        .binary_search_by(|(found, _)| found.cmp(&name))
        .ok()?;
    HTML4_ENTITIES.get(index).map(|(_, c)| *c)
}

pub(crate) fn decode_entities(text: &str) -> Cow<'_, str> {
    let Some(mut at) = find_byte(text.as_bytes(), b'&') else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        out.push_str(&rest[..at]);
        let body = &rest[at + 1..];
        let len = body
            .bytes()
            .position(|byte| !(byte.is_ascii_alphanumeric() || byte == b'#'))
            .unwrap_or(body.len())
            .min(MAX_ENTITY_LEN);
        let name = &body[..len];
        let has_semicolon = body[len..].starts_with(';');
        let mut buffer = [0; 4];
        let decoded = match name.strip_prefix('#') {
            Some(number) => {
                let (digits, hex) = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => (hex, true),
                    None => (number, false),
                };
                numeric_entity(digits, hex).map(|c| &*c.encode_utf8(&mut buffer))
            }
            None if has_semicolon => match html4_entity(name) {
                Some(c) => Some(&*c.encode_utf8(&mut buffer)),
                None => named_entity(&body[..=len]),
            },
            None => named_entity(name),
        };
        match decoded {
            Some(decoded) if !name.is_empty() => {
                out.push_str(decoded);
                rest = &body[len + usize::from(has_semicolon)..];
            }
            _ => {
                out.push('&');
                rest = body;
            }
        }
        let Some(next) = find_byte(rest.as_bytes(), b'&') else {
            break;
        };
        at = next;
    }
    out.push_str(rest);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use weavon_core::shared::named_entity;

    use super::{HTML4_ENTITIES, Token, Tokens, attr, decode_entities, find_byte};

    fn names(html: &str) -> Vec<String> {
        Tokens::new(html.as_bytes())
            .map(|(offset, token)| match token {
                Token::Text(text) => format!("{offset}:{}", String::from_utf8_lossy(text)),
                Token::Start { name, closed, .. } => {
                    let name = String::from_utf8_lossy(name).to_ascii_lowercase();
                    format!("{offset}:<{name}{}>", if closed { "/" } else { "" })
                }
                Token::End { name } => {
                    format!(
                        "{offset}:</{}>",
                        String::from_utf8_lossy(name).to_ascii_lowercase()
                    )
                }
            })
            .collect()
    }

    #[test]
    fn find_byte_finds_the_first_match_in_each_position() {
        for len in 0..20 {
            for at in 0..len {
                let mut bytes = vec![b'a'; len];
                bytes[at] = b'<';
                bytes[len - 1] = b'<';
                assert_eq!(find_byte(&bytes, b'<'), Some(at), "{len} {at}");
            }
            assert_eq!(find_byte(&vec![0xFF; len], 0x7F), None);
        }
        assert_eq!(find_byte("é&".as_bytes(), b'&'), Some(2));
    }

    #[test]
    fn tokens_skip_comments_scripts_and_declarations() {
        assert_eq!(
            names(
                "<!DOCTYPE html><P class='a>b'>x<!-- y --><script>if (a<b) {}</script>1 < 2<br/></p>"
            ),
            [
                "15:<p>",
                "30:x",
                "41:<script>",
                "60:</script>",
                "69:1 ",
                "71:<",
                "72: 2",
                "74:<br/>",
                "79:</p>"
            ]
        );
    }

    #[test]
    fn attributes_take_quoted_unquoted_and_empty_values() {
        let attrs = br#" filepos=0000012 alt="A &amp; B" hidden data-x='y'/"#;
        assert_eq!(attr(attrs, "filepos"), Some(&b"0000012"[..]));
        assert_eq!(attr(attrs, "ALT"), Some(&b"A &amp; B"[..]));
        assert_eq!(attr(attrs, "hidden"), Some(&b""[..]));
        assert_eq!(attr(attrs, "data-x"), Some(&b"y"[..]));
        assert_eq!(attr(attrs, "src"), None);
    }

    #[test]
    fn html4_entities_are_the_entities_of_the_full_table() {
        assert!(HTML4_ENTITIES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for (name, c) in HTML4_ENTITIES {
            assert_eq!(
                named_entity(&format!("{name};")),
                Some(c.to_string().as_str()),
                "{name}"
            );
        }
    }

    #[test]
    fn entities_decode_named_numeric_and_legacy_references() {
        assert_eq!(
            decode_entities("&lt;a&gt; &amp &eacute;&#233;&#xE9; &bogus; & &#0;"),
            "<a> & ééé &bogus; & \u{FFFD}"
        );
    }
}
