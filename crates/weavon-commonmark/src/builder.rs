//! A list of inlines that joins neighbours as the `Inlines` monoid of `pandoc-types` does.

use weavon_ast::Inline;
use weavon_ast::slicing::SliceExt as _;

/// Inline content under construction.
#[derive(Debug, Default, Clone)]
pub(crate) struct Inlines(pub(crate) Vec<Inline>);

impl Inlines {
    pub(crate) fn new() -> Self {
        Inlines(Vec::new())
    }

    pub(crate) fn into_vec(self) -> Vec<Inline> {
        self.0
    }

    /// Appends one inline and joins it with the last inline when the monoid does.
    /// The join changes the last inline in place.
    pub(crate) fn push(&mut self, inline: Inline) {
        let inline = match (self.0.last_mut(), inline) {
            (None, inline) => inline,
            (Some(last), inline) => match (last, inline) {
                (Inline::Space, Inline::Space)
                | (Inline::SoftBreak, Inline::Space | Inline::SoftBreak)
                | (Inline::LineBreak, Inline::Space) => return,
                (last @ Inline::Space, Inline::SoftBreak) => {
                    *last = Inline::SoftBreak;
                    return;
                }
                (last @ (Inline::Space | Inline::SoftBreak), Inline::LineBreak) => {
                    *last = Inline::LineBreak;
                    return;
                }
                (Inline::Str(a), Inline::Str(b)) => {
                    a.push_str(&b);
                    return;
                }
                (Inline::Emph(a), Inline::Emph(b))
                | (Inline::Strong(a), Inline::Strong(b))
                | (Inline::Strikeout(a), Inline::Strikeout(b))
                | (Inline::Superscript(a), Inline::Superscript(b))
                | (Inline::Subscript(a), Inline::Subscript(b))
                | (Inline::SmallCaps(a), Inline::SmallCaps(b))
                | (Inline::Underline(a), Inline::Underline(b)) => {
                    a.extend(b);
                    return;
                }
                (_, inline) => inline,
            },
        };
        self.0.push(inline);
    }

    /// Appends each inline of a list. The first list goes in unchanged.
    pub(crate) fn extend(&mut self, mut inlines: Vec<Inline>) {
        if self.0.capacity() == 0 {
            self.0 = inlines;
            return;
        }
        if self.0.is_empty() {
            // Keep the capacity of a buffer.
            self.0.append(&mut inlines);
            return;
        }
        for inline in inlines {
            self.push(inline);
        }
    }

    /// Appends text as `Builder.text` does: runs of spaces and tabs become `Space`,
    /// runs with a line ending become `SoftBreak`, other runs become `Str`.
    pub(crate) fn text(&mut self, text: &str) {
        // The four white space characters are ASCII, so each run ends at a
        // character boundary. Only the first piece can join the inline before
        // it. After it, words and runs of white space alternate and do not join.
        let bytes = text.as_bytes();
        let len = bytes.len();
        if len == 0 {
            return;
        }
        let mut i = 0;
        let mut first = !self.0.is_empty();
        // Leading whitespace run (if any).
        let b0 = bytes[0];
        if b0 <= b' ' && matches!(b0, b' ' | b'\t' | b'\n' | b'\r') {
            let mut has_nl = b0 == b'\n' || b0 == b'\r';
            i = 1;
            while i < len {
                let c = bytes[i];
                if c > b' ' {
                    break;
                }
                if c == b'\n' || c == b'\r' {
                    has_nl = true;
                } else if c != b' ' && c != b'\t' {
                    break;
                }
                i += 1;
            }
            let inline = break_inline(has_nl);
            if first {
                self.push(inline);
                first = false;
            } else {
                self.0.push(inline);
            }
        }
        while i < len {
            let start = i;
            loop {
                // 8-byte SWAR scan for bytes > b' ': a byte has b > 0x20 iff
                // b >= 0x80 or ((b & 0x7f) + 0x5f) >= 0x80.
                const HI: u64 = 0x8080_8080_8080_8080;
                const LO7: u64 = 0x7f7f_7f7f_7f7f_7f7f;
                const ADD: u64 = 0x5f5f_5f5f_5f5f_5f5f;
                while i + 8 <= len {
                    let w = u64::from_le_bytes([
                        bytes.copy_at(i),
                        bytes.copy_at(i + 1),
                        bytes.copy_at(i + 2),
                        bytes.copy_at(i + 3),
                        bytes.copy_at(i + 4),
                        bytes.copy_at(i + 5),
                        bytes.copy_at(i + 6),
                        bytes.copy_at(i + 7),
                    ]);
                    let mask = (w | ((w & LO7) + ADD)) & HI;
                    if mask == HI {
                        i += 8;
                    } else {
                        i += ((!mask & HI).trailing_zeros() >> 3) as usize;
                        break;
                    }
                }
                while i < len && bytes[i] > b' ' {
                    i += 1;
                }
                if i >= len || matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r') {
                    break;
                }
                i += 1;
            }
            let word = text.at(start..i);
            if first && let Some(Inline::Str(previous)) = self.0.last_mut() {
                previous.push_str(word);
            } else {
                self.0
                    .push(Inline::Str(weavon_core::shared::text_from(word)));
            }
            first = false;
            if i >= len {
                break;
            }
            let ws = bytes[i];
            if ws == b' ' && i + 1 < len && bytes[i + 1] > b' ' {
                self.0.push(Inline::Space);
                i += 1;
                continue;
            }
            if ws == b'\n' && i + 1 < len && bytes[i + 1] > b' ' {
                self.0.push(Inline::SoftBreak);
                i += 1;
                continue;
            }
            let mut has_nl = ws == b'\n' || ws == b'\r';
            i += 1;
            while i < len {
                let c = bytes[i];
                if c > b' ' {
                    break;
                }
                if c == b'\n' || c == b'\r' {
                    has_nl = true;
                } else if c != b' ' && c != b'\t' {
                    break;
                }
                i += 1;
            }
            self.0.push(break_inline(has_nl));
        }
    }
}

fn break_inline(has_newline: bool) -> Inline {
    if has_newline {
        Inline::SoftBreak
    } else {
        Inline::Space
    }
}

/// Splits text into inlines as `Builder.text` does.
pub(crate) fn text(text: &str) -> Vec<Inline> {
    let mut out = Inlines::new();
    out.text(text);
    out.into_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> Inline {
        Inline::Str(text.into())
    }

    #[test]
    fn text_splits_spaces_and_line_endings() {
        assert_eq!(
            text("a b\t\tc \n d "),
            vec![
                s("a"),
                Inline::Space,
                s("b"),
                Inline::Space,
                s("c"),
                Inline::SoftBreak,
                s("d"),
                Inline::Space
            ]
        );
        assert_eq!(text("\u{a0}x"), vec![s("\u{a0}x")]);
    }

    #[test]
    fn neighbours_join() {
        let mut out = Inlines::new();
        out.push(Inline::Emph(vec![s("a")]));
        out.push(Inline::Emph(vec![s("b")]));
        out.push(Inline::Space);
        out.push(Inline::SoftBreak);
        out.push(Inline::Space);
        out.push(Inline::LineBreak);
        out.text("x");
        out.text("y");
        out.text("");
        assert_eq!(
            out.into_vec(),
            vec![
                Inline::Emph(vec![s("a"), s("b")]),
                Inline::LineBreak,
                s("xy")
            ]
        );
    }
}
