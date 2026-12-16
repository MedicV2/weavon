//! The text of an HTML body, for a message with no plain text body.
//!
//! The conversion keeps the words and the paragraph breaks. A block
//! element starts a new paragraph, `<br>` starts a new line, and the
//! content of `head`, `script`, `style`, `title`, `template` and `noscript`
//! is dropped.
//! Character references are decoded.

const HIDDEN: [&str; 6] = ["head", "script", "style", "title", "template", "noscript"];

const BLOCKS: [&str; 26] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "div",
    "dl",
    "dt",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tr",
    "ul",
    "body",
];

const ENTITIES: [(&str, char); 12] = [
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{A0}'),
    ("copy", '\u{A9}'),
    ("reg", '\u{AE}'),
    ("mdash", '\u{2014}'),
    ("ndash", '\u{2013}'),
    ("hellip", '\u{2026}'),
    ("euro", '\u{20AC}'),
];

pub(crate) fn html_to_text(html: &str) -> String {
    let (mut rest, tail) = html.split_at(html.rfind('>').map_or(0, |end| end + 1));
    let mut out = Text::default();
    while let Some(start) = rest.find('<') {
        out.text(rest.get(..start).unwrap_or_default());
        rest = rest.get(start..).unwrap_or_default();
        rest = match Tag::parse(rest) {
            Some((tag, after)) => tag.apply(&mut out, after),
            None => {
                out.text("<");
                rest.get(1..).unwrap_or_default()
            }
        };
    }
    out.text(rest);
    out.text(tail);
    out.finish()
}

struct Tag<'a> {
    name: &'a str,
    closing: bool,
}

impl<'a> Tag<'a> {
    fn parse(text: &'a str) -> Option<(Tag<'a>, &'a str)> {
        let inner = text.get(1..)?;
        if let Some(comment) = inner.strip_prefix("!--") {
            let end = comment.find("-->").map_or(comment.len(), |end| end + 3);
            return Some((Tag::comment(), comment.get(end..).unwrap_or_default()));
        }
        let (closing, inner) = match inner.strip_prefix('/') {
            Some(after) => (true, after),
            None => (false, inner),
        };
        let first = inner.chars().next()?;
        if !(first.is_ascii_alphabetic() || matches!(first, '!' | '?')) {
            return None;
        }
        let name_len = inner
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(inner.len());
        let name = inner.get(..name_len).unwrap_or_default();
        let tag = Tag { name, closing };
        let after = tag_end(inner).map_or("", |end| inner.get(end + 1..).unwrap_or_default());
        Some((tag, after))
    }

    fn comment() -> Tag<'a> {
        Tag {
            name: "",
            closing: false,
        }
    }

    fn is(&self, names: &[&str]) -> bool {
        names
            .iter()
            .any(|name| self.name.eq_ignore_ascii_case(name))
    }

    fn apply<'t>(&self, out: &mut Text, after: &'t str) -> &'t str {
        if self.is(&["br"]) {
            out.line_break();
        } else if self.is(&["td", "th"]) {
            out.text(" ");
        } else if self.is(&BLOCKS) {
            out.paragraph_break();
        } else if !self.closing && self.is(&HIDDEN) {
            return skip_element(after, self.name);
        }
        after
    }
}

/// A quoted attribute value with no closing quote runs to the end of the
/// text, as in the HTML tokenizer, so the tag has no end.
fn tag_end(tag: &str) -> Option<usize> {
    let bytes = tag.as_bytes();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'>' => return Some(at),
            b'=' => {
                let rest = bytes.get(at + 1..).unwrap_or_default();
                let value = at + 1 + rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
                if let Some(&quote @ (b'"' | b'\'')) = bytes.get(value) {
                    let rest = bytes.get(value + 1..).unwrap_or_default();
                    at = value + 1 + rest.iter().position(|&byte| byte == quote)?;
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn skip_element<'t>(text: &'t str, name: &str) -> &'t str {
    let mut rest = text;
    while let Some(start) = rest.find("</") {
        let candidate = rest.get(start + 2..).unwrap_or_default();
        let matches = candidate
            .get(..name.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(name));
        if matches {
            let end = candidate.find('>').map_or(candidate.len(), |end| end + 1);
            return candidate.get(end..).unwrap_or_default();
        }
        rest = candidate;
    }
    ""
}

#[derive(Default)]
struct Text {
    out: String,
    space: bool,
}

impl Text {
    fn text(&mut self, html: &str) {
        let mut rest = html;
        while !rest.is_empty() {
            let (plain, reference) = match rest.find('&') {
                Some(amp) => rest.split_at(amp),
                None => (rest, ""),
            };
            self.words(plain);
            if reference.is_empty() {
                break;
            }
            let (decoded, after) = decode_reference(reference);
            match decoded {
                Some(c) => self.push(c),
                None => self.push('&'),
            }
            rest = after;
        }
    }

    fn words(&mut self, text: &str) {
        for c in text.chars() {
            if c.is_ascii_whitespace() {
                self.space = !self.out.is_empty() && !self.out.ends_with('\n');
            } else {
                self.push(c);
            }
        }
    }

    fn push(&mut self, c: char) {
        if std::mem::take(&mut self.space) {
            self.out.push(' ');
        }
        self.out.push(c);
    }

    fn line_break(&mut self) {
        self.space = false;
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    fn paragraph_break(&mut self) {
        self.line_break();
        self.line_break();
    }

    fn finish(self) -> String {
        self.out
    }
}

fn decode_reference(text: &str) -> (Option<char>, &str) {
    let after_amp = text.get(1..).unwrap_or_default();
    let Some(end) = after_amp.bytes().take(33).position(|byte| byte == b';') else {
        return (None, after_amp);
    };
    let name = after_amp.get(..end).unwrap_or_default();
    let rest = after_amp.get(end + 1..).unwrap_or_default();
    let decoded = match name.strip_prefix('#') {
        Some(number) => {
            let value = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => number.parse().ok(),
            };
            value.and_then(char::from_u32).filter(|&c| c != '\0')
        }
        None => ENTITIES
            .iter()
            .find(|(entity, _)| *entity == name)
            .map(|&(_, c)| c),
    };
    match decoded {
        Some(c) => (Some(c), rest),
        None => (None, after_amp),
    }
}
