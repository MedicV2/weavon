use super::{Attempt, LOOP_LIMIT, POP, Piece, Span, Tokenizer};
use crate::token::TokenType;
use weavon_ast::slicing::SliceExt as _;

impl<'s, 'l> Tokenizer<'s, 'l> {
    /// `getToken`. `Ok(None)` is a failure; `Ok(Some(None))` is a step
    /// without a token.
    pub(super) fn get_token(&mut self) -> Attempt<Option<Piece>> {
        if self.cursor.endline {
            return Ok(None);
        }
        let context = self.top_context()?;
        if self.cursor.loop_counter > LOOP_LIMIT {
            let start = self.cursor.byte_pos;
            let rest = self.rest();
            if let Some(last) = rest.chars().next_back() {
                self.cursor.prev_char = last;
            }
            self.cursor.char_column += rest.chars().count();
            self.charge(rest.len());
            self.cursor.byte_pos = self.line.len();
            self.cursor.endline = true;
            return Ok(Some(Some((context.attribute, start, self.line.len()))));
        }
        self.cursor.loop_counter += 1;
        self.attempts = 0;
        // Fast path: when no rule in `context` (or its included contexts) can
        // start with the next ASCII byte, skip `try_rules` completely and scan
        // the entire non-stop ASCII run in one pass.
        if !context.fallthrough
            && context.fallthrough_context.is_empty()
            && let Some(&b0) = self.line.as_bytes().get(self.cursor.byte_pos)
            && b0 < 128
            && let Some(stop_mask) = self.cached_stop_mask(context)
            && (stop_mask >> b0) & 1 == 0
            && let Some(piece) = self.take_non_stop_ascii(stop_mask, context.attribute)
        {
            return Ok(Some(Some(piece)));
        }
        if let Some(result) = self.try_rules(context)? {
            return Ok(Some(result));
        }
        if !context.fallthrough_context.is_empty() {
            self.switch(&context.fallthrough_context)?;
            Ok(Some(None))
        } else if context.fallthrough {
            self.switch(POP)?;
            Ok(Some(None))
        } else {
            Ok(self
                .normal_chunk()
                .map(|(start, end)| Some((context.attribute, start, end))))
        }
    }

    #[inline]
    fn take_non_stop_ascii(&mut self, stop_mask: u128, attr: TokenType) -> Option<Piece> {
        let bytes = self.line.as_bytes();
        let pos = self.cursor.byte_pos;
        let mut n = 0;
        while pos + n < bytes.len() {
            let b = bytes[pos + n];
            if b >= 128 || (stop_mask >> b) & 1 != 0 {
                break;
            }
            if b == b' ' {
                n += 1;
                while pos + n < bytes.len() && bytes[pos + n] == b' ' {
                    n += 1;
                }
            } else if b.is_ascii_alphanumeric() {
                let word_start = n;
                n += 1;
                let mut non_ascii = false;
                while pos + n < bytes.len() {
                    let c = bytes[pos + n];
                    if c < 128 {
                        if !c.is_ascii_alphanumeric() {
                            break;
                        }
                        n += 1;
                    } else {
                        non_ascii = true;
                        break;
                    }
                }
                if non_ascii {
                    n = word_start;
                    break;
                }
            } else {
                n += 1;
            }
        }
        self.take_ascii(n).map(|(start, end)| (attr, start, end))
    }

    /// Moves the cursor over `byte_len` ASCII bytes (caller guarantees all
    /// `byte_len` bytes are `< 128` and within `self.line`).
    #[inline(always)]
    pub(super) fn take_ascii(&mut self, byte_len: usize) -> Option<Span> {
        if byte_len == 0 {
            return None;
        }
        let start = self.cursor.byte_pos;
        let end = start + byte_len;
        let last_b = *self.line.as_bytes().get(end - 1)?;
        self.charge(byte_len);
        self.cursor.byte_pos = end;
        self.cursor.endline = end >= self.line.len();
        self.cursor.prev_char = char::from(last_b);
        self.cursor.char_column += byte_len;
        self.cursor.loop_counter = 0;
        Some((start, end))
    }

    /// Moves the cursor over `byte_len` bytes (must land on a UTF-8 char
    /// boundary) and gives their byte range. Fast path when the slice is ASCII.
    #[inline(always)]
    pub(super) fn take_bytes(&mut self, byte_len: usize) -> Option<Span> {
        if byte_len == 0 {
            return None;
        }
        let start = self.cursor.byte_pos;
        let end = start + byte_len;
        let taken = self.line.get(start..end)?;
        let bytes = taken.as_bytes();
        let (chars, last) = if bytes.is_ascii() {
            (byte_len, char::from(bytes.copy_at(byte_len - 1)))
        } else {
            (taken.chars().count(), taken.chars().next_back()?)
        };
        self.charge(byte_len);
        self.cursor.byte_pos = end;
        self.cursor.endline = end >= self.line.len();
        self.cursor.prev_char = last;
        self.cursor.char_column += chars;
        self.cursor.loop_counter = 0;
        Some((start, end))
    }

    /// Moves the cursor over `n` characters and gives their byte range.
    #[inline(always)]
    pub(super) fn take_chars(&mut self, n: usize) -> Option<Span> {
        if n == 0 {
            return None;
        }
        let start = self.cursor.byte_pos;
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let (end, last) = if n == 1 {
            let &b = bytes.first()?;
            if b < 128 {
                (1, char::from(b))
            } else {
                let c = rest.chars().next()?;
                (c.len_utf8(), c)
            }
        } else if let Some(prefix) = bytes.get(..n)
            && prefix.iter().all(|&b| b < 128)
        {
            (n, char::from(prefix.copy_at(n - 1)))
        } else {
            let end = rest.char_indices().nth(n).map_or(rest.len(), |(i, _)| i);
            let taken = rest.get(..end)?;
            let last = taken.chars().next_back()?;
            (end, last)
        };
        self.charge(end);
        self.cursor.byte_pos += end;
        self.cursor.endline = self.cursor.byte_pos >= self.line.len();
        self.cursor.prev_char = last;
        self.cursor.char_column += n;
        self.cursor.loop_counter = 0;
        Some((start, start + end))
    }
}
