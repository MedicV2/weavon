use super::transfer::{self, TransferEncoding, hex};
use super::{AttachmentBodies, charset};

struct Word<'a> {
    charset: &'a str,
    bytes: Vec<u8>,
    len: usize,
}

/// Parses the encoded word at the start of `text`. The language suffix of
/// RFC 2231 section 5 (`charset*language`) is dropped.
fn word(text: &str) -> Option<Word<'_>> {
    let mut fields = text.strip_prefix("=?")?.splitn(4, '?');
    let (charset, encoding, encoded) = (fields.next()?, fields.next()?, fields.next()?);
    let rest = fields.next()?.strip_prefix('=')?;
    let valid = |part: &str| !part.contains(|c: char| c.is_ascii_whitespace());
    if !valid(charset) || !valid(encoded) {
        return None;
    }
    let charset = charset.split('*').next().unwrap_or(charset);
    if charset.is_empty() {
        return None;
    }
    let bytes = weavon_ast::match_name! { encoding,
        "B" | "b" => {
            let decoded = transfer::decode(
                &TransferEncoding::Base64,
                encoded.as_bytes(),
                usize::MAX,
                AttachmentBodies::Keep,
            )
            .ok()?;
            if decoded.malformed {
                return None;
            }
            decoded.bytes
        },
        "Q" | "q" => q_decode(encoded.as_bytes()),
        _ => return None,
    };
    Some(Word {
        charset,
        bytes,
        len: text.len() - rest.len(),
    })
}

fn q_decode(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut index = 0;
    while let Some(&byte) = text.get(index) {
        let escaped = (byte == b'=')
            .then(|| text.get(index + 1..index + 3))
            .flatten()
            .and_then(|pair| Some(hex(pair[0])? << 4 | hex(pair[1])?));
        match (byte, escaped) {
            (_, Some(value)) => {
                out.push(value);
                index += 3;
            }
            (b'_', None) => {
                out.push(b' ');
                index += 1;
            }
            (_, None) => {
                out.push(byte);
                index += 1;
            }
        }
    }
    out
}

struct Run<'a> {
    charset: &'a str,
    bytes: Vec<u8>,
}

impl Run<'_> {
    fn flush(self, out: &mut String, unknown_charsets: &mut Vec<String>) {
        if !charset::is_known(self.charset) {
            unknown_charsets.push(self.charset.to_owned());
        }
        out.push_str(&charset::decode(self.charset, &self.bytes));
    }
}

/// Decodes the RFC 2047 encoded words in `text`. White space between two
/// encoded words goes away (RFC 2047 section 6.2), and white space between
/// an encoded word and other text stays.
pub(super) fn decode(text: &str, unknown_charsets: &mut Vec<String>) -> String {
    if !text.contains("=?") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut run: Option<Run<'_>> = None;
    let mut gap = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(word) = word(rest) {
            rest = &rest[word.len..];
            match run.as_mut() {
                Some(open) if open.charset.eq_ignore_ascii_case(word.charset) => {
                    open.bytes.extend_from_slice(&word.bytes);
                }
                _ => {
                    if let Some(done) = run.take() {
                        done.flush(&mut out, unknown_charsets);
                    }
                    run = Some(Run {
                        charset: word.charset,
                        bytes: word.bytes,
                    });
                }
            }
            gap.clear();
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if run.is_some() && c.is_ascii_whitespace() {
            gap.push(c);
            continue;
        }
        if let Some(done) = run.take() {
            done.flush(&mut out, unknown_charsets);
        }
        out.push_str(&gap);
        gap.clear();
        out.push(c);
    }
    if let Some(done) = run {
        done.flush(&mut out, unknown_charsets);
    }
    out.push_str(&gap);
    out
}
