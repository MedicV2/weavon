//! A minimal RFC 6455 WebSocket: the opening handshake and the frames of a
//! server.
//!
//! The server reads masked client frames and refuses unmasked ones, as
//! RFC 6455 section 5.1 requires. It writes unmasked frames.

use std::io::{self, Read, Write};

use weavon_archive::media::{base64_decode, base64_encode};

/// The text opcode.
pub const TEXT: u8 = 0x1;
/// The binary opcode.
pub const BINARY: u8 = 0x2;
/// The close opcode.
pub const CLOSE: u8 = 0x8;
/// The ping opcode.
pub const PING: u8 = 0x9;
/// The pong opcode.
pub const PONG: u8 = 0xA;
/// The largest payload of one message, in bytes.
pub const MAX_PAYLOAD: usize = 1 << 20;
/// The largest payload of a control frame (RFC 6455 section 5.5).
const MAX_CONTROL: u64 = 125;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Returns the SHA-1 digest of `data` (FIPS 180-4).
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A82_7999),
                20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (slot, value) in h.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut out = [0; 20];
    for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Returns the `Sec-WebSocket-Accept` value for a `Sec-WebSocket-Key`.
pub fn accept_key(key: &str) -> String {
    base64_encode(&sha1(weavon_data::concat2(key.trim(), GUID).as_bytes()))
}

/// Returns the `Sec-WebSocket-Key` of a valid opening handshake
/// (RFC 6455 section 4.2.1), or `None`. `header` returns the value of a
/// header by its lowercase name.
pub fn handshake_key<'a>(header: impl Fn(&str) -> Option<&'a str>) -> Option<&'a str> {
    let has_token = |name: &str, token: &str| {
        header(name).is_some_and(|value| {
            value
                .split(',')
                .any(|item| item.trim().eq_ignore_ascii_case(token))
        })
    };
    let key = header("sec-websocket-key")?.trim();
    (has_token("upgrade", "websocket")
        && has_token("connection", "upgrade")
        && header("sec-websocket-version").map(str::trim) == Some("13")
        && key.len() == 24
        && base64_decode(key).is_some_and(|bytes| bytes.len() == 16))
    .then_some(key)
}

/// Returns the `101 Switching Protocols` response for a key.
pub fn handshake_response(key: &str) -> String {
    weavon_ast::join_text!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ",
        accept_key(key),
        "\r\n\r\n"
    )
}

/// Reads the messages of a client. A control frame can come between the
/// fragments of a message; the reader keeps the fragments read before it.
#[derive(Debug, Default)]
pub struct MessageReader {
    opcode: Option<u8>,
    payload: Vec<u8>,
}

impl MessageReader {
    /// Reads one message: the opcode and the payload. The reader joins
    /// continuation frames, checks the size limit and checks that a text
    /// message is UTF-8. The caller sets the read timeout of the stream.
    ///
    /// # Errors
    ///
    /// An unmasked frame, a reserved bit, a bad opcode, a control frame
    /// with fragments or more than 125 bytes, a payload over `max` bytes or
    /// text that is not UTF-8 gives [`io::ErrorKind::InvalidData`].
    pub fn read(&mut self, input: &mut dyn Read, max: usize) -> io::Result<(u8, Vec<u8>)> {
        loop {
            let mut head = [0; 2];
            input.read_exact(&mut head)?;
            let fin = head[0] & 0x80 != 0;
            let code = head[0] & 0x0F;
            if head[0] & 0x70 != 0 {
                return Err(bad("reserved WebSocket bit"));
            }
            if head[1] & 0x80 == 0 {
                return Err(bad("unmasked client frame"));
            }
            let mut length = u64::from(head[1] & 0x7F);
            if length == 126 {
                let mut bytes = [0; 2];
                input.read_exact(&mut bytes)?;
                length = u64::from(u16::from_be_bytes(bytes));
            } else if length == 127 {
                let mut bytes = [0; 8];
                input.read_exact(&mut bytes)?;
                length = u64::from_be_bytes(bytes);
            }
            let control = code & 0x08 != 0;
            if control && (!fin || length > MAX_CONTROL) {
                return Err(bad("bad WebSocket control frame"));
            }
            let mut mask = [0; 4];
            input.read_exact(&mut mask)?;
            let length = usize::try_from(length).unwrap_or(usize::MAX);
            let used = if control { 0 } else { self.payload.len() };
            if length > max.saturating_sub(used) {
                return Err(bad("WebSocket message too large"));
            }
            let mut data = vec![0; length];
            input.read_exact(&mut data)?;
            for (i, byte) in data.iter_mut().enumerate() {
                *byte ^= mask[i % 4];
            }
            match (code, self.opcode) {
                (CLOSE | PING | PONG, _) => return Ok((code, data)),
                (0, Some(_)) => self.payload.extend_from_slice(&data),
                (TEXT | BINARY, None) => {
                    self.opcode = Some(code);
                    self.payload = data;
                }
                _ => return Err(bad("bad WebSocket opcode")),
            }
            if fin {
                let opcode = self.opcode.take().unwrap_or(code);
                let payload = std::mem::take(&mut self.payload);
                if opcode == TEXT && std::str::from_utf8(&payload).is_err() {
                    return Err(bad("WebSocket text is not UTF-8"));
                }
                return Ok((opcode, payload));
            }
        }
    }
}

/// Reads one message with a new [`MessageReader`].
///
/// # Errors
///
/// See [`MessageReader::read`].
pub fn read_message(input: &mut dyn Read, max: usize) -> io::Result<(u8, Vec<u8>)> {
    MessageReader::default().read(input, max)
}

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Writes one unmasked frame with the FIN bit.
///
/// # Errors
///
/// A payload over [`MAX_PAYLOAD`] bytes gives
/// [`io::ErrorKind::InvalidInput`]; a write error of the stream.
pub fn write_frame(out: &mut dyn Write, opcode: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_PAYLOAD {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "payload too large",
        ));
    }
    let mut frame = vec![0x80 | opcode];
    match payload.len() {
        n @ 0..126 => frame.push(n as u8),
        n @ 126..65536 => {
            frame.push(126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            frame.push(127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(payload);
    out.write_all(&frame)?;
    out.flush()
}

/// Answers a control message. A ping gets a pong, a close gets a close.
/// Returns `false` after a close.
///
/// # Errors
///
/// A write error of the stream.
pub fn answer_control(out: &mut dyn Write, opcode: u8, payload: &[u8]) -> io::Result<bool> {
    match opcode {
        PING => write_frame(out, PONG, payload).map(|()| true),
        CLOSE => write_frame(out, CLOSE, payload.get(..2).unwrap_or_default()).map(|()| false),
        _ => Ok(true),
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn masked(opcode: u8, fin: bool, payload: &[u8]) -> Vec<u8> {
        let mask = [1, 2, 3, 4];
        let mut frame = vec![(u8::from(fin) << 7) | opcode, 0x80 | payload.len() as u8];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        frame
    }

    #[test]
    fn sha1_and_the_accept_key_match_the_standards() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(&[b'a'; 1000])),
            "291e9a6c66994949b57ba5e650361e98fc36b1ba"
        );
        // RFC 6455 section 1.3.
        assert_eq!(
            accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn reads_masked_fragments_and_refuses_unmasked_frames() {
        let mut input = masked(TEXT, false, b"Hel");
        input.extend(masked(PING, true, b"p"));
        input.extend(masked(0, true, b"lo"));
        let mut reader = MessageReader::default();
        let mut stream = &input[..];
        assert_eq!(reader.read(&mut stream, 64).unwrap(), (PING, b"p".to_vec()));
        // The fragments before the ping stay.
        assert_eq!(
            reader.read(&mut stream, 64).unwrap(),
            (TEXT, b"Hello".to_vec())
        );
        let mut rest = masked(TEXT, false, b"Hel");
        rest.extend(masked(0, true, b"lo"));
        assert_eq!(
            read_message(&mut &rest[..], 64).unwrap(),
            (TEXT, b"Hello".to_vec())
        );
        assert!(read_message(&mut &masked(TEXT, true, b"long")[..], 3).is_err());
        let unmasked = [0x81, 0x01, b'x'];
        assert_eq!(
            read_message(&mut &unmasked[..], 64).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn refuses_frames_that_break_rfc_6455() {
        let refused = |input: Vec<u8>| {
            read_message(&mut &input[..], 1024).unwrap_err().kind() == io::ErrorKind::InvalidData
        };
        let mut rsv = masked(TEXT, true, b"x");
        rsv[0] |= 0x40;
        assert!(refused(rsv));
        assert!(refused(masked(PING, false, b"p")));
        assert!(refused(masked(PING, true, &[0; 126])));
        assert!(refused(masked(TEXT, true, &[0xFF, 0xFE])));
        assert!(refused(masked(0, true, b"x")));
        assert!(refused(masked(0x3, true, b"x")));
        let mut twice = masked(TEXT, false, b"a");
        twice.extend(masked(TEXT, true, b"b"));
        assert!(refused(twice));
        assert_eq!(
            read_message(&mut &masked(BINARY, true, &[0xFF])[..], 8).unwrap(),
            (BINARY, vec![0xFF])
        );
    }

    #[test]
    fn checks_the_opening_handshake() {
        let valid = [
            ("upgrade", "websocket"),
            ("connection", "keep-alive, Upgrade"),
            ("sec-websocket-version", "13"),
            ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
        ];
        let check = |change: Option<(&'static str, &'static str)>| {
            let headers: Vec<(&str, &str)> = valid
                .iter()
                .map(|&(name, value)| match change {
                    Some((n, v)) if n == name => (name, v),
                    _ => (name, value),
                })
                .collect();
            handshake_key(|name| headers.iter().find(|(n, _)| *n == name).map(|(_, v)| *v))
        };
        assert_eq!(check(None), Some("dGhlIHNhbXBsZSBub25jZQ=="));
        assert_eq!(check(Some(("connection", "keep-alive"))), None);
        assert_eq!(check(Some(("upgrade", "h2c"))), None);
        assert_eq!(check(Some(("sec-websocket-version", "8"))), None);
        assert_eq!(check(Some(("sec-websocket-key", "c2hvcnQ="))), None);
        assert_eq!(
            check(Some(("sec-websocket-key", "!!!!!!!!!!!!!!!!!!!!!!=="))),
            None
        );
    }

    #[test]
    fn writes_frames_with_each_length_form() {
        for (size, head) in [(5usize, 2usize), (300, 4), (70_000, 10)] {
            let mut out = Vec::new();
            write_frame(&mut out, BINARY, &vec![7; size]).unwrap();
            assert_eq!(out[0], 0x82);
            assert_eq!(out.len(), size + head);
        }
        let mut out = Vec::new();
        assert!(answer_control(&mut out, PING, b"z").unwrap());
        assert!(!answer_control(&mut out, CLOSE, &[3, 232]).unwrap());
        assert_eq!(out, [0x8A, 1, b'z', 0x88, 2, 3, 232]);
        assert!(write_frame(&mut Vec::new(), TEXT, &vec![0; MAX_PAYLOAD + 1]).is_err());
    }
}
