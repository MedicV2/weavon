// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.

use super::engine::Engine;
use super::tape::Ev;

/// Trait abstracting single-slice vs multi-slice text payloads so
/// [`Engine::feed_text_payload`] monomorphizes the single-slice case with zero loop overhead.
pub(super) trait TextPayload: Copy {
    fn len(self) -> usize;
    fn push_to(self, out: &mut String);
    fn feed_ev(self, engine: &mut Engine, width: isize);
}

#[derive(Clone, Copy)]
pub(super) struct SingleText<'a>(pub(super) &'a str);

impl TextPayload for SingleText<'_> {
    #[inline(always)]
    fn len(self) -> usize {
        self.0.len()
    }
    #[inline(always)]
    fn push_to(self, out: &mut String) {
        out.push_str(self.0);
    }
    #[inline]
    fn feed_ev(self, engine: &mut Engine, width: isize) {
        engine.feed(Ev::Text(&[self.0], width));
    }
}

#[derive(Clone, Copy)]
pub(super) struct MultiText<'a>(pub(super) &'a [&'a str], pub(super) usize);

impl TextPayload for MultiText<'_> {
    #[inline(always)]
    fn len(self) -> usize {
        self.1
    }
    #[inline(always)]
    fn push_to(self, out: &mut String) {
        for part in self.0 {
            out.push_str(part);
        }
    }
    #[inline]
    fn feed_ev(self, engine: &mut Engine, width: isize) {
        engine.feed(Ev::Text(self.0, width));
    }
}

/// A register-friendly writer for runs of plain printable ASCII words and
/// breakable spaces on a live [`Sink`](super::Sink).
///
/// Created by [`Sink::try_fast_line`](super::Sink::try_fast_line) when the
/// sink has no look-ahead buffer, deferred breaks, or stop, and its prefix
/// is at most 64 printable ASCII bytes. Writes words directly into the
/// underlying output buffer with exact line-length wrapping and commits
/// updated column and pending-space state back on drop.
pub struct FastLine<'a> {
    pub(super) engine: &'a mut Engine,
    pub(super) count: &'a mut usize,
    pub(super) col: isize,
    pub(super) limit: isize,
    pub(super) prefix_len: usize,
    pub(super) pending_space: bool,
    pub(super) orig_pending_space: bool,
    pub(super) in_place: Option<(usize, isize)>,
    pub(super) max_left: usize,
    pub(super) written_delta: usize,
}

/// Saved state for rolling back a multi-step emission on [`FastLine`].
#[derive(Clone, Copy)]
pub struct FastLineCheckpoint {
    out_len: usize,
    col: isize,
    pending_space: bool,
    in_place: Option<(usize, isize)>,
    max_left: usize,
    written_delta: usize,
}

impl FastLine<'_> {
    /// Captures the current position so a multi-step emission can roll back
    /// atomically if a later part hits the byte limit.
    #[inline(always)]
    pub fn checkpoint(&self) -> FastLineCheckpoint {
        FastLineCheckpoint {
            out_len: self.engine.out.len(),
            col: self.col,
            pending_space: self.pending_space,
            in_place: self.in_place,
            max_left: self.max_left,
            written_delta: self.written_delta,
        }
    }

    /// Restores the writer to a previously captured [`FastLineCheckpoint`].
    #[cold]
    #[inline(never)]
    pub fn rollback(&mut self, cp: FastLineCheckpoint) {
        if let Some((space_pos, _)) = cp.in_place
            && self.engine.out.as_bytes().get(space_pos) == Some(&b'\n')
            && self
                .engine
                .out
                .as_bytes()
                .get(space_pos + 1..space_pos + 1 + self.prefix_len)
                == Some(&self.engine.prefix.as_bytes()[..self.prefix_len])
        {
            self.engine
                .out
                .replace_range(space_pos..space_pos + 1 + self.prefix_len, " ");
        }
        self.engine.out.truncate(cp.out_len);
        self.col = cp.col;
        self.pending_space = cp.pending_space;
        self.in_place = cp.in_place;
        self.max_left = cp.max_left;
        self.written_delta = cp.written_delta;
    }

    /// Returns `true` if a breakable space is pending before the next word.
    #[inline(always)]
    pub fn is_pending_space(&self) -> bool {
        self.pending_space
    }

    /// Records a breakable space to be resolved before the next word.
    #[inline(always)]
    pub fn push_space(&mut self) {
        if let Some((_, following)) = self.in_place.take() {
            self.col = self.col.wrapping_add(1).wrapping_add(following);
        }
        self.pending_space = true;
    }

    /// Emits a conditional line break (`\n` if `col > 0`), resolving any
    /// pending in-place wrap slot. Returns `false` without modifying state if
    /// a prefix is active or the byte limit would be exceeded.
    #[inline]
    pub fn cr(&mut self) -> bool {
        if self.prefix_len != 0 {
            return false;
        }
        if self.col == 0 {
            self.pending_space = false;
            return true;
        }
        if self.max_left == 0 {
            return false;
        }
        self.in_place = None;
        self.engine.out.push('\n');
        self.col = 0;
        self.pending_space = false;
        self.max_left -= 1;
        self.written_delta += 1;
        true
    }

    /// Writes a non-empty printable ASCII word (`width == word.len()`) that is
    /// immediately followed by a breakable space. Returns `false` without
    /// modifying state if the byte limit or column guard would be exceeded.
    #[inline(always)]
    pub fn write_word_space(&mut self, word: &str) -> bool {
        let len = word.len();
        if (len | self.col as usize) > 1_000_000 {
            return false;
        }
        let w = len as isize;
        if self.in_place.is_none()
            && self.pending_space
            && self.col > 0
            && self.col + 1 + w <= self.limit
        {
            let need = 1 + len;
            if need > self.max_left {
                return false;
            }
            self.engine.out.push(' ');
            self.engine.out.push_str(word);
            self.col = self.col + 1 + w;
            self.max_left -= need;
            self.written_delta += need;
            return true;
        }
        self.write_word_space_slow(word, w)
    }

    #[inline]
    fn write_word_space_slow(&mut self, word: &str, w: isize) -> bool {
        let len = word.len();
        if let Some((space_pos, following)) = self.in_place {
            if following > 1_000_000 {
                return false;
            }
            let new_following = following + w;
            let wraps_now = self.col + 1 + new_following > self.limit;
            let need = len + if wraps_now { self.prefix_len } else { 0 };
            if need > self.max_left {
                return false;
            }
            self.engine.out.push_str(word);
            if wraps_now {
                self.engine
                    .out
                    .replace_range(space_pos..space_pos + 1, "\n");
                if self.prefix_len != 0 {
                    self.engine
                        .out
                        .insert_str(space_pos + 1, &self.engine.prefix);
                }
                self.col = self.prefix_len as isize + new_following;
            } else {
                self.col = self.col + 1 + new_following;
            }
            self.in_place = None;
            self.max_left -= need;
            self.written_delta += need;
            self.pending_space = true;
            return true;
        }
        if self.pending_space && self.col > 0 {
            let need = 1 + self.prefix_len + len;
            if need > self.max_left {
                return false;
            }
            self.engine.out.push('\n');
            if self.prefix_len != 0 {
                self.engine.out.push_str(&self.engine.prefix);
            }
            self.engine.out.push_str(word);
            self.col = self.prefix_len as isize + w;
            self.max_left -= need;
            self.written_delta += need;
            self.pending_space = true;
            return true;
        }
        if self.pending_space && self.col == 0 && self.limit < isize::MAX && 1 + w > self.limit {
            return false;
        }
        let p = if self.col == 0 { self.prefix_len } else { 0 };
        let need = p + len;
        if need > self.max_left {
            return false;
        }
        if p != 0 {
            self.engine.out.push_str(&self.engine.prefix);
        }
        self.engine.out.push_str(word);
        self.col = if p != 0 { p as isize + w } else { self.col + w };
        self.max_left -= need;
        self.written_delta += need;
        self.pending_space = true;
        true
    }

    /// Writes a non-empty printable ASCII word (`width == word.len()`) without
    /// a following breakable space, resolving or opening an in-place wrap slot
    /// as needed. Returns `false` without modifying state if a limit would be exceeded.
    pub fn write_word_no_space(&mut self, word: &str) -> bool {
        self.write_payload_no_space(SingleText(word))
    }

    /// Writes printable ASCII parts (`width == total_len`) without a following
    /// breakable space. Returns `false` without modifying state if a limit would be exceeded.
    pub fn write_parts_no_space(&mut self, parts: &[&str], total_len: usize) -> bool {
        self.write_payload_no_space(MultiText(parts, total_len))
    }

    fn write_payload_no_space<P: TextPayload>(&mut self, payload: P) -> bool {
        let len = payload.len();
        if (len | self.col as usize) > 1_000_000 {
            return false;
        }
        let w = len as isize;
        if let Some((space_pos, following)) = self.in_place {
            if following > 1_000_000 {
                return false;
            }
            let new_following = following + w;
            let wraps_now = self.limit < isize::MAX && self.col + 1 + new_following > self.limit;
            let need = len + if wraps_now { self.prefix_len } else { 0 };
            if need > self.max_left {
                return false;
            }
            payload.push_to(&mut self.engine.out);
            if wraps_now {
                self.engine
                    .out
                    .replace_range(space_pos..space_pos + 1, "\n");
                if self.prefix_len != 0 {
                    self.engine
                        .out
                        .insert_str(space_pos + 1, &self.engine.prefix);
                }
                self.col = self.prefix_len as isize + new_following;
                self.in_place = None;
            } else {
                self.in_place = Some((space_pos, new_following));
            }
            self.max_left -= need;
            self.written_delta += need;
            return true;
        }
        if self.pending_space {
            if self.col > 0 {
                if self.limit < isize::MAX {
                    if self.col + 1 + w > self.limit {
                        let need = 1 + self.prefix_len + len;
                        if need > self.max_left {
                            return false;
                        }
                        self.engine.out.push('\n');
                        if self.prefix_len != 0 {
                            self.engine.out.push_str(&self.engine.prefix);
                        }
                        payload.push_to(&mut self.engine.out);
                        self.col = self.prefix_len as isize + w;
                        self.pending_space = false;
                        self.max_left -= need;
                        self.written_delta += need;
                        return true;
                    }
                    let need = 1 + len;
                    if need > self.max_left {
                        return false;
                    }
                    let space_pos = self.engine.out.len();
                    self.engine.out.push(' ');
                    payload.push_to(&mut self.engine.out);
                    self.in_place = Some((space_pos, w));
                    self.pending_space = false;
                    self.max_left -= need;
                    self.written_delta += need;
                    return true;
                }
                let need = 1 + len;
                if need > self.max_left {
                    return false;
                }
                self.engine.out.push(' ');
                payload.push_to(&mut self.engine.out);
                self.col += 1 + w;
                self.pending_space = false;
                self.max_left -= need;
                self.written_delta += need;
                return true;
            }
            if self.limit < isize::MAX {
                return false;
            }
            let need = self.prefix_len + len;
            if need > self.max_left {
                return false;
            }
            if self.prefix_len != 0 {
                self.engine.out.push_str(&self.engine.prefix);
            }
            payload.push_to(&mut self.engine.out);
            self.col = self.prefix_len as isize + w;
            self.pending_space = false;
            self.max_left -= need;
            self.written_delta += need;
            return true;
        }
        let p = if self.col == 0 { self.prefix_len } else { 0 };
        let need = p + len;
        if need > self.max_left {
            return false;
        }
        if p != 0 {
            self.engine.out.push_str(&self.engine.prefix);
        }
        payload.push_to(&mut self.engine.out);
        self.col = if p != 0 { p as isize + w } else { self.col + w };
        self.max_left -= need;
        self.written_delta += need;
        true
    }
}

impl Drop for FastLine<'_> {
    #[inline]
    fn drop(&mut self) {
        self.engine.column = self.col;
        self.engine.in_place = self.in_place;
        if self.written_delta != 0 {
            self.engine.written += self.written_delta;
            self.engine.newlines =
                usize::from(self.col == 0 && self.engine.out.as_bytes().last() == Some(&b'\n'));
            *self.count += 1;
        } else if self.pending_space != self.orig_pending_space {
            *self.count += 1;
        }
        if let Some(run) = self.engine.runs.last_mut() {
            run.space = self.pending_space;
        }
    }
}
