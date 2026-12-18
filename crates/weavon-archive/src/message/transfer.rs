use super::headers::trim_wsp_end;
use super::{AttachmentBodies, word_scan};

/// The `Content-Transfer-Encoding` of a part (RFC 2045 section 6).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransferEncoding {
    /// `7bit`, the default.
    SevenBit,
    /// `8bit`.
    EightBit,
    /// `binary`.
    Binary,
    /// `quoted-printable`.
    QuotedPrintable,
    /// `base64`.
    Base64,
    /// Another encoding, in lowercase. The parser keeps the body unchanged.
    Other(String),
}

impl TransferEncoding {
    pub(super) fn parse(value: Option<&str>) -> Self {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return TransferEncoding::SevenBit;
        };
        weavon_ast::match_name! { value.to_ascii_lowercase().as_str(),
            "7bit" => TransferEncoding::SevenBit,
            "8bit" => TransferEncoding::EightBit,
            "binary" => TransferEncoding::Binary,
            "quoted-printable" => TransferEncoding::QuotedPrintable,
            "base64" => TransferEncoding::Base64,
            other => TransferEncoding::Other(other.to_owned()),
        }
    }
}

pub(super) struct Decoded {
    pub(super) bytes: Vec<u8>,
    pub(super) len: usize,
    pub(super) malformed: bool,
}

pub(super) struct OverCap;

pub(super) fn decode(
    encoding: &TransferEncoding,
    input: &[u8],
    cap: usize,
    body_mode: AttachmentBodies,
) -> Result<Decoded, OverCap> {
    match (encoding, body_mode) {
        (TransferEncoding::Base64, AttachmentBodies::Keep) => base64(input, cap),
        (TransferEncoding::Base64, AttachmentBodies::Skip) => base64_len(input, cap),
        (TransferEncoding::QuotedPrintable, AttachmentBodies::Keep) => {
            quoted_printable(input, Output::new(input.len(), cap))
        }
        (TransferEncoding::QuotedPrintable, AttachmentBodies::Skip) => {
            quoted_printable(input, Count { len: 0, cap })
        }
        _ if input.len() > cap => Err(OverCap),
        _ => Ok(Decoded {
            bytes: match body_mode {
                AttachmentBodies::Keep => input.to_vec(),
                AttachmentBodies::Skip => Vec::new(),
            },
            len: input.len(),
            malformed: false,
        }),
    }
}

trait Sink {
    fn push(&mut self, byte: u8) -> Result<(), OverCap>;
    fn extend(&mut self, bytes: &[u8]) -> Result<(), OverCap>;
    fn finish(self, malformed: bool) -> Decoded;
}

struct Output {
    bytes: Vec<u8>,
    cap: usize,
}

impl Output {
    fn new(estimate: usize, cap: usize) -> Self {
        Output {
            bytes: Vec::with_capacity(estimate.min(cap)),
            cap,
        }
    }
}

impl Sink for Output {
    fn push(&mut self, byte: u8) -> Result<(), OverCap> {
        if self.bytes.len() == self.cap {
            return Err(OverCap);
        }
        self.bytes.push(byte);
        Ok(())
    }

    fn extend(&mut self, bytes: &[u8]) -> Result<(), OverCap> {
        if bytes.len() > self.cap - self.bytes.len() {
            return Err(OverCap);
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn finish(self, malformed: bool) -> Decoded {
        Decoded {
            len: self.bytes.len(),
            bytes: self.bytes,
            malformed,
        }
    }
}

struct Count {
    len: usize,
    cap: usize,
}

impl Sink for Count {
    fn push(&mut self, _: u8) -> Result<(), OverCap> {
        if self.len == self.cap {
            return Err(OverCap);
        }
        self.len += 1;
        Ok(())
    }

    fn extend(&mut self, bytes: &[u8]) -> Result<(), OverCap> {
        if bytes.len() > self.cap - self.len {
            return Err(OverCap);
        }
        self.len += bytes.len();
        Ok(())
    }

    fn finish(self, malformed: bool) -> Decoded {
        Decoded {
            bytes: Vec::new(),
            len: self.len,
            malformed,
        }
    }
}

#[inline(always)]
fn sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// A group of 4 characters ends with `==` after 2 characters or with `=`
/// after 3 characters (RFC 4648 section 4).
fn valid_group_end(sextets: u8, pads: u8) -> bool {
    match pads {
        0 => sextets != 1,
        _ => matches!((sextets, pads), (2, 2) | (3, 1)),
    }
}

fn base64(input: &[u8], cap: usize) -> Result<Decoded, OverCap> {
    let mut out = Output::new(input.len() / 4 * 3, cap);
    let mut malformed = false;
    let (mut acc, mut bits) = (0u32, 0u32);
    let (mut sextets, mut pads) = (0u8, 0u8);
    for &byte in input {
        if let Some(value) = sextet(byte) {
            if pads > 0 {
                malformed |= !valid_group_end(sextets, pads);
                (acc, bits, sextets, pads) = (0, 0, 0, 0);
            }
            acc = (acc << 6) | u32::from(value);
            bits += 6;
            sextets = (sextets + 1) % 4;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8)?;
                acc &= (1 << bits) - 1;
            }
        } else if byte == b'=' {
            pads = pads.saturating_add(1);
        } else if !byte.is_ascii_whitespace() {
            malformed = true;
        }
    }
    Ok(out.finish(malformed || !valid_group_end(sextets, pads)))
}

fn base64_len(input: &[u8], cap: usize) -> Result<Decoded, OverCap> {
    let decoded_len = |run: usize| run / 4 * 3 + (run % 4).saturating_sub(1);
    let (mut len, mut malformed) = (0usize, false);
    let (mut run, mut pads) = (0usize, 0u8);
    let mut rest = input;
    loop {
        let sextets = word_scan::base64_prefix_len(rest);
        if sextets > 0 && pads > 0 {
            malformed |= !valid_group_end((run % 4) as u8, pads);
            len += decoded_len(run);
            (run, pads) = (0, 0);
        }
        run += sextets;
        let Some((&byte, after)) = rest.get(sextets..).and_then(<[u8]>::split_first) else {
            break;
        };
        if byte == b'=' {
            pads = pads.saturating_add(1);
        } else if !byte.is_ascii_whitespace() {
            malformed = true;
        }
        rest = after;
    }
    len += decoded_len(run);
    if len > cap {
        return Err(OverCap);
    }
    Ok(Decoded {
        bytes: Vec::new(),
        len,
        malformed: malformed || !valid_group_end((run % 4) as u8, pads),
    })
}

pub(super) fn hex(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// The decoder deletes the spaces and tabs at the end of each line, as rule 3
/// of RFC 2045 section 6.7 requires.
fn quoted_printable(input: &[u8], mut out: impl Sink) -> Result<Decoded, OverCap> {
    let mut malformed = false;
    let mut rest = input;
    while !rest.is_empty() {
        let (line, eol, after) = match word_scan::find(rest, b'\n') {
            Some(at) => {
                let end = if at > 0 && rest[at - 1] == b'\r' {
                    at - 1
                } else {
                    at
                };
                (&rest[..end], &rest[end..=at], &rest[at + 1..])
            }
            None => (rest, &[][..], &[][..]),
        };
        rest = after;
        let line = trim_wsp_end(line);
        let (line, soft_break) = match line.strip_suffix(b"=") {
            Some(line) if !eol.is_empty() => (line, true),
            _ => (line, false),
        };
        let mut index = 0;
        while let Some(&byte) = line.get(index) {
            let escaped = line
                .get(index + 1..index + 3)
                .and_then(|pair| Some(hex(pair[0])? << 4 | hex(pair[1])?));
            match (byte, escaped) {
                (b'=', Some(value)) => {
                    out.push(value)?;
                    index += 3;
                }
                (b'=', None) => {
                    malformed = true;
                    out.push(b'=')?;
                    index += 1;
                }
                _ => {
                    out.push(byte)?;
                    index += 1;
                }
            }
        }
        if !soft_break {
            out.extend(eol)?;
        }
    }
    Ok(out.finish(malformed))
}
