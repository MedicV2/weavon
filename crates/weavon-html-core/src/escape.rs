use super::*;

/// Per-byte classification table for HTML text emission:
/// - bit 0 (1): `&`, `<`, `>` (needs HTML text escaping)
/// - bit 1 (2): `0xE2` (first byte of the arrows that need a text presentation selector)
/// - bit 2 (4): ` ` (breakable space when `--wrap=auto`)
/// - bit 3 (8): `< 0x20` or `>= 0x7F` (non-printable ASCII or non-ASCII)
/// - bit 4 (16): `"`, `'` (needs HTML attribute/code escaping)
pub const TEXT_FLAGS: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut b = 0usize;
    while b < 256 {
        let mut flags = 0u8;
        if b == b'&' as usize || b == b'<' as usize || b == b'>' as usize {
            flags |= 1;
        }
        if b == 0xE2 {
            flags |= 2;
        }
        if b == b' ' as usize {
            flags |= 4;
        }
        if b < 0x20 || b >= 0x7F {
            flags |= 8;
        }
        if b == b'"' as usize || b == b'\'' as usize {
            flags |= 16;
        }
        table[b] = flags;
        b += 1;
    }
    table
};

/// Mask for plain HTML text checks (bits 0..=3; quotes do not need text escaping).
pub(super) const TEXT_ONLY_MASK: u8 = 0x0F;

/// Mask for plain HTML attribute/code checks (bits 0, 3, 4; spaces allowed).
pub(super) const CODE_ESCAPE_MASK: u8 = 1 | 8 | 16;

/// Mask for plain unbreakable attribute values (no escapes, spaces, or non-ASCII).
const ATTR_VAL_MASK: u8 = 1 | 4 | 8 | 16;

/// Returns the OR of [`TEXT_FLAGS`] across all bytes in `text`.
#[inline]
pub fn text_flags(text: &str) -> u8 {
    let mut flags = 0u8;
    for &b in text.as_bytes() {
        flags |= TEXT_FLAGS[usize::from(b)];
    }
    flags
}

#[inline]
pub(super) fn is_plain_attr_val(s: &str) -> bool {
    (text_flags(s) & ATTR_VAL_MASK) == 0
}

/// Returns `true` when `inlines` is a flat run of plain printable-ASCII `Str`,
/// `Space`, and (when `wraps`) `SoftBreak` that needs no HTML escaping or
/// nested dispatch.
#[inline]
pub(super) fn is_plain_ascii_slice(inlines: &[Inline], wraps: bool) -> bool {
    let mask = if wraps {
        TEXT_ONLY_MASK
    } else {
        TEXT_ONLY_MASK & !4
    };
    for inline in inlines {
        match inline {
            Inline::Str(text) => {
                if (text_flags(text) & mask) != 0 {
                    return false;
                }
            }
            Inline::Space => {}
            Inline::SoftBreak if wraps => {}
            _ => return false,
        }
    }
    true
}

/// Writes a flat run of plain printable-ASCII `Str`, `Space`, and (when `wraps`)
/// `SoftBreak` onto `fast` in a single pass, returning `false` if any inline is
/// non-plain or overflows the line (caller rolls back to checkpoint).
#[inline]
pub(super) fn write_plain_slice_checked(
    fast: &mut FastLine<'_>,
    inlines: &[Inline],
    wraps: bool,
) -> bool {
    let mask = if wraps {
        TEXT_ONLY_MASK
    } else {
        TEXT_ONLY_MASK & !4
    };
    let len = inlines.len();
    let mut j = 0;
    while j < len {
        match &inlines[j] {
            Inline::Str(text) => {
                if !text.is_empty() {
                    if (text_flags(text) & mask) != 0 {
                        return false;
                    }
                    let followed = wraps
                        && matches!(inlines.get(j + 1), Some(Inline::Space | Inline::SoftBreak));
                    let ok = if followed {
                        fast.write_word_space(text)
                    } else {
                        fast.write_word_no_space(text)
                    };
                    if !ok {
                        return false;
                    }
                    j += 1 + usize::from(followed);
                    continue;
                }
                j += 1;
            }
            Inline::Space => {
                if wraps {
                    fast.push_space();
                } else if !fast.write_word_no_space(" ") {
                    return false;
                }
                j += 1;
            }
            Inline::SoftBreak if wraps => {
                fast.push_space();
                j += 1;
            }
            _ => return false,
        }
    }
    true
}

/// Writes text with single spaces as breakable spaces into `out`.
pub fn write_words(out: &mut Sink, text: &str) {
    for (line_index, line) in text.split('\n').enumerate() {
        if line_index > 0 {
            out.newline();
        }
        let mut rest = line;
        while !rest.is_empty() {
            let run = rest.len() - rest.trim_start_matches(' ').len();
            let end = match run {
                0 => rest.find(' ').unwrap_or(rest.len()),
                1 => 0,
                _ => run,
            };
            if end == 0 {
                out.space();
                rest = rest.at(1..);
            } else {
                out.text(rest.at(..end));
                rest = &rest[end..];
            }
        }
    }
}

/// Escapes `text`, starting the markup scan at byte index `first` (all bytes
/// before `first` contain no markup characters).
#[doc(hidden)]
pub fn escape_from(text: &str, first: usize, ascii: bool, attribute: bool) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut start = 0;
    for (offset, &byte) in text.as_bytes().at(first..).iter().enumerate() {
        let reference = match byte {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' if attribute => "&quot;",
            b'\'' if attribute => "&#39;",
            _ => continue,
        };
        let index = first + offset;
        push_text(&mut out, text.at(start..index), ascii);
        out.push_str(reference);
        start = index + 1;
    }
    push_text(&mut out, text.at(start..), ascii);
    out
}

/// Appends text that has no markup characters. With `ascii`, each
/// character outside ASCII becomes a character reference.
fn push_text(out: &mut String, text: &str, ascii: bool) {
    if !ascii || text.is_ascii() {
        out.push_str(text);
        return;
    }
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] < 0x80 {
            i += 1;
        } else {
            out.push_str(&text[start..i]);
            let ch = text[i..].chars().next().unwrap_or('\0');
            push_char_reference(out, ch);
            i += ch.len_utf8();
            start = i;
        }
    }
    out.push_str(&text[start..]);
}

fn push_char_reference(out: &mut String, c: char) {
    use std::fmt::Write;
    let _ = write!(out, "&#x{:X};", u32::from(c));
}

/// Escapes `&`, `<`, `>`, `"` and `'` for an HTML attribute value. Text
/// without a character to escape needs no copy.
#[doc(hidden)]
pub fn escape_attribute_borrowed(text: &str) -> Cow<'_, str> {
    match text
        .bytes()
        .position(|byte| matches!(byte, b'&' | b'<' | b'>' | b'"' | b'\''))
    {
        Some(first) => Cow::Owned(escape_from(text, first, false, true)),
        None => Cow::Borrowed(text),
    }
}

pub(super) const TEXT_PRESENTATION_ARROWS: [char; 2] = ['↔', '↩'];

/// Adds the text presentation selector after each arrow that requires it.
pub fn with_text_presentation(text: Cow<'_, str>) -> Cow<'_, str> {
    if !text.contains(TEXT_PRESENTATION_ARROWS) {
        return text;
    }
    let mut out = String::with_capacity(text.len() + 3);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if TEXT_PRESENTATION_ARROWS.contains(&c) && chars.peek() != Some(&'\u{fe0e}') {
            out.push('\u{fe0e}');
        }
    }
    Cow::Owned(out)
}

/// Writes text when the caller can omit the presentation selector check.
#[inline]
pub fn write_text_fast(out: &mut Sink, text: &str, wraps: bool) -> bool {
    if text.is_empty() {
        return true;
    }
    let flags = text_flags(text) & TEXT_ONLY_MASK;
    if flags == 0 || (flags == 4 && !wraps) {
        out.text_sized(text, text.len());
        return true;
    }
    if flags & 2 != 0 && text.contains(TEXT_PRESENTATION_ARROWS) {
        return false;
    }
    let escaped = if flags & 1 != 0 {
        let first = text
            .bytes()
            .position(|b| matches!(b, b'&' | b'<' | b'>'))
            .unwrap_or(0);
        Cow::Owned(escape_from(text, first, false, false))
    } else {
        Cow::Borrowed(text)
    };
    if flags & 4 != 0 && wraps {
        write_words(out, &escaped);
    } else if flags & 8 == 0 {
        out.text_sized(&escaped, escaped.len());
    } else {
        out.text(&escaped);
    }
    true
}

#[inline]
pub(super) fn emit_plain_str(
    out: &mut Sink,
    text: &str,
    followed_by_space: bool,
    wraps: bool,
) -> usize {
    if wraps && followed_by_space {
        out.text_sized_space(text, text.len());
        2
    } else {
        out.text_sized(text, text.len());
        1
    }
}
