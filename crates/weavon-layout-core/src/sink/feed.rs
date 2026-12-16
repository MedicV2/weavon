// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.

use super::engine::{Engine, Look, Run};
use super::fast_line::{MultiText, SingleText, TextPayload};
use super::tape::{Break, Ev, Event};

impl Engine {
    /// Takes in one event. When the event ends a look-ahead, lays out the
    /// buffer and then the event.
    pub(super) fn feed(&mut self, ev: Ev<'_>) {
        self.step(ev, None);
        if let Some((term, fast_width)) = self.term.take() {
            if let Some(width) = fast_width
                && !self.exceeded
                && self.stop.is_none()
                && !self.count_only
            {
                self.flush_buffer_text(width);
                self.buffer.events.clear();
            } else {
                if let Some(width) = fast_width
                    && self.buffer.events.is_empty()
                {
                    let len = self.buffer.text.len();
                    self.buffer.events.push(Event::Text { len, width });
                }
                let mut tape = std::mem::take(&mut self.buffer);
                self.run(&tape);
                tape.clear();
                self.buffer = tape;
            }
            self.step(term.as_ev(), None);
        }
    }

    #[inline]
    fn wrap_in_place(&mut self, space_pos: usize, new_following: isize) {
        let prefix_len = if self.use_prefix {
            self.prefix.len()
        } else {
            0
        };
        if prefix_len != 0 {
            self.out.replace_range(space_pos..space_pos + 1, "\n");
            self.out.insert_str(space_pos + 1, &self.prefix);
            self.written += prefix_len;
            self.column = self.prefix_width.wrapping_add(new_following);
        } else {
            self.out.replace_range(space_pos..space_pos + 1, "\n");
            self.column = new_following;
        }
    }

    #[inline(always)]
    pub(super) fn commit_in_place(&mut self) {
        if let Some((_, following)) = self.in_place.take() {
            self.column = self.column.wrapping_add(1).wrapping_add(following);
            self.newlines = 0;
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn materialize_in_place(&mut self) {
        if let Some((space_pos, following)) = self.in_place.take() {
            let text_start = space_pos + 1;
            if let Some(tail) = self.out.get(text_start..) {
                self.buffer.text.push_str(tail);
            }
            let removed = self.out.len() - space_pos;
            self.out.truncate(space_pos);
            self.written -= removed;
            self.look = Some(Look {
                following,
                depth: 0,
                all_text: true,
                has_text: true,
            });
        }
    }

    #[inline(always)]
    pub(super) fn flush_simple_run(&mut self, run: &mut Run) -> bool {
        if run.cr && run.nl == 0 && run.blank.is_none() {
            run.cr = false;
            if self.newlines == 0 {
                self.newline();
            }
        } else if !run.cr && run.nl == 1 && run.blank.is_none() {
            run.nl = 0;
            self.newline();
        } else {
            let taken = std::mem::take(run);
            self.execute(taken, false);
        }
        !self.exceeded
    }

    /// Fast path for a single-slice text event when live layout has no
    /// stop, no count-only mode, and no pending containers.
    pub(super) fn feed_text_one(&mut self, text: &str, width: isize) {
        self.feed_text_payload(SingleText(text), width);
    }

    /// Fast path for a multi-slice text event without newlines.
    pub(super) fn feed_text_parts(&mut self, parts: &[&str], total_len: usize, width: isize) {
        self.feed_text_payload(MultiText(parts, total_len), width);
    }

    /// Shared monomorphized fast path for single- or multi-slice text events.
    #[inline(always)]
    fn feed_text_payload<P: TextPayload>(&mut self, payload: P, width: isize) {
        let total_len = payload.len();
        if self.exceeded || self.stop.is_some() || self.count_only || !self.pending.is_empty() {
            payload.feed_ev(self, width);
            return;
        }
        if let Some((space_pos, following)) = self.in_place {
            if width > 1_000_000 || following > 1_000_000 {
                self.materialize_in_place();
                payload.feed_ev(self, width);
                return;
            }
            let new_following = following.wrapping_add(width);
            let will_wrap = self.line_length.is_some_and(|limit| {
                width >= 0
                    && new_following >= 0
                    && self.column.wrapping_add(1).wrapping_add(new_following) > limit
            });
            let extra = if will_wrap && self.use_prefix {
                self.prefix.len()
            } else {
                0
            };
            if !self.fits(total_len.saturating_add(extra)) {
                self.in_place = None;
                return;
            }
            payload.push_to(&mut self.out);
            self.written += total_len;
            if will_wrap {
                self.wrap_in_place(space_pos, new_following);
                self.newlines = 0;
                self.in_place = None;
            } else {
                self.in_place = Some((space_pos, new_following));
            }
            return;
        }
        if let Some(look) = &mut self.look {
            if look.depth == 0 && look.all_text {
                look.following = look.following.wrapping_add(width);
                look.has_text = true;
                payload.push_to(&mut self.buffer.text);
                return;
            }
            payload.feed_ev(self, width);
            return;
        }
        let Some(run) = self.runs.last_mut() else {
            return;
        };
        if run.space {
            run.space = false;
            if let Some(limit) = self.line_length {
                if (!self.use_prefix || self.prefix.len() <= 64)
                    && self.column > 0
                    && (0..=1_000_000).contains(&width)
                {
                    if self.column.wrapping_add(1).wrapping_add(width) > limit {
                        self.newline();
                        if !self.exceeded {
                            self.write_payload_direct(payload, width);
                        }
                    } else {
                        let total = 1usize.saturating_add(total_len);
                        if !self.fits(total) {
                            return;
                        }
                        let space_pos = self.out.len();
                        self.out.push(' ');
                        payload.push_to(&mut self.out);
                        self.written += total;
                        self.in_place = Some((space_pos, width));
                    }
                    return;
                }
                self.look = Some(Look {
                    following: width,
                    depth: 0,
                    all_text: true,
                    has_text: true,
                });
                payload.push_to(&mut self.buffer.text);
                return;
            }
            if self.column > 0 {
                let total = 1usize.saturating_add(total_len);
                if !self.fits(total) {
                    return;
                }
                self.out.push(' ');
                payload.push_to(&mut self.out);
                self.written += total;
                self.column = self.column.wrapping_add(1).wrapping_add(width);
                self.newlines = 0;
                return;
            }
        } else if !run.is_empty() {
            let mut taken = std::mem::take(run);
            if !self.flush_simple_run(&mut taken) {
                return;
            }
        }
        self.write_payload_direct(payload, width);
    }

    #[inline(always)]
    fn write_payload_direct<P: TextPayload>(&mut self, payload: P, width: isize) {
        let len = payload.len();
        let prefix_len = if self.column == 0 && self.use_prefix {
            self.prefix.len()
        } else {
            0
        };
        if !self.fits(prefix_len.saturating_add(len)) {
            return;
        }
        if self.column == 0 && prefix_len != 0 {
            self.out.push_str(&self.prefix);
            self.written += prefix_len;
            self.column = self.prefix_width.wrapping_add(width);
        } else {
            self.column = self.column.wrapping_add(width);
        }
        payload.push_to(&mut self.out);
        self.written += len;
        self.newlines = 0;
    }

    /// Fast path for a single text slice immediately followed by a breakable
    /// space (`text_sized` + `space`). Avoids buffering the word into
    /// `self.buffer.text` and copying it back out on the very next space.
    pub(super) fn feed_word_space(&mut self, text: &str, width: isize) {
        if !self.exceeded
            && self.stop.is_none()
            && !self.count_only
            && self.pending.is_empty()
            && self.look.is_none()
        {
            if let Some((space_pos, following)) = self.in_place.take() {
                let new_following = following.wrapping_add(width);
                let will_wrap = self.line_length.is_some_and(|limit| {
                    self.column.wrapping_add(1).wrapping_add(new_following) > limit
                });
                let extra = if will_wrap && self.use_prefix {
                    self.prefix.len()
                } else {
                    0
                };
                if !self.fits(text.len().saturating_add(extra)) {
                    return;
                }
                self.out.push_str(text);
                self.written += text.len();
                if will_wrap {
                    self.wrap_in_place(space_pos, new_following);
                } else {
                    self.column = self.column.wrapping_add(1).wrapping_add(new_following);
                }
                self.newlines = 0;
                if let Some(run) = self.runs.last_mut() {
                    run.space = true;
                }
                return;
            }
            if let Some(run) = self.runs.last_mut() {
                if run.space {
                    if self.line_length.is_some_and(|limit| {
                        self.column.wrapping_add(1).wrapping_add(width) > limit
                    }) {
                        run.space = false;
                        self.newline();
                    } else if self.column > 0 {
                        let total = 1usize.saturating_add(text.len());
                        if !self.fits(total) {
                            return;
                        }
                        self.out.push(' ');
                        self.out.push_str(text);
                        self.written += total;
                        self.column = self.column.wrapping_add(1).wrapping_add(width);
                        self.newlines = 0;
                        // `run.space` stays `true`.
                        return;
                    } else {
                        run.space = false;
                    }
                } else if !run.is_empty() {
                    let mut taken = std::mem::take(run);
                    if !self.flush_simple_run(&mut taken) {
                        return;
                    }
                }
                if !self.exceeded {
                    self.write_text_direct(text, width);
                    if !self.exceeded
                        && let Some(run) = self.runs.last_mut()
                    {
                        run.space = true;
                    }
                }
                return;
            }
        }
        self.feed_text_one(text, width);
        self.feed_space();
    }

    /// Fast path for a non-space break (`cr`, `newline`, `blankline`).
    pub(super) fn feed_break(&mut self, kind: Break) {
        if self.exceeded
            || self.stop.is_some()
            || self.count_only
            || !self.pending.is_empty()
            || self.look.is_some()
        {
            self.feed(Ev::Break(kind));
            return;
        }
        self.commit_in_place();
        if let Some(run) = self.runs.last_mut() {
            run.push(kind);
        }
    }

    /// Fast path for a breakable space.
    pub(super) fn feed_space(&mut self) {
        if self.exceeded || self.stop.is_some() || self.count_only || !self.pending.is_empty() {
            self.feed(Ev::Break(Break::Space));
            return;
        }
        if self.in_place.is_some() {
            self.commit_in_place();
            if let Some(run) = self.runs.last_mut() {
                run.push(Break::Space);
            }
            return;
        }
        if let Some(look) = self.look {
            if look.depth == 0 && look.all_text {
                self.look = None;
                let following = look.following;
                match self.line_length {
                    Some(limit) if self.column.wrapping_add(1).wrapping_add(following) > limit => {
                        self.newline();
                    }
                    _ => {
                        if self.column > 0 {
                            if !self.fits(1) {
                                self.buffer.text.clear();
                                return;
                            }
                            self.out.push(' ');
                            self.written += 1;
                            self.column = self.column.wrapping_add(1);
                            self.newlines = 0;
                        }
                    }
                }
                if !self.exceeded {
                    if look.has_text {
                        self.flush_buffer_text(following);
                    } else {
                        self.buffer.text.clear();
                    }
                    if !self.exceeded
                        && let Some(run) = self.runs.last_mut()
                    {
                        run.push(Break::Space);
                    }
                } else {
                    self.buffer.text.clear();
                }
                return;
            }
            self.feed(Ev::Break(Break::Space));
            return;
        }
        if let Some(run) = self.runs.last_mut() {
            run.push(Break::Space);
        }
    }

    #[inline]
    fn write_text_direct(&mut self, text: &str, width: isize) {
        let prefix_len = if self.column == 0 && self.use_prefix {
            self.prefix.len()
        } else {
            0
        };
        let len = text.len();
        if !self.fits(prefix_len.saturating_add(len)) {
            return;
        }
        if self.column == 0 && prefix_len != 0 {
            self.out.push_str(&self.prefix);
            self.written += prefix_len;
            self.column = self.prefix_width.wrapping_add(width);
        } else {
            self.column = self.column.wrapping_add(width);
        }
        self.out.push_str(text);
        self.written += len;
        self.newlines = 0;
    }

    #[inline]
    fn flush_buffer_text(&mut self, width: isize) {
        let prefix_len = if self.column == 0 && self.use_prefix {
            self.prefix.len()
        } else {
            0
        };
        let len = self.buffer.text.len();
        if !self.fits(prefix_len.saturating_add(len)) {
            self.buffer.text.clear();
            return;
        }
        if self.column == 0 && prefix_len != 0 {
            self.out.push_str(&self.prefix);
            self.written += prefix_len;
            self.column = self.prefix_width.wrapping_add(width);
        } else {
            self.column = self.column.wrapping_add(width);
        }
        self.out.push_str(&self.buffer.text);
        self.written += len;
        self.buffer.text.clear();
        self.newlines = 0;
    }
}
