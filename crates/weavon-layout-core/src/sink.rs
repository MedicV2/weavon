// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.
//! A layout sink: the layout of `Doc::render` without a document tree.
//!
//! A writer sends text, breakable spaces, line breaks, blank lines,
//! indents, `flush` regions and `after_break` text to a [`Sink`] in
//! output order. The sink lays the text out at once and gives the bytes
//! that `Doc::render_limited_until` gives for the same document.
//!
//! The layout engine of `render` first makes a flat list of items, joins
//! adjacent line breaks in each nested list, and then decides each
//! breakable space from the width of the items up to the next break. The
//! sink does the same work as the items arrive:
//!
//! - Each open level keeps its pending breaks, joined as `normalize` joins
//!   them. The sink executes them when the next item arrives or when the
//!   level ends.
//! - Without a line width, a breakable space needs no look-ahead, so the
//!   text goes to the output at once.
//! - With a line width, the sink keeps the events after a breakable space
//!   in one reused buffer up to the next break of the same level. Then it
//!   decides the space and lays out the buffer. In that buffer, each later
//!   space reads the width of its items directly, and a nested level is
//!   one step, so the work stays linear in the number of events.
//!
//! A container (`nest`, `flush`) with no content is no item, as in
//! `render`, so the sink opens a container only at its first event.
//!
//! A [`Tape`] records events in two flat buffers. A writer records a part
//! when it must measure the part ([`Tape::height`]), render it on its own
//! ([`Tape::render`]), keep it for later (notes), or give it to a template
//! (`weavon_layout::tape_to_doc`). [`Sink::append`] replays a tape.
//!
//! ```
//! use weavon_layout_core::Sink;
//!
//! let mut sink = Sink::new(Some(8), usize::MAX);
//! sink.open_nest(2);
//! for (index, word) in ["one", "two", "three"].into_iter().enumerate() {
//!     if index > 0 {
//!         sink.space();
//!     }
//!     sink.text(word);
//! }
//! sink.close();
//! assert_eq!(sink.finish().as_deref(), Some("  one\n  two\n  three"));
//! ```

use std::time::Instant;

use crate::Stop;
use crate::width::str_length;

mod engine;
mod fast_line;
mod feed;
mod tape;

use engine::{Engine, Pending, Restore, Run};
pub use fast_line::{FastLine, FastLineCheckpoint};
use tape::{Break, Ev, Event, literal_events, parts_events, parts_width, spaces};
pub use tape::{Tape, TapeEvent};

#[inline]
fn to_isize(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

/// Where the events of a sink go.
enum Base {
    Layout(Box<Engine>),
    Tape(Tape),
}

/// An event deferred by [`Sink::defer_cr`] until real content arrives.
#[derive(Debug, Clone)]
enum Deferred {
    Cr(u64),
    Indent(usize),
    Prefix(String),
    Flush,
}

/// A deferred [`Sink::cr`] scope returned by [`Sink::defer_cr`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeferredCr {
    mark: Mark,
    id: u64,
}

/// The output of a writer: a layout engine that writes plain text at once,
/// or a recorder. A writer can record a part of its output with
/// [`Sink::begin`] and [`Sink::end`] and replay it with [`Sink::append`].
pub struct Sink {
    base: Base,
    /// Deferred `cr` and container opens for `base`.
    base_deferred: Vec<Deferred>,
    /// The open recordings, each with the count of events at its start and its
    /// own deferred events; the last one takes the events.
    stack: Vec<(Tape, usize, Vec<Deferred>)>,
    pool: Vec<Tape>,
    /// The number of content events in the current target, for
    /// [`Sink::mark`]. The events of a recording count only when the
    /// recording is appended.
    count: usize,
    /// Monotonic identifier for active [`Deferred::Cr`] entries.
    next_defer_id: u64,
}

/// A position in the events of a sink. See [`Sink::wrote_since`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark(usize);

impl Sink {
    /// Makes a sink that lays text out at `width`, or without wrapping for
    /// `None`, up to `max_bytes` bytes of output.
    pub fn new(width: Option<usize>, max_bytes: usize) -> Sink {
        Sink::with_stop(width, max_bytes, None)
    }

    /// Makes a sink as [`Sink::new`] does, which also stops at the deadline.
    pub fn with_deadline(
        width: Option<usize>,
        max_bytes: usize,
        deadline: Option<Instant>,
    ) -> Sink {
        Sink::with_stop(width, max_bytes, deadline.map(Stop::at))
    }

    /// Makes a sink as [`Sink::new`] does. The sink also stops when `stop`
    /// ends the layout.
    pub fn with_stop(width: Option<usize>, max_bytes: usize, stop: Option<Stop>) -> Sink {
        Sink {
            base: Base::Layout(Box::new(Engine::new(width, max_bytes, stop, false))),
            base_deferred: Vec::new(),
            stack: Vec::new(),
            pool: Vec::new(),
            count: 0,
            next_defer_id: 0,
        }
    }

    /// Reserves capacity for at least `additional` more output bytes in the
    /// underlying layout buffer or tape text buffer.
    pub fn reserve(&mut self, additional: usize) {
        match &mut self.base {
            Base::Layout(engine) => engine.out.reserve(additional),
            Base::Tape(tape) => tape.text.reserve(additional),
        }
    }

    /// Makes a sink that records each event in a tape.
    pub fn recorder() -> Sink {
        Sink {
            base: Base::Tape(Tape::default()),
            base_deferred: Vec::new(),
            stack: Vec::new(),
            pool: Vec::new(),
            count: 0,
            next_defer_id: 0,
        }
    }

    fn current_deferred_mut(&mut self) -> &mut Vec<Deferred> {
        match self.stack.last_mut() {
            Some((_, _, deferred)) => deferred,
            None => &mut self.base_deferred,
        }
    }

    fn has_deferred(&self) -> bool {
        match self.stack.last() {
            Some((_, _, deferred)) => !deferred.is_empty(),
            None => !self.base_deferred.is_empty(),
        }
    }

    fn emit_raw(&mut self, ev: Ev<'_>) {
        if matches!(ev, Ev::Text(..) | Ev::Break(_) | Ev::AfterBreak(_)) {
            self.count += 1;
        }
        if let Some((tape, _, _)) = self.stack.last_mut() {
            tape.push(ev);
            return;
        }
        match &mut self.base {
            Base::Layout(engine) => engine.feed(ev),
            Base::Tape(tape) => tape.push(ev),
        }
    }

    fn flush_deferred(&mut self) {
        let mut deferred = match self.stack.last_mut() {
            Some((_, _, d)) => {
                if d.is_empty() {
                    return;
                }
                std::mem::take(d)
            }
            None => {
                if self.base_deferred.is_empty() {
                    return;
                }
                std::mem::take(&mut self.base_deferred)
            }
        };
        for item in deferred.drain(..) {
            match item {
                Deferred::Cr(_) => self.emit_raw(Ev::Break(Break::Cr)),
                Deferred::Indent(indent) => {
                    spaces(indent, |prefix| self.emit_raw(Ev::Prefix(prefix)))
                }
                Deferred::Prefix(prefix) => self.emit_raw(Ev::Prefix(&prefix)),
                Deferred::Flush => self.emit_raw(Ev::Flush),
            }
        }
        *self.current_deferred_mut() = deferred;
    }

    fn ev(&mut self, ev: Ev<'_>) {
        if self.has_deferred() {
            match ev {
                Ev::Prefix(prefix) => {
                    self.current_deferred_mut()
                        .push(Deferred::Prefix(prefix.to_owned()));
                    return;
                }
                Ev::Flush => {
                    self.current_deferred_mut().push(Deferred::Flush);
                    return;
                }
                Ev::Close => {
                    let deferred = self.current_deferred_mut();
                    if let Some(pos) = deferred.iter().rposition(|item| {
                        matches!(
                            item,
                            Deferred::Prefix(_) | Deferred::Indent(_) | Deferred::Flush
                        )
                    }) {
                        deferred.remove(pos);
                        return;
                    }
                    self.emit_raw(Ev::Close);
                    return;
                }
                Ev::Text(..) | Ev::Break(_) | Ev::AfterBreak(_) => {
                    self.flush_deferred();
                }
                Ev::End => {}
            }
        }
        self.emit_raw(ev);
    }

    /// Adds literal text. Each newline in the text is a forced line break,
    /// and spaces are not breakable, as in `literal`.
    pub fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if text == "\n" {
            self.newline();
            return;
        }
        let bytes = text.as_bytes();
        let mut all_printable = true;
        let mut last_nl: Option<usize> = None;
        for (idx, &b) in bytes.iter().enumerate() {
            if !(0x20..=0x7e).contains(&b) {
                if b == b'\n' {
                    last_nl = Some(idx);
                } else {
                    all_printable = false;
                }
            }
        }
        if let Some(last_nl_pos) = last_nl {
            if all_printable
                && bytes[0] != b'\n'
                && bytes[bytes.len() - 1] != b'\n'
                && self.stack.is_empty()
                && self.base_deferred.is_empty()
                && let Base::Layout(engine) = &mut self.base
                && !engine.exceeded
                && engine.stop.is_none()
                && !engine.count_only
                && engine.pending.is_empty()
                && engine.look.is_none()
                && engine.in_place.is_none()
                && engine.prefix.is_empty()
                && engine.runs.last().is_some_and(|r| !r.space)
            {
                if let Some(run) = engine.runs.last_mut()
                    && !run.is_empty()
                {
                    let mut taken = std::mem::take(run);
                    if !engine.flush_simple_run(&mut taken) {
                        return;
                    }
                }
                if !engine.exceeded && engine.written.saturating_add(text.len()) <= engine.limit {
                    engine.out.push_str(text);
                    engine.written += text.len();
                    engine.column = to_isize(bytes.len() - last_nl_pos - 1);
                    engine.newlines = 0;
                    self.count += 1;
                    return;
                }
            }
            literal_events(text, |ev| self.ev(ev));
            return;
        }
        let width = if all_printable {
            to_isize(text.len())
        } else {
            str_length(text)
        };
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_text_one(text, width);
            return;
        }
        self.ev(Ev::Text(&[text], width));
    }

    /// Writes pre-validated printable ASCII text (every byte is in
    /// `0x20..=0x7e` or `b'\n'`) whose final line after the last `'\n'` has
    /// `last_line_len` bytes, without rescanning the text.
    ///
    /// Falls back to [`Sink::text`] if the sink is recording, has deferred
    /// breaks, active prefixes, or pending spaces/look-ahead.
    pub fn text_ascii_multiline(&mut self, text: &str, last_line_len: usize) {
        if text.is_empty() {
            return;
        }
        let bytes = text.as_bytes();
        if bytes[0] != b'\n'
            && bytes[bytes.len() - 1] != b'\n'
            && self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
            && !engine.exceeded
            && engine.stop.is_none()
            && !engine.count_only
            && engine.look.is_none()
            && engine.in_place.is_none()
            && engine
                .pending
                .iter()
                .all(|p| matches!(p, Pending::Flush(_)))
            && (engine.prefix.is_empty() || !engine.use_prefix || !engine.pending.is_empty())
            && engine.runs.last().is_some_and(|r| !r.space)
        {
            if let Some(run) = engine.runs.last_mut()
                && !run.is_empty()
            {
                let mut taken = std::mem::take(run);
                if !engine.flush_simple_run(&mut taken) {
                    return;
                }
            }
            if !engine.pending.is_empty() {
                let count = engine.pending.len();
                engine.pending.clear();
                for _ in 0..count {
                    engine.restores.push(Restore::UsePrefix(engine.use_prefix));
                    engine.use_prefix = false;
                    engine.runs.push(Run::default());
                }
            }
            if !engine.exceeded && engine.written.saturating_add(text.len()) <= engine.limit {
                engine.out.push_str(text);
                engine.written += text.len();
                engine.column = to_isize(last_line_len);
                engine.newlines = 0;
                self.count += 1;
                return;
            }
        }
        self.text(text);
    }

    /// Opens a register-local fast writer for runs of plain printable ASCII
    /// words and breakable spaces when the sink has no look-ahead buffer,
    /// deferred breaks, or stop (including under short ASCII prefixes).
    #[inline]
    pub fn try_fast_line(&mut self) -> Option<FastLine<'_>> {
        if !self.stack.is_empty() || !self.base_deferred.is_empty() {
            return None;
        }
        let Base::Layout(engine) = &mut self.base else {
            return None;
        };
        if engine.exceeded
            || engine.stop.is_some()
            || engine.count_only
            || !engine.pending.is_empty()
            || engine.look.is_some()
            || engine
                .in_place
                .is_some_and(|(_, following)| !(0..=1_000_000).contains(&following))
            || engine.column < 0
            || engine.column > 1_000_000
        {
            return None;
        }
        let prefix_len = if engine.use_prefix && !engine.prefix.is_empty() {
            if engine.prefix.len() > 64
                || !engine.prefix.bytes().all(|b| (0x20..=0x7e).contains(&b))
            {
                return None;
            }
            engine.prefix.len()
        } else {
            0
        };
        let &run = engine.runs.last()?;
        if run.cr || run.nl != 0 || run.blank.is_some() {
            return None;
        }
        let col = engine.column;
        let limit = engine.line_length.unwrap_or(isize::MAX);
        let max_left = engine.limit.saturating_sub(engine.written);
        let in_place = engine.in_place;
        Some(FastLine {
            engine,
            count: &mut self.count,
            col,
            limit,
            prefix_len,
            pending_space: run.space,
            orig_pending_space: run.space,
            in_place,
            max_left,
            written_delta: 0,
        })
    }

    /// Adds the joined parts as one literal text, as
    /// `Doc::literal_parts` does.
    pub fn text_parts(&mut self, parts: &[&str]) {
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            let mut total_len = 0usize;
            let mut all_printable = true;
            let mut has_newline = false;
            for part in parts {
                total_len += part.len();
                for &b in part.as_bytes() {
                    if !(0x20..=0x7e).contains(&b) {
                        all_printable = false;
                        if b == b'\n' {
                            has_newline = true;
                            break;
                        }
                    }
                }
                if has_newline {
                    break;
                }
            }
            if !has_newline {
                if total_len > 0 {
                    let width = if all_printable {
                        to_isize(total_len)
                    } else {
                        parts_width(parts)
                    };
                    self.count += 1;
                    engine.feed_text_parts(parts, total_len, width);
                }
                return;
            }
        }
        parts_events(parts, |ev| self.ev(ev));
    }

    /// Adds text parts without newlines whose total byte length and display
    /// width are already known (e.g. printable ASCII HTML tags and attributes).
    #[inline]
    pub fn text_parts_sized(&mut self, parts: &[&str], total_len: usize, width: usize) {
        let width = to_isize(width);
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_text_parts(parts, total_len, width);
            return;
        }
        if let Some((tape, _, deferred)) = self.stack.last_mut()
            && deferred.is_empty()
        {
            self.count += 1;
            for part in parts {
                tape.text.push_str(part);
            }
            tape.events.push(Event::Text {
                len: total_len,
                width,
            });
            return;
        }
        self.ev(Ev::Text(parts, width));
    }

    /// Adds text without newlines with the given width, as a text that
    /// `Doc::map_text` changed keeps the width of the old text. The text
    /// can be empty: an empty text with a width still moves the column.
    #[inline]
    pub fn text_sized(&mut self, text: &str, width: usize) {
        let width = to_isize(width);
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_text_one(text, width);
            return;
        }
        if let Some((tape, _, deferred)) = self.stack.last_mut()
            && deferred.is_empty()
        {
            self.count += 1;
            tape.text.push_str(text);
            tape.events.push(Event::Text {
                len: text.len(),
                width,
            });
            return;
        }
        self.ev(Ev::Text(&[text], width));
    }

    /// Adds text without newlines with the given width followed immediately by
    /// a breakable space, equivalent to calling [`Sink::text_sized`] and then
    /// [`Sink::space`].
    #[inline]
    pub fn text_sized_space(&mut self, text: &str, width: usize) {
        let width = to_isize(width);
        if self.stack.is_empty() && matches!(self.base, Base::Layout(_)) {
            if !self.base_deferred.is_empty() {
                self.flush_deferred();
            }
            if let Base::Layout(engine) = &mut self.base {
                self.count += 2;
                engine.feed_word_space(text, width);
                return;
            }
        }
        if let Some((tape, _, deferred)) = self.stack.last_mut()
            && deferred.is_empty()
        {
            self.count += 2;
            tape.text.push_str(text);
            tape.events.push(Event::Text {
                len: text.len(),
                width,
            });
            tape.events.push(Event::Break(Break::Space));
            return;
        }
        self.ev(Ev::Text(&[text], width));
        self.ev(Ev::Break(Break::Space));
    }

    /// Adds a breakable space, as `space` does.
    #[inline]
    pub fn space(&mut self) {
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_space();
            return;
        }
        if let Some((tape, _, deferred)) = self.stack.last_mut()
            && deferred.is_empty()
        {
            self.count += 1;
            tape.events.push(Event::Break(Break::Space));
            return;
        }
        self.ev(Ev::Break(Break::Space));
    }

    /// Adds a line break that has no effect at the start of a line, as
    /// `cr` does.
    #[inline]
    pub fn cr(&mut self) {
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_break(Break::Cr);
            return;
        }
        self.ev(Ev::Break(Break::Cr));
    }

    /// Adds a forced line break, as a newline in a literal text does.
    #[inline]
    pub fn newline(&mut self) {
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_break(Break::NewLine);
            return;
        }
        self.ev(Ev::Break(Break::NewLine));
    }

    /// Adds a blank line, as `blankline` does.
    #[inline]
    pub fn blankline(&mut self) {
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_break(Break::Blank(1));
            return;
        }
        self.ev(Ev::Break(Break::Blank(1)));
    }

    /// Adds `n` blank lines, as `blanklines` does.
    pub fn blanklines(&mut self, n: usize) {
        if self.stack.is_empty()
            && self.base_deferred.is_empty()
            && let Base::Layout(engine) = &mut self.base
        {
            self.count += 1;
            engine.feed_break(Break::Blank(n));
            return;
        }
        self.ev(Ev::Break(Break::Blank(n)));
    }

    /// Opens an indent of `indent` spaces, as `nest` does, up to
    /// the matching [`Sink::close`].
    pub fn open_nest(&mut self, indent: usize) {
        if self.has_deferred() {
            self.current_deferred_mut().push(Deferred::Indent(indent));
            return;
        }
        spaces(indent, |prefix| self.emit_raw(Ev::Prefix(prefix)));
    }

    /// Opens a prefix for each line, as `prefixed` does, up to the
    /// matching [`Sink::close`].
    pub fn open_prefix(&mut self, prefix: &str) {
        self.ev(Ev::Prefix(prefix));
    }

    /// Opens a region against the left margin, as `flush` does,
    /// up to the matching [`Sink::close`].
    pub fn open_flush(&mut self) {
        self.ev(Ev::Flush);
    }

    /// Closes the last open indent, prefix or flush region.
    pub fn close(&mut self) {
        self.ev(Ev::Close);
    }

    /// Adds text that is rendered only at the start of a line, as
    /// `after_break` does.
    pub fn after_break(&mut self, text: &str) {
        self.ev(Ev::AfterBreak(text));
    }

    /// Starts a recording: the events up to the matching [`Sink::end`] go
    /// to a new tape.
    pub fn begin(&mut self) {
        let tape = self.pool.pop().unwrap_or_default();
        self.stack.push((tape, self.count, Vec::new()));
    }

    /// Starts a recording with pre-allocated event and text capacities when
    /// no recycled tape is available in the pool.
    pub fn begin_with_capacity(&mut self, events: usize, text: usize) {
        let tape = self.pool.pop().unwrap_or_else(|| Tape {
            events: Vec::with_capacity(events),
            text: String::with_capacity(text),
            opens: Vec::new(),
            has_containers: false,
        });
        self.stack.push((tape, self.count, Vec::new()));
    }

    /// Returns `true` while events are going to a recording tape (either via
    /// [`Sink::begin`] or because the sink was created with [`Sink::recorder`]).
    #[inline(always)]
    pub fn is_recording(&self) -> bool {
        !self.stack.is_empty() || matches!(self.base, Base::Tape(_))
    }

    /// Ends the last recording and returns its tape.
    pub fn end(&mut self) -> Tape {
        match self.stack.pop() {
            Some((tape, count, _)) => {
                self.count = count;
                tape
            }
            None => Tape::default(),
        }
    }

    /// Gives a tape back for reuse by a later recording.
    pub fn recycle(&mut self, mut tape: Tape) {
        tape.clear();
        self.pool.push(tape);
    }

    /// Defers a [`Sink::cr`] until the first non-empty content event is written
    /// to the current target, avoiding tape recording when streaming nested
    /// containers. Pair with [`Sink::end_deferred_cr`].
    pub fn defer_cr(&mut self) -> DeferredCr {
        let mark = self.mark();
        let id = self.next_defer_id;
        self.next_defer_id += 1;
        self.current_deferred_mut().push(Deferred::Cr(id));
        DeferredCr { mark, id }
    }

    /// Finishes a [`Sink::defer_cr`] scope. Returns `true` if content was
    /// emitted (so the deferred `cr` ran) or `false` if nothing was emitted
    /// (cancelling the deferred `cr`).
    pub fn end_deferred_cr(&mut self, saved: DeferredCr) -> bool {
        if self.wrote_since(saved.mark) {
            true
        } else {
            let deferred = self.current_deferred_mut();
            if let Some(pos) = deferred
                .iter()
                .rposition(|item| matches!(item, Deferred::Cr(id) if *id == saved.id))
            {
                deferred.remove(pos);
            }
            false
        }
    }

    /// Replays the events of a tape.
    pub fn append(&mut self, tape: &Tape) {
        if tape.is_empty() {
            return;
        }
        self.flush_deferred();
        self.count += tape.events.len();
        if let Some((target, _, _)) = self.stack.last_mut() {
            target.extend(tape);
            return;
        }
        match &mut self.base {
            Base::Layout(engine) => engine.append(tape),
            Base::Tape(target) => target.extend(tape),
        }
    }

    /// Returns the current position, for [`Sink::wrote_since`].
    pub fn mark(&self) -> Mark {
        Mark(self.count)
    }

    /// Returns `true` when content came after `mark`: a text, a break or an
    /// after-break text. An indent or a flush region without content does
    /// not count, as `Doc::is_empty` does not count it.
    pub fn wrote_since(&self, mark: Mark) -> bool {
        self.count != mark.0
    }

    /// Returns `true` when the sink records events.
    pub fn is_recorder(&self) -> bool {
        matches!(self.base, Base::Tape(_))
    }

    /// Ends the layout and returns the text, or `None` when the text
    /// exceeds the byte limit or the stop ended the layout. A recorder gives the
    /// text of its tape without a limit.
    pub fn finish(mut self) -> Option<String> {
        while !self.stack.is_empty() {
            let tape = self.end();
            self.append(&tape);
        }
        match self.base {
            Base::Layout(engine) => engine.finish(),
            Base::Tape(tape) => Some(tape.render(None)),
        }
    }

    /// Returns the recorded tape of a recorder. A layout sink gives an
    /// empty tape.
    pub fn into_tape(mut self) -> Tape {
        while !self.stack.is_empty() {
            let tape = self.end();
            self.append(&tape);
        }
        match self.base {
            Base::Layout(_) => Tape::default(),
            Base::Tape(tape) => tape,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_line_rollback_after_push_space_with_utf8_and_prefix_does_not_panic() {
        let mut sink = Sink::new(Some(72), 1024);
        sink.open_prefix("  ");
        sink.text("A");
        sink.space();
        sink.text("漢");
        {
            let mut fast = sink.try_fast_line().expect("fast line active");
            let cp = fast.checkpoint();
            fast.push_space();
            assert!(fast.write_word_no_space("&"));
            fast.push_space();
            fast.rollback(cp);
        }
        sink.close();
        assert_eq!(sink.finish().as_deref(), Some("  A 漢"));
    }

    #[test]
    fn fast_line_rollback_restores_wrapped_space_even_after_later_in_place() {
        let mut sink = Sink::new(Some(10), 1024);
        sink.open_prefix("  ");
        sink.text("abcd");
        sink.space();
        sink.text("ef");
        {
            let mut fast = sink.try_fast_line().expect("fast line active");
            let cp = fast.checkpoint();
            // Triggers wrapping the checkpoint's in_place space to "\n  ".
            assert!(fast.write_word_no_space("ghijk"));
            // Opens a brand new in_place slot after the wrapped word.
            fast.push_space();
            assert!(fast.write_word_no_space("x"));
            fast.rollback(cp);
        }
        sink.close();
        assert_eq!(sink.finish().as_deref(), Some("  abcd ef"));
    }

    #[test]
    fn fast_line_col_zero_pending_space_defers_to_engine_when_wrapped() {
        let mut sink = Sink::new(Some(10), 1024);
        sink.space();
        {
            let mut fast = sink.try_fast_line().expect("fast line active");
            assert!(!fast.write_word_no_space("short"));
            assert!(!fast.write_word_space("01234567890"));
            // Fitting word + trailing space is safe at col 0.
            assert!(fast.write_word_space("ok"));
        }
        assert_eq!(sink.finish().as_deref(), Some("ok"));
    }
}
