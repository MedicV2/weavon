use std::borrow::Cow;
use std::fmt;

use crate::diagnostics::Diagnostic;
use crate::sniff::is_binary_input;

/// An encoding that [`decode_text`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextEncoding {
    /// UTF-8, with or without a byte order mark.
    Utf8,
    /// UTF-16, little-endian.
    Utf16Le,
    /// UTF-16, big-endian.
    Utf16Be,
    /// UTF-32, little-endian.
    Utf32Le,
    /// UTF-32, big-endian.
    Utf32Be,
    /// Windows-1252, the fallback for bytes that are not UTF-8.
    Windows1252,
}

impl TextEncoding {
    /// Returns the name of the encoding, for example `UTF-16LE`.
    pub const fn name(self) -> &'static str {
        match self {
            TextEncoding::Utf8 => "UTF-8",
            TextEncoding::Utf16Le => "UTF-16LE",
            TextEncoding::Utf16Be => "UTF-16BE",
            TextEncoding::Utf32Le => "UTF-32LE",
            TextEncoding::Utf32Be => "UTF-32BE",
            TextEncoding::Windows1252 => "Windows-1252",
        }
    }
}

impl fmt::Display for TextEncoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

const BYTE_ORDER_MARKS: [(&[u8], TextEncoding); 5] = [
    (b"\xFF\xFE\x00\x00", TextEncoding::Utf32Le),
    (b"\x00\x00\xFE\xFF", TextEncoding::Utf32Be),
    (b"\xEF\xBB\xBF", TextEncoding::Utf8),
    (b"\xFF\xFE", TextEncoding::Utf16Le),
    (b"\xFE\xFF", TextEncoding::Utf16Be),
];

/// From the `windows-1252` index of the WHATWG Encoding Standard.
const WINDOWS_1252_80_9F: [char; 32] = [
    '\u{20AC}', '\u{81}', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8D}', '\u{17D}', '\u{8F}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', '\u{9D}', '\u{17E}', '\u{178}',
];

const UTF16_SAMPLE_BYTES: usize = 512;

/// Text that [`decode_text`] decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecodedText {
    /// The text, without the byte order mark.
    pub text: String,
    /// The encoding of the bytes.
    pub encoding: TextEncoding,
}

impl DecodedText {
    /// Returns the warning `W_NOT_UTF8_ENCODED` when the bytes were not
    /// UTF-8 and [`decode_text`] read them as Windows-1252. `source` names
    /// the input in the message.
    pub fn warning(&self, source: &str) -> Option<Diagnostic> {
        (self.encoding == TextEncoding::Windows1252).then(|| {
            Diagnostic::warning(
                "W_NOT_UTF8_ENCODED",
                weavon_ast::join_text!(
                    source,
                    " is not valid UTF-8, so Weavon read it as Windows-1252."
                ),
            )
        })
    }
}

/// The error of [`decode_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeTextError {
    /// The bytes are binary data. Examples are bytes that are not UTF-8 and
    /// have a zero byte or the header of a binary file, and UTF-16 without a
    /// byte order mark that has control codes.
    Binary,
    /// The text ends inside a character. Examples are an odd number of
    /// UTF-16 bytes, a number of UTF-32 bytes that is not a multiple of 4,
    /// and a cut UTF-8 sequence.
    Truncated {
        /// The encoding of the byte order mark.
        encoding: TextEncoding,
        /// The offset of the first byte of the cut character in the input.
        offset: usize,
    },
    /// The text has a value that is not a Unicode scalar value. The value is
    /// an invalid UTF-8 byte, an unpaired UTF-16 surrogate, or a UTF-32
    /// surrogate or value above `10FFFF`.
    Invalid {
        /// The encoding of the byte order mark.
        encoding: TextEncoding,
        /// The offset of the first byte of the value in the input.
        offset: usize,
        /// The byte, the UTF-16 code unit, or the UTF-32 value.
        value: u32,
    },
}

impl fmt::Display for DecodeTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            DecodeTextError::Binary => f.write_str("binary data, not text"),
            DecodeTextError::Truncated { encoding, offset } => write!(
                f,
                "the {encoding} text ends inside a character at byte offset {offset}"
            ),
            DecodeTextError::Invalid {
                encoding: TextEncoding::Utf8,
                offset,
                value,
            } => write!(
                f,
                "the UTF-8 text has the invalid byte {value:02X} at byte offset {offset}"
            ),
            DecodeTextError::Invalid {
                encoding: encoding @ (TextEncoding::Utf16Le | TextEncoding::Utf16Be),
                offset,
                value,
            } => write!(
                f,
                "the {encoding} text has the unpaired surrogate {value:04X} at byte offset {offset}"
            ),
            DecodeTextError::Invalid {
                encoding,
                offset,
                value,
            } => write!(
                f,
                "the {encoding} text has the invalid code point {value:04X} at byte offset {offset}"
            ),
        }
    }
}

impl std::error::Error for DecodeTextError {}

/// Decodes the bytes of a text input of native mode.
///
/// The steps, in order:
///
/// 1. A byte order mark selects UTF-32LE (`FF FE 00 00`), UTF-32BE
///    (`00 00 FE FF`), UTF-8 (`EF BB BF`), UTF-16LE (`FF FE`) or UTF-16BE
///    (`FE FF`). The mark is not part of the text. Bytes that break the
///    encoding of the mark give an error.
/// 2. Bytes without a mark are UTF-16 when all of these conditions are true.
///    The number of bytes is even and 4 or more. The bytes do not start with
///    the header of a binary file. More than half of the code units at
///    the start have a zero byte on the same side, and no code unit there is
///    two zero bytes. Code units with a zero byte on the other side and an
///    ASCII text byte are fewer than a tenth of that number. All bytes decode
///    to UTF-16. For example, `H\0i\0` is `Hi` in UTF-16LE. When that text
///    has a control code other than tab, line feed, form feed and carriage
///    return, the bytes give [`DecodeTextError::Binary`].
/// 3. Other bytes are UTF-8 when they are valid UTF-8.
/// 4. Bytes that are not UTF-8 give [`DecodeTextError::Binary`] when they
///    have a zero byte or start with the header of a binary file, for example
///    PNG, JPEG, gzip, ELF or a ZIP archive.
/// 5. All other bytes are Windows-1252.
///
/// # Errors
///
/// [`DecodeTextError::Binary`] for binary data, and
/// [`DecodeTextError::Truncated`] or [`DecodeTextError::Invalid`] for
/// bytes that break the encoding of their byte order mark.
pub fn decode_text(bytes: Vec<u8>) -> Result<DecodedText, DecodeTextError> {
    if let Some(&(mark, encoding)) = BYTE_ORDER_MARKS
        .iter()
        .filter(|(mark, _)| bytes.starts_with(mark))
        .max_by_key(|(mark, _)| mark.len())
    {
        let text = decode_as(encoding, bytes, mark.len())?;
        return Ok(DecodedText { text, encoding });
    }
    if let Some(decoded) = utf16_without_mark(&bytes) {
        return decoded;
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(DecodedText {
            text,
            encoding: TextEncoding::Utf8,
        }),
        Err(error) if error.as_bytes().contains(&0) || has_binary_header(error.as_bytes()) => {
            Err(DecodeTextError::Binary)
        }
        Err(error) => Ok(DecodedText {
            text: windows_1252(error.as_bytes()),
            encoding: TextEncoding::Windows1252,
        }),
    }
}

pub(crate) fn decode_whole_chars(bytes: &[u8], len: usize) -> Cow<'_, str> {
    let prefix = bytes.get(..len).unwrap_or(bytes);
    let cut = prefix.len() < bytes.len();
    let utf16 = utf16_pattern(prefix).is_some();
    if !utf16 {
        let utf8 = match std::str::from_utf8(prefix) {
            Ok(text) => Some(text),
            Err(error) if cut && error.error_len().is_none() => {
                std::str::from_utf8(prefix.get(..error.valid_up_to()).unwrap_or_default()).ok()
            }
            Err(_) => None,
        };
        if let Some(text) = utf8 {
            return Cow::Borrowed(text.strip_prefix('\u{FEFF}').unwrap_or(text));
        }
    }
    let decode = |end: usize| decode_text(prefix.get(..end).unwrap_or_default().to_vec());
    let decoded = match decode(prefix.len()) {
        Err(
            DecodeTextError::Truncated { offset, .. } | DecodeTextError::Invalid { offset, .. },
        ) => decode(offset),
        Err(DecodeTextError::Binary) if cut && utf16 => decode(prefix.len() - size_of::<u16>()),
        decoded => decoded,
    };
    decoded.map_or_else(
        |_| String::from_utf8_lossy(prefix),
        |decoded| Cow::Owned(decoded.text),
    )
}

const BINARY_HEADERS: [&[u8]; 13] = [
    b"\x89PNG\r\n\x1A\n",
    b"\xFF\xD8\xFF",
    b"GIF87a",
    b"GIF89a",
    b"\x7FELF",
    b"\xFE\xED\xFA\xCE",
    b"\xFE\xED\xFA\xCF",
    b"\xCE\xFA\xED\xFE",
    b"\xCF\xFA\xED\xFE",
    b"\xCA\xFE\xBA\xBE",
    b"\x1F\x8B",
    b"\x28\xB5\x2F\xFD",
    b"PK\x05\x06",
];

fn has_binary_header(bytes: &[u8]) -> bool {
    is_binary_input(bytes)
        || BINARY_HEADERS
            .iter()
            .any(|header| bytes.starts_with(header))
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
        || (bytes.starts_with(b"BZh") && bytes.get(4..10) == Some(b"1AY&SY"))
}

fn decode_as(
    encoding: TextEncoding,
    bytes: Vec<u8>,
    mark: usize,
) -> Result<String, DecodeTextError> {
    let body = bytes.get(mark..).unwrap_or_default();
    match encoding {
        TextEncoding::Utf8 => match String::from_utf8(bytes) {
            Ok(mut text) => {
                text.drain(..mark);
                Ok(text)
            }
            Err(error) => {
                let offset = error.utf8_error().valid_up_to();
                Err(match error.utf8_error().error_len() {
                    None => DecodeTextError::Truncated { encoding, offset },
                    Some(_) => DecodeTextError::Invalid {
                        encoding,
                        offset,
                        value: error.as_bytes().get(offset).copied().map_or(0, u32::from),
                    },
                })
            }
        },
        TextEncoding::Utf16Le => utf16(body, mark, encoding, u16::from_le_bytes),
        TextEncoding::Utf16Be => utf16(body, mark, encoding, u16::from_be_bytes),
        TextEncoding::Utf32Le => utf32(body, mark, encoding, u32::from_le_bytes),
        TextEncoding::Utf32Be => utf32(body, mark, encoding, u32::from_be_bytes),
        TextEncoding::Windows1252 => Ok(windows_1252(body)),
    }
}

fn utf16(
    body: &[u8],
    body_offset: usize,
    encoding: TextEncoding,
    unit: fn([u8; 2]) -> u16,
) -> Result<String, DecodeTextError> {
    let (pairs, rest) = body.as_chunks::<2>();
    let mut text = String::with_capacity(pairs.len());
    let mut units = 0;
    for decoded in char::decode_utf16(pairs.iter().map(|&pair| unit(pair))) {
        let c = decoded.map_err(|error| {
            let offset = body_offset + 2 * units;
            let value = error.unpaired_surrogate();
            if units + 1 == pairs.len() && !rest.is_empty() && (0xD800..0xDC00).contains(&value) {
                DecodeTextError::Truncated { encoding, offset }
            } else {
                DecodeTextError::Invalid {
                    encoding,
                    offset,
                    value: u32::from(value),
                }
            }
        })?;
        text.push(c);
        units += c.len_utf16();
    }
    if !rest.is_empty() {
        return Err(DecodeTextError::Truncated {
            encoding,
            offset: body_offset + 2 * pairs.len(),
        });
    }
    Ok(text)
}

fn utf32(
    body: &[u8],
    body_offset: usize,
    encoding: TextEncoding,
    unit: fn([u8; 4]) -> u32,
) -> Result<String, DecodeTextError> {
    let (quads, rest) = body.as_chunks::<4>();
    let mut text = String::with_capacity(quads.len());
    for (index, &quad) in quads.iter().enumerate() {
        let value = unit(quad);
        let c = char::from_u32(value).ok_or(DecodeTextError::Invalid {
            encoding,
            offset: body_offset + 4 * index,
            value,
        })?;
        text.push(c);
    }
    if !rest.is_empty() {
        return Err(DecodeTextError::Truncated {
            encoding,
            offset: body_offset + 4 * quads.len(),
        });
    }
    Ok(text)
}

fn utf16_without_mark(bytes: &[u8]) -> Option<Result<DecodedText, DecodeTextError>> {
    let (encoding, unit) = utf16_pattern(bytes)?;
    let text = utf16(bytes, 0, encoding, unit).ok()?;
    if text
        .chars()
        .any(|c| c.is_control() && !u8::try_from(c).is_ok_and(is_text))
    {
        return Some(Err(DecodeTextError::Binary));
    }
    Some(Ok(DecodedText { text, encoding }))
}

type Utf16Unit = fn([u8; 2]) -> u16;

fn utf16_pattern(bytes: &[u8]) -> Option<(TextEncoding, Utf16Unit)> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) || has_binary_header(bytes) {
        return None;
    }
    let sample = bytes.get(..bytes.len().min(UTF16_SAMPLE_BYTES))?;
    let (units, _) = sample.as_chunks::<2>();
    let (mut little, mut big, mut little_text, mut big_text) = (0usize, 0usize, 0usize, 0usize);
    for &pair in units {
        match pair {
            [0, 0] => return None,
            [byte, 0] => {
                little += 1;
                little_text += usize::from(is_text(byte));
            }
            [0, byte] => {
                big += 1;
                big_text += usize::from(is_text(byte));
            }
            _ => {}
        }
    }
    let (encoding, unit): (_, Utf16Unit) = if 2 * little > units.len() && 10 * big_text < little {
        (TextEncoding::Utf16Le, u16::from_le_bytes)
    } else if 2 * big > units.len() && 10 * little_text < big {
        (TextEncoding::Utf16Be, u16::from_be_bytes)
    } else {
        return None;
    };
    Some((encoding, unit))
}

fn is_text(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | 0x0C | b'\r' | b' '..=b'~')
}

fn windows_1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&byte| match byte {
            0x80..=0x9F => WINDOWS_1252_80_9F[usize::from(byte - 0x80)],
            _ => char::from(byte),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16_bytes(mark: &[u8], text: &str, unit: fn(u16) -> [u8; 2]) -> Vec<u8> {
        let mut bytes = mark.to_vec();
        for code_unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit(code_unit));
        }
        bytes
    }

    fn utf32_bytes(mark: &[u8], text: &str, unit: fn(u32) -> [u8; 4]) -> Vec<u8> {
        let mut bytes = mark.to_vec();
        for c in text.chars() {
            bytes.extend_from_slice(&unit(u32::from(c)));
        }
        bytes
    }

    fn decoded(bytes: Vec<u8>) -> (String, TextEncoding) {
        let decoded = decode_text(bytes).unwrap();
        (decoded.text, decoded.encoding)
    }

    const TEXT: &str = "Caf\u{e9} \u{20ac}5 \u{1f600} \u{20000}\n";

    #[test]
    fn utf8_keeps_its_text_and_loses_its_byte_order_mark() {
        assert_eq!(
            decoded(TEXT.as_bytes().to_vec()),
            (TEXT.to_owned(), TextEncoding::Utf8)
        );
        let mut marked = b"\xEF\xBB\xBF".to_vec();
        marked.extend_from_slice(TEXT.as_bytes());
        assert_eq!(decoded(marked), (TEXT.to_owned(), TextEncoding::Utf8));
        assert_eq!(decoded(Vec::new()), (String::new(), TextEncoding::Utf8));
    }

    #[test]
    fn a_byte_order_mark_selects_utf16_and_utf32() {
        let cases = [
            (
                utf16_bytes(b"\xFF\xFE", TEXT, u16::to_le_bytes),
                TextEncoding::Utf16Le,
            ),
            (
                utf16_bytes(b"\xFE\xFF", TEXT, u16::to_be_bytes),
                TextEncoding::Utf16Be,
            ),
            (
                utf32_bytes(b"\xFF\xFE\x00\x00", TEXT, u32::to_le_bytes),
                TextEncoding::Utf32Le,
            ),
            (
                utf32_bytes(b"\x00\x00\xFE\xFF", TEXT, u32::to_be_bytes),
                TextEncoding::Utf32Be,
            ),
        ];
        for (bytes, encoding) in cases {
            assert_eq!(decoded(bytes), (TEXT.to_owned(), encoding), "{encoding}");
        }
    }

    #[test]
    fn the_utf32le_mark_wins_over_the_utf16le_mark() {
        assert_eq!(
            decoded(b"\xFF\xFE\x00\x00h\x00\x00\x00".to_vec()),
            ("h".to_owned(), TextEncoding::Utf32Le)
        );
        assert_eq!(
            decoded(b"\xFF\xFEh\x00".to_vec()),
            ("h".to_owned(), TextEncoding::Utf16Le)
        );
    }

    #[test]
    fn bytes_that_break_the_encoding_of_the_mark_are_errors() {
        let cases: [(&[u8], DecodeTextError); 10] = [
            (
                b"\xFF\xFEh\x00i",
                DecodeTextError::Truncated {
                    encoding: TextEncoding::Utf16Le,
                    offset: 4,
                },
            ),
            (
                b"\xFF\xFEh\x00\x00\xD8i\x00",
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf16Le,
                    offset: 4,
                    value: 0xD800,
                },
            ),
            (
                b"\xFE\xFF\x00h\xDC\x00",
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf16Be,
                    offset: 4,
                    value: 0xDC00,
                },
            ),
            (
                b"\xFE\xFF\xD8\x3D",
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf16Be,
                    offset: 2,
                    value: 0xD83D,
                },
            ),
            (
                b"\xFE\xFF\xD8\x3D\xDE",
                DecodeTextError::Truncated {
                    encoding: TextEncoding::Utf16Be,
                    offset: 2,
                },
            ),
            (
                b"\xFF\xFE\x00\x00h\x00\x00",
                DecodeTextError::Truncated {
                    encoding: TextEncoding::Utf32Le,
                    offset: 4,
                },
            ),
            (
                b"\xFF\xFE\x00\x00h\x00\x00\x00\x00\x00\x11\x00",
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf32Le,
                    offset: 8,
                    value: 0x11_0000,
                },
            ),
            (
                b"\x00\x00\xFE\xFF\x00\x00\xD8\x00",
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf32Be,
                    offset: 4,
                    value: 0xD800,
                },
            ),
            (
                b"\xEF\xBB\xBFcaf\xE9 x",
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf8,
                    offset: 6,
                    value: 0xE9,
                },
            ),
            (
                b"\xEF\xBB\xBFa\xE2\x82",
                DecodeTextError::Truncated {
                    encoding: TextEncoding::Utf8,
                    offset: 4,
                },
            ),
        ];
        for (bytes, error) in cases {
            assert_eq!(decode_text(bytes.to_vec()), Err(error), "{bytes:?}");
        }
    }

    #[test]
    fn errors_name_the_encoding_the_value_and_the_offset() {
        let messages = [
            (
                DecodeTextError::Truncated {
                    encoding: TextEncoding::Utf16Le,
                    offset: 7,
                },
                "the UTF-16LE text ends inside a character at byte offset 7",
            ),
            (
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf8,
                    offset: 3,
                    value: 0xE9,
                },
                "the UTF-8 text has the invalid byte E9 at byte offset 3",
            ),
            (
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf16Be,
                    offset: 6,
                    value: 0xD800,
                },
                "the UTF-16BE text has the unpaired surrogate D800 at byte offset 6",
            ),
            (
                DecodeTextError::Invalid {
                    encoding: TextEncoding::Utf32Be,
                    offset: 4,
                    value: 0x11_0000,
                },
                "the UTF-32BE text has the invalid code point 110000 at byte offset 4",
            ),
            (DecodeTextError::Binary, "binary data, not text"),
        ];
        for (error, message) in messages {
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn utf16_without_a_mark_needs_a_clear_pattern() {
        let text = "Hello, Wörld \u{1f600}\n";
        assert_eq!(
            decoded(utf16_bytes(b"", text, u16::to_le_bytes)),
            (text.to_owned(), TextEncoding::Utf16Le)
        );
        assert_eq!(
            decoded(utf16_bytes(b"", text, u16::to_be_bytes)),
            (text.to_owned(), TextEncoding::Utf16Be)
        );
        for utf8 in [
            "a\0bc",
            "a\0\0b",
            "ab\0\0cd\0\0",
            "h\0i\0\0\0",
            "x\0y",
            "",
            "a\0b\0\0c",
        ] {
            assert_eq!(
                decoded(utf8.as_bytes().to_vec()),
                (utf8.to_owned(), TextEncoding::Utf8),
                "{utf8:?}"
            );
        }
        assert_eq!(
            decoded(b"PK\x03\x04a\0b\0c\0d\0".to_vec()).1,
            TextEncoding::Utf8
        );
        assert_eq!(
            decoded(utf16_bytes(b"", "Hi \u{1f600}\n", u16::to_le_bytes)),
            ("Hi \u{1f600}\n".to_owned(), TextEncoding::Utf16Le)
        );
        assert_eq!(
            decode_text(b"a\0b\0\x00\xD8c\0".to_vec()),
            Err(DecodeTextError::Binary)
        );
    }

    #[test]
    fn utf16_without_a_mark_that_has_control_codes_is_binary() {
        for bytes in [
            b"\x01\x00\x02\x00\x03\x00\x04\x00".as_slice(),
            b"\x00\x01\x00\x02\x00\x03\x00\x04",
            b"a\x00b\x00\x1B\x00c\x00",
            b"a\x00b\x00\x85\x00c\x00",
            b"\x00a\x00b\x00\x80\x00c",
        ] {
            assert_eq!(
                decode_text(bytes.to_vec()),
                Err(DecodeTextError::Binary),
                "{bytes:?}"
            );
        }
    }

    #[test]
    fn utf16_without_a_mark_after_a_binary_header_is_binary() {
        let text = utf16_bytes(b"", "Hello, world\n", u16::to_le_bytes);
        assert_eq!(
            decoded(text.clone()),
            ("Hello, world\n".to_owned(), TextEncoding::Utf16Le)
        );
        for header in [
            b"\x89PNG\r\n\x1A\n".as_slice(),
            b"\x1F\x8B",
            b"\x28\xB5\x2F\xFD",
        ] {
            assert_eq!(
                decode_text([header, &text].concat()),
                Err(DecodeTextError::Binary),
                "{header:?}"
            );
        }
    }

    #[test]
    fn bytes_that_are_not_utf8_are_windows_1252() {
        let expected = [
            (0x80, '\u{20AC}'),
            (0x81, '\u{81}'),
            (0x82, '\u{201A}'),
            (0x83, '\u{192}'),
            (0x84, '\u{201E}'),
            (0x85, '\u{2026}'),
            (0x86, '\u{2020}'),
            (0x87, '\u{2021}'),
            (0x88, '\u{2C6}'),
            (0x89, '\u{2030}'),
            (0x8A, '\u{160}'),
            (0x8B, '\u{2039}'),
            (0x8C, '\u{152}'),
            (0x8D, '\u{8D}'),
            (0x8E, '\u{17D}'),
            (0x8F, '\u{8F}'),
            (0x90, '\u{90}'),
            (0x91, '\u{2018}'),
            (0x92, '\u{2019}'),
            (0x93, '\u{201C}'),
            (0x94, '\u{201D}'),
            (0x95, '\u{2022}'),
            (0x96, '\u{2013}'),
            (0x97, '\u{2014}'),
            (0x98, '\u{2DC}'),
            (0x99, '\u{2122}'),
            (0x9A, '\u{161}'),
            (0x9B, '\u{203A}'),
            (0x9C, '\u{153}'),
            (0x9D, '\u{9D}'),
            (0x9E, '\u{17E}'),
            (0x9F, '\u{178}'),
        ];
        for (byte, c) in expected {
            assert_eq!(
                decoded(vec![b'a', byte]),
                (format!("a{c}"), TextEncoding::Windows1252),
                "{byte:02X}"
            );
        }
        let latin1: Vec<u8> = (0xA0..=0xFF).collect();
        let (text, encoding) = decoded(latin1.clone());
        assert_eq!(encoding, TextEncoding::Windows1252);
        assert!(
            text.chars()
                .map(u32::from)
                .eq(latin1.into_iter().map(u32::from))
        );
        assert_eq!(
            decoded(b"\x93caf\xE9\x94 \x85 \x80".to_vec()).0,
            "\u{201C}caf\u{e9}\u{201D} \u{2026} \u{20AC}"
        );
    }

    #[test]
    fn binary_headers_that_are_not_utf8_are_errors() {
        for bytes in [
            b"PK\x03\x04\x14\x00\xff".as_slice(),
            b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n",
            b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1",
        ] {
            assert_eq!(decode_text(bytes.to_vec()), Err(DecodeTextError::Binary));
        }
        assert_eq!(decoded(b"PK\x03\x04hello".to_vec()).1, TextEncoding::Utf8);
    }

    #[test]
    fn bytes_that_are_not_utf8_with_a_zero_byte_or_a_file_header_are_binary() {
        let headers: [(&str, &[u8]); 16] = [
            ("PNG", b"\x89PNG\r\n\x1a\n"),
            ("JPEG", b"\xFF\xD8\xFF\xE0"),
            ("GIF87a", b"GIF87a"),
            ("GIF89a", b"GIF89a"),
            ("WebP", b"RIFF\x24\x08\x01\x01WEBPVP8 "),
            ("ELF", b"\x7FELF\x02\x01\x01"),
            ("Mach-O 32-bit", b"\xFE\xED\xFA\xCE"),
            ("Mach-O 64-bit", b"\xCF\xFA\xED\xFE"),
            ("universal Mach-O", b"\xCA\xFE\xBA\xBE"),
            ("gzip", b"\x1F\x8B\x08\x08"),
            ("bzip2", b"BZh91AY&SY"),
            ("xz", b"\xFD7zXZ\x00"),
            ("zstd", b"\x28\xB5\x2F\xFD"),
            ("SQLite", b"SQLite format 3\x00"),
            ("WebAssembly", b"\x00asm\x01\x00\x00\x00"),
            ("empty ZIP", b"PK\x05\x06"),
        ];
        for (name, header) in headers {
            let mut bytes = header.to_vec();
            bytes.extend_from_slice(b"\x93caf\xE9\x94");
            assert_eq!(decode_text(bytes), Err(DecodeTextError::Binary), "{name}");
        }
        assert_eq!(
            decode_text(b"caf\xE9\x00".to_vec()),
            Err(DecodeTextError::Binary)
        );
        assert_eq!(
            decoded(b"GIF89a is a format.".to_vec()),
            ("GIF89a is a format.".to_owned(), TextEncoding::Utf8)
        );
    }

    #[test]
    fn only_the_windows_1252_fallback_warns() {
        let fallback = decode_text(b"caf\xE9".to_vec()).unwrap();
        let warning = fallback.warning("a.md").unwrap();
        assert_eq!(warning.code, "W_NOT_UTF8_ENCODED");
        assert_eq!(
            warning.message,
            "a.md is not valid UTF-8, so Weavon read it as Windows-1252."
        );
        for bytes in [b"caf\xC3\xA9".to_vec(), b"\xFF\xFEh\x00".to_vec()] {
            assert_eq!(decode_text(bytes).unwrap().warning("a.md"), None);
        }
    }
}
