//! Hot compact HTML tag lexer for `weavon-tagsoup`.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![forbid(unsafe_code)]

mod compact;
mod lexer;
mod span;

pub use compact::{CompactAttr, CompactKind, CompactToken, CompactTokenView, CompactTokens};
pub use lexer::{is_haskell_alpha, tokenize_compact};
use span::{ARENA_BIT, encode_span, to_byte_span};
pub use span::{AttrRange, TextSpan};
#[cfg(test)]
use span::{MAX_COMPACT_OFFSET, WIDE_SPAN_LEN};

/// The kind of tag that the state machine reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TagType {
    /// `<name`
    Normal,
    /// `<?name`
    Xml,
    /// `<!name`
    Decl,
    /// `<script`
    Script,
}

/// A state inside a tag.
#[derive(Clone, Copy)]
enum TagState {
    Name,
    XmlClose,
    BeforeAttName,
    AttName,
    AfterAttName,
    BeforeAttValue,
    AttValueQuoted(char),
    AttValueUnquoted,
    AfterAttValueQuoted,
    SelfClosing,
}

/// A zero-copy-first text accumulator that appends directly into the lexer's
/// arena whenever non-contiguous slices or decoded entities are pushed.
enum TextBuf {
    Empty,
    Slice(usize, usize),
    /// Contiguous range `[start..arena.len()]` at the tail of `arena`.
    Arena(usize),
}

impl TextBuf {
    #[inline]
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    #[inline]
    fn push_range(&mut self, input: &str, arena: &mut String, range: std::ops::Range<usize>) {
        if range.is_empty() {
            return;
        }
        match self {
            Self::Empty => *self = Self::Slice(range.start, range.end),
            Self::Slice(_, end) if *end == range.start => *end = range.end,
            Self::Slice(start, end) => {
                let first = input.get(*start..*end).unwrap_or("");
                let next = input.get(range).unwrap_or("");
                let arena_start = arena.len();
                arena.reserve(first.len() + next.len());
                arena.push_str(first);
                arena.push_str(next);
                *self = Self::Arena(arena_start);
            }
            Self::Arena(_) => {
                if let Some(next) = input.get(range) {
                    arena.push_str(next);
                }
            }
        }
    }

    #[inline]
    fn push_str(&mut self, input: &str, arena: &mut String, text: &str) {
        if text.is_empty() {
            return;
        }
        match self {
            Self::Empty => {
                let arena_start = arena.len();
                arena.push_str(text);
                *self = Self::Arena(arena_start);
            }
            Self::Slice(start, end) => {
                let first = input.get(*start..*end).unwrap_or("");
                let arena_start = arena.len();
                arena.reserve(first.len() + text.len());
                arena.push_str(first);
                arena.push_str(text);
                *self = Self::Arena(arena_start);
            }
            Self::Arena(_) => arena.push_str(text),
        }
    }

    #[inline]
    fn push_char(&mut self, input: &str, arena: &mut String, c: char) {
        match self {
            Self::Empty => {
                let arena_start = arena.len();
                arena.push(c);
                *self = Self::Arena(arena_start);
            }
            Self::Slice(start, end) => {
                let first = input.get(*start..*end).unwrap_or("");
                let arena_start = arena.len();
                arena.reserve(first.len() + c.len_utf8());
                arena.push_str(first);
                arena.push(c);
                *self = Self::Arena(arena_start);
            }
            Self::Arena(_) => arena.push(c),
        }
    }

    #[inline]
    fn push_char_ref(&mut self, input: &str, arena: &mut String, char_ref: CharRef) {
        match char_ref {
            CharRef::Verbatim(start, end) => self.push_range(input, arena, start..end),
            CharRef::Static(text) => self.push_str(input, arena, text),
            CharRef::Char(c) => self.push_char(input, arena, c),
        }
    }

    #[inline]
    fn take_span(&mut self, arena: &str, wide_spans: &mut Vec<(usize, usize)>) -> TextSpan {
        match std::mem::replace(self, Self::Empty) {
            Self::Empty => TextSpan::EMPTY,
            Self::Slice(start, end) => encode_span(start, end - start, false, wide_spans),
            Self::Arena(start) => {
                let len = arena.len() - start;
                if len == 0 {
                    return TextSpan::EMPTY;
                }
                encode_span(start, len, true, wide_spans)
            }
        }
    }
}

/// Decoded result of a character reference, avoiding heap allocations on lookup.
enum CharRef {
    Verbatim(usize, usize),
    Static(&'static str),
    Char(char),
}

/// How a tag ends.
enum TagEnd {
    /// `>`
    Plain,
    /// `/>`
    SelfClose,
    /// The input ended inside the tag.
    Eof,
}

/// ASCII byte classification flags for fast table-driven scanning.
const FLAG_WHITE: u8 = 1 << 0;
/// Byte allowed in fast-path canonical attribute keys (`a..=z`, `0..=9`, `-`, `_`).
const FLAG_ATTR_KEY_FAST: u8 = 1 << 1;
const FLAG_NAME_END: u8 = 1 << 2;
const FLAG_ATT_NAME_END: u8 = 1 << 3;
const FLAG_UNQUOTED_END: u8 = 1 << 4;
const FLAG_XML_Q: u8 = 1 << 5;
const FLAG_ENTITY_CHAR: u8 = 1 << 6;
/// Byte that may require HTML canonicalization (`A..=Z`, `:`, or non-ASCII).
const FLAG_NON_CANONICAL: u8 = 1 << 7;

const SWAR_ONES: u64 = u64::from_ne_bytes([0x01; 8]);
#[cfg(test)]
#[cfg(test)]
const SWAR_LOWS: u64 = u64::from_ne_bytes([0x7f; 8]);
const SWAR_HIGHS: u64 = u64::from_ne_bytes([0x80; 8]);

#[inline(always)]
fn swar_eq(word: u64, byte: u8) -> u64 {
    let x = word ^ (SWAR_ONES * u64::from(byte));
    x.wrapping_sub(SWAR_ONES) & !x & SWAR_HIGHS
}

/// Sets bit 7 of every byte lane in `word` that equals `byte`, with zero
/// cross-lane borrow so `count_ones()` is always exact (even on `<=======`).
#[cfg(test)]
#[cfg(test)]
#[inline(always)]
fn swar_eq_exact(word: u64, byte: u8) -> u64 {
    let x = word ^ (SWAR_ONES * u64::from(byte));
    !((x & SWAR_LOWS).wrapping_add(SWAR_LOWS) | x) & SWAR_HIGHS
}

/// Counts occurrences of `<` and `=` in `bytes` using 8-byte SWAR chunks.
#[cfg(test)]
#[cfg(test)]
#[inline]
fn count_lt_and_eq(bytes: &[u8]) -> (usize, usize) {
    let mut tags = 0usize;
    let mut eqs = 0usize;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let w = u64::from_ne_bytes(*chunk);
        tags += swar_eq_exact(w, b'<').count_ones() as usize;
        eqs += swar_eq_exact(w, b'=').count_ones() as usize;
    }
    for &b in remainder {
        if b == b'<' {
            tags += 1;
        } else if b == b'=' {
            eqs += 1;
        }
    }
    (tags, eqs)
}

/// Returns the first index at or after `from` where `bytes[i] == needle`, or `bytes.len()`.
#[inline]
fn find_byte(bytes: &[u8], from: usize, needle: u8) -> usize {
    let Some(rest) = bytes.get(from..) else {
        return bytes.len();
    };
    let (chunks, remainder) = rest.as_chunks::<8>();
    let mut offset = from;
    for chunk in chunks {
        let mask = swar_eq(u64::from_ne_bytes(*chunk), needle);
        if mask != 0 {
            #[cfg(target_endian = "little")]
            {
                return offset + ((mask.trailing_zeros() as usize) >> 3);
            }
            #[cfg(not(target_endian = "little"))]
            if let Some(index) = chunk.iter().position(|&b| b == needle) {
                return offset + index;
            }
        }
        offset += 8;
    }
    for (i, &b) in remainder.iter().enumerate() {
        if b == needle {
            return offset + i;
        }
    }
    bytes.len()
}

/// Returns the first index at or after `from` where `bytes[i]` is `n1` or `n2`, or `bytes.len()`.
#[inline]
fn find_two_bytes(bytes: &[u8], from: usize, n1: u8, n2: u8) -> usize {
    let Some(rest) = bytes.get(from..) else {
        return bytes.len();
    };
    let (chunks, remainder) = rest.as_chunks::<8>();
    let mut offset = from;
    for chunk in chunks {
        let w = u64::from_ne_bytes(*chunk);
        let mask = swar_eq(w, n1) | swar_eq(w, n2);
        if mask != 0 {
            #[cfg(target_endian = "little")]
            {
                return offset + ((mask.trailing_zeros() as usize) >> 3);
            }
            #[cfg(not(target_endian = "little"))]
            if let Some(index) = chunk.iter().position(|&b| b == n1 || b == n2) {
                return offset + index;
            }
        }
        offset += 8;
    }
    for (i, &b) in remainder.iter().enumerate() {
        if b == n1 || b == n2 {
            return offset + i;
        }
    }
    bytes.len()
}

/// 256-byte ASCII classification table. Non-ASCII bytes (`>= 0x80`) have all
/// stop flags clear so byte loops always stop on UTF-8 character boundaries.
const BYTE_FLAGS: [u8; 256] = {
    let mut table = [0u8; 256];
    // Whitespace: ' ', '\t', '\n', '\x0c', '\r'.
    let white = [b' ', b'\t', b'\n', 0x0c, b'\r'];
    let mut i = 0;
    while i < white.len() {
        table[white[i] as usize] |=
            FLAG_WHITE | FLAG_NAME_END | FLAG_ATT_NAME_END | FLAG_UNQUOTED_END;
        i += 1;
    }
    table[b'&' as usize] |= FLAG_UNQUOTED_END;
    table[b'/' as usize] |= FLAG_NAME_END | FLAG_ATT_NAME_END;
    table[b'>' as usize] |= FLAG_NAME_END | FLAG_ATT_NAME_END | FLAG_UNQUOTED_END;
    table[b'=' as usize] |= FLAG_ATT_NAME_END;
    table[b'?' as usize] |= FLAG_XML_Q;
    let mut b = b'0';
    while b <= b'9' {
        table[b as usize] |= FLAG_ENTITY_CHAR | FLAG_ATTR_KEY_FAST;
        b += 1;
    }
    let mut b = b'A';
    while b <= b'Z' {
        table[b as usize] |= FLAG_ENTITY_CHAR | FLAG_NON_CANONICAL;
        b += 1;
    }
    let mut b = b'a';
    while b <= b'z' {
        table[b as usize] |= FLAG_ENTITY_CHAR | FLAG_ATTR_KEY_FAST;
        b += 1;
    }
    table[b':' as usize] |= FLAG_ENTITY_CHAR | FLAG_NON_CANONICAL;
    table[b'-' as usize] |= FLAG_ENTITY_CHAR | FLAG_ATTR_KEY_FAST;
    table[b'_' as usize] |= FLAG_ENTITY_CHAR | FLAG_ATTR_KEY_FAST;
    let mut b = 0x80usize;
    while b < 256 {
        table[b] |= FLAG_NON_CANONICAL;
        b += 1;
    }
    table
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_text_spans_do_not_wrap_at_2gib_boundary() {
        assert_eq!(std::mem::size_of::<TextSpan>(), 8);
        assert_eq!(std::mem::size_of::<CompactToken>(), 24);

        let mut wide_spans = Vec::new();
        let compact_max = encode_span(MAX_COMPACT_OFFSET, 12, false, &mut wide_spans);
        assert!(!compact_max.is_wide());
        assert!(compact_max.is_source());
        assert_eq!(compact_max.len(), 12);
        assert!(wide_spans.is_empty());

        let two_gib = 1usize << 31;
        let wide_src = encode_span(two_gib, 5, false, &mut wide_spans);
        assert!(wide_src.is_wide());
        assert!(wide_src.is_source());
        assert_eq!(wide_spans[0], (two_gib, 5));

        let wide_arena = encode_span(two_gib + 123, 7, true, &mut wide_spans);
        assert!(wide_arena.is_wide());
        assert!(!wide_arena.is_source());
        assert_eq!(wide_spans[1], (two_gib + 123, 7));

        let wide_len = encode_span(4, WIDE_SPAN_LEN as usize, false, &mut wide_spans);
        assert!(wide_len.is_wide());
        assert!(wide_len.is_source());
        assert_eq!(wide_spans[2], (4, WIDE_SPAN_LEN as usize));

        let input = "01234hello_world";
        let arena = "abcdefARENA_TEXT";
        let tokens = CompactTokens {
            tokens: Vec::new(),
            attrs: Vec::new(),
            arena: arena.to_string(),
            wide_spans: vec![(5, 11), (6, 10)],
        };
        let src_span = TextSpan {
            start: 0,
            len: WIDE_SPAN_LEN,
        };
        let arena_span = TextSpan {
            start: 1 | ARENA_BIT,
            len: WIDE_SPAN_LEN,
        };
        assert_eq!(tokens.resolve(input, src_span), "hello_world");
        assert_eq!(tokens.source_slice(input, src_span), Some("hello_world"));
        assert_eq!(tokens.resolve(input, arena_span), "ARENA_TEXT");
        assert_eq!(tokens.source_slice(input, arena_span), None);
    }

    #[test]
    fn count_lt_and_eq_has_no_swar_borrow_overcount() {
        assert_eq!(count_lt_and_eq(b"<======="), (1, 7));
        assert_eq!(count_lt_and_eq(b"<=======<======="), (2, 14));
        assert_eq!(count_lt_and_eq(b"<<<<<<<<"), (8, 0));
        assert_eq!(count_lt_and_eq(b"========"), (0, 8));
        assert_eq!(count_lt_and_eq(b"a<b=c<d=e<f=g<h="), (4, 4));
        let repeated = "<=======".repeat(128);
        assert_eq!(count_lt_and_eq(repeated.as_bytes()), (128, 128 * 7));
    }
}
