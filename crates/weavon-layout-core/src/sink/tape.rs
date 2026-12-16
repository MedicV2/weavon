// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.

use std::time::Instant;

use super::engine::Engine;
use super::to_isize;
use crate::Stop;
use crate::width::{chars_length, str_length};

/// One decoded event yielded by [`Tape::for_each_event`].
pub enum TapeEvent<'a> {
    /// Text slice with its precomputed display width.
    Text(&'a str, isize),
    /// A breakable space.
    Space,
    /// A carriage return.
    Cr,
    /// A hard newline.
    NewLine,
    /// `n` blank lines.
    Blank(usize),
    /// Opens a prefixed block.
    Prefix(&'a str),
    /// Opens a flush block.
    Flush,
    /// Text emitted only after a break.
    AfterBreak(&'a str),
    /// Closes the most recent open block.
    Close,
}

/// A break item: the items that `normalize` joins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Break {
    Space,
    Cr,
    NewLine,
    Blank(usize),
}

/// One recorded event. The texts of the text, prefix and after-break
/// events are in the text buffer of the tape, in event order. `end` of a
/// container is the index of its close event, or `usize::MAX` while the
/// container is open.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Event {
    Text { len: usize, width: isize },
    Break(Break),
    Prefix { len: usize, end: usize },
    Flush { end: usize },
    Close,
    AfterBreak { len: usize },
}

/// An event with borrowed text. A text is the joined parts, with the
/// width of the joined text.
#[derive(Clone, Copy)]
pub(super) enum Ev<'a> {
    Text(&'a [&'a str], isize),
    Break(Break),
    Prefix(&'a str),
    Flush,
    Close,
    AfterBreak(&'a str),
    /// The end of the root level.
    End,
}

/// A recorded part of a layout: the events in two flat buffers.
///
/// A tape has no container without content, so [`Tape::is_empty`] gives
/// the result of `Doc::is_empty` for the same document.
#[derive(Debug, Clone, Default)]
pub struct Tape {
    pub(super) events: Vec<Event>,
    pub(super) text: String,
    /// The indexes of the open containers.
    pub(super) opens: Vec<usize>,
    /// `true` when an event opened a container, so that an append must
    /// move the indexes of the containers. Without containers an append is
    /// one copy.
    pub(super) has_containers: bool,
}

impl PartialEq for Tape {
    fn eq(&self, other: &Tape) -> bool {
        self.events == other.events && self.text == other.text
    }
}

impl Tape {
    /// Returns `true` when the tape has no event, as an empty document.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Returns the number of recorded events in this tape.
    pub fn event_len(&self) -> usize {
        self.events.len()
    }

    /// Returns the byte length of the recorded text buffer.
    pub fn text_len(&self) -> usize {
        self.text.len()
    }

    /// Removes all events and keeps the memory.
    pub fn clear(&mut self) {
        self.events.clear();
        self.text.clear();
        self.opens.clear();
        self.has_containers = false;
    }

    /// Returns the bytes of memory that the tape keeps.
    pub fn capacity(&self) -> usize {
        self.events.capacity() * std::mem::size_of::<Event>()
            + self.text.capacity()
            + self.opens.capacity() * std::mem::size_of::<usize>()
    }

    /// Adds literal text, as [`Sink::text`](super::Sink::text) does.
    pub fn text(&mut self, text: &str) {
        literal_events(text, |ev| self.push(ev));
    }

    /// Adds the joined parts as one literal text, as
    /// [`Sink::text_parts`](super::Sink::text_parts) does.
    pub fn text_parts(&mut self, parts: &[&str]) {
        parts_events(parts, |ev| self.push(ev));
    }

    /// Adds text without newlines that has the display width `width`.
    pub fn text_with_width(&mut self, text: &str, width: isize) {
        self.push_text(&[text], width);
    }

    /// Adds a breakable space, as [`Sink::space`](super::Sink::space) does.
    pub fn space(&mut self) {
        self.push(Ev::Break(Break::Space));
    }

    /// Adds a carriage return, as [`Sink::cr`](super::Sink::cr) does.
    pub fn cr(&mut self) {
        self.push(Ev::Break(Break::Cr));
    }

    /// Adds a newline, as [`Sink::newline`](super::Sink::newline) does.
    pub fn newline(&mut self) {
        self.push(Ev::Break(Break::NewLine));
    }

    /// Removes a newline or a carriage return at the end, outside each
    /// container, as `remove_final_newline` does for a document.
    pub fn remove_final_newline(&mut self) {
        if self.opens.is_empty()
            && let Some(Event::Break(Break::Cr | Break::NewLine)) = self.events.last()
        {
            self.events.pop();
        }
    }

    /// Adds `n` blank lines, as [`Sink::blanklines`](super::Sink::blanklines) does.
    pub fn blanklines(&mut self, n: usize) {
        self.push(Ev::Break(Break::Blank(n)));
    }

    /// Opens an indent of `indent` spaces, as [`Sink::open_nest`](super::Sink::open_nest) does.
    pub fn open_nest(&mut self, indent: usize) {
        spaces(indent, |prefix| self.push(Ev::Prefix(prefix)));
    }

    /// Opens a region with each line prefixed by `prefix`, as
    /// [`Sink::open_prefix`](super::Sink::open_prefix) does.
    pub fn open_prefix(&mut self, prefix: &str) {
        self.push(Ev::Prefix(prefix));
    }

    /// Opens a flush region, as [`Sink::open_flush`](super::Sink::open_flush) does.
    pub fn open_flush(&mut self) {
        self.push(Ev::Flush);
    }

    /// Closes the last open container, as [`Sink::close`](super::Sink::close) does.
    pub fn close(&mut self) {
        self.push(Ev::Close);
    }

    /// Adds after-break text, as [`Sink::after_break`](super::Sink::after_break) does.
    pub fn after_break(&mut self, text: &str) {
        self.push(Ev::AfterBreak(text));
    }

    /// Appends the events of another tape.
    pub fn append(&mut self, other: &Tape) {
        self.extend(other);
    }

    fn push_text(&mut self, parts: &[&str], width: isize) {
        let start = self.text.len();
        for part in parts {
            self.text.push_str(part);
        }
        let len = self.text.len() - start;
        self.events.push(Event::Text { len, width });
    }

    pub(super) fn push(&mut self, ev: Ev<'_>) {
        match ev {
            Ev::Text(parts, width) => self.push_text(parts, width),
            Ev::Break(kind) => self.events.push(Event::Break(kind)),
            Ev::Prefix(prefix) => {
                self.has_containers = true;
                self.text.push_str(prefix);
                self.opens.push(self.events.len());
                self.events.push(Event::Prefix {
                    len: prefix.len(),
                    end: usize::MAX,
                });
            }
            Ev::Flush => {
                self.has_containers = true;
                self.opens.push(self.events.len());
                self.events.push(Event::Flush { end: usize::MAX });
            }
            // A container without content is no item: it goes away.
            Ev::Close => match self.events.last().copied() {
                Some(Event::Prefix {
                    len,
                    end: usize::MAX,
                }) => {
                    self.text.truncate(self.text.len() - len);
                    self.events.pop();
                    self.opens.pop();
                }
                Some(Event::Flush { end: usize::MAX }) => {
                    self.events.pop();
                    self.opens.pop();
                }
                _ => {
                    let close = self.events.len();
                    if let Some(open) = self.opens.pop()
                        && let Some(Event::Prefix { end, .. } | Event::Flush { end }) =
                            self.events.get_mut(open)
                    {
                        *end = close;
                    }
                    self.events.push(Event::Close);
                }
            },
            Ev::AfterBreak(text) => {
                self.text.push_str(text);
                self.events.push(Event::AfterBreak { len: text.len() });
            }
            Ev::End => {}
        }
    }

    /// Appends the events of `other`.
    pub(super) fn extend(&mut self, other: &Tape) {
        let base = self.events.len();
        self.text.push_str(&other.text);
        if !other.has_containers {
            self.events.extend_from_slice(&other.events);
            return;
        }
        self.has_containers = true;
        self.events
            .extend(other.events.iter().map(|event| match *event {
                Event::Prefix { len, end } if end != usize::MAX => Event::Prefix {
                    len,
                    end: end + base,
                },
                Event::Flush { end } if end != usize::MAX => Event::Flush { end: end + base },
                event => event,
            }));
        self.opens
            .extend(other.opens.iter().map(|open| open + base));
    }

    pub(super) fn text_width(&self, index: usize) -> isize {
        match self.events.get(index) {
            Some(Event::Text { width, .. }) => *width,
            _ => 0,
        }
    }

    /// The width of the items from `index` up to the next break of the
    /// same level, as the look-ahead of a breakable space in `render`
    /// adds it up. A container is an item of width 0, so the walk skips
    /// to its close event.
    pub(super) fn following(&self, mut index: usize) -> isize {
        let mut depth = 0usize;
        let mut sum = 0isize;
        while let Some(event) = self.events.get(index) {
            match *event {
                Event::Text { width, .. } if depth == 0 => sum = sum.wrapping_add(width),
                Event::Break(_) if depth == 0 => break,
                Event::Close if depth == 0 => break,
                Event::Close => depth -= 1,
                Event::Prefix { end, .. } | Event::Flush { end } => {
                    if depth == 0 && end != usize::MAX {
                        index = end;
                    } else {
                        depth += 1;
                    }
                }
                Event::Text { .. } | Event::Break(_) | Event::AfterBreak { .. } => {}
            }
            index += 1;
        }
        sum
    }

    /// Returns the number of lines of the tape rendered without wrapping,
    /// as `Doc::height` does.
    pub fn height(&self) -> usize {
        let mut engine = Engine::new(None, usize::MAX, None, true);
        engine.run(self);
        engine.step(Ev::End, None);
        engine.lines + 1
    }

    /// Renders the tape as plain text. A width of `None` disables line
    /// wrapping. The result is the result of `Doc::render`.
    pub fn render(&self, width: Option<usize>) -> String {
        self.render_limited_until(width, usize::MAX, None)
            .unwrap_or_default()
    }

    /// Renders plain text within a byte limit and an optional deadline, as
    /// `Doc::render_limited_until` does.
    pub fn render_limited_until(
        &self,
        width: Option<usize>,
        max_bytes: usize,
        deadline: Option<Instant>,
    ) -> Option<String> {
        self.render_limited_with_stop(width, max_bytes, deadline.map(Stop::at))
    }

    /// Renders plain text within a byte limit, and stops when `stop` ends
    /// the layout.
    pub fn render_limited_with_stop(
        &self,
        width: Option<usize>,
        max_bytes: usize,
        stop: Option<Stop>,
    ) -> Option<String> {
        let mut engine = Engine::new(width, max_bytes, stop, false);
        engine.run(self);
        engine.finish()
    }

    /// Visits each recorded event of this tape in order.
    pub fn for_each_event(&self, mut visit: impl FnMut(TapeEvent<'_>)) {
        let mut cursor = Cursor::default();
        for index in 0..self.events.len() {
            let start = cursor.text;
            let (ev, _) = cursor.next(self, index);
            match ev {
                None => {
                    let text = self.text.get(start..cursor.text).unwrap_or_default();
                    visit(TapeEvent::Text(text, self.text_width(index)));
                }
                Some(Ev::Break(Break::Space)) => visit(TapeEvent::Space),
                Some(Ev::Break(Break::Cr)) => visit(TapeEvent::Cr),
                Some(Ev::Break(Break::NewLine)) => visit(TapeEvent::NewLine),
                Some(Ev::Break(Break::Blank(n))) => visit(TapeEvent::Blank(n)),
                Some(Ev::Prefix(prefix)) => visit(TapeEvent::Prefix(prefix)),
                Some(Ev::Flush) => visit(TapeEvent::Flush),
                Some(Ev::AfterBreak(text)) => visit(TapeEvent::AfterBreak(text)),
                Some(Ev::Close) => visit(TapeEvent::Close),
                Some(Ev::Text(..) | Ev::End) => {}
            }
        }
    }
}

/// The read position in the text buffer of a tape.
#[derive(Default)]
pub(super) struct Cursor {
    text: usize,
}

impl Cursor {
    /// Returns the event at `index`. A text event gives `None` and its
    /// text as one part.
    pub(super) fn next<'t>(
        &mut self,
        tape: &'t Tape,
        index: usize,
    ) -> (Option<Ev<'t>>, [&'t str; 1]) {
        let mut take = |len: usize| {
            let start = self.text;
            self.text += len;
            tape.text.get(start..self.text).unwrap_or_default()
        };
        match tape.events.get(index).copied() {
            Some(Event::Text { len, .. }) => (None, [take(len)]),
            Some(Event::Break(kind)) => (Some(Ev::Break(kind)), [""]),
            Some(Event::Prefix { len, .. }) => (Some(Ev::Prefix(take(len))), [""]),
            Some(Event::Flush { .. }) => (Some(Ev::Flush), [""]),
            Some(Event::Close) => (Some(Ev::Close), [""]),
            Some(Event::AfterBreak { len }) => (Some(Ev::AfterBreak(take(len))), [""]),
            None => (Some(Ev::End), [""]),
        }
    }
}

/// Sends the events of a literal text: each newline is a forced line break.
pub(super) fn literal_events(text: &str, mut f: impl FnMut(Ev<'_>)) {
    if !text.contains('\n') {
        if !text.is_empty() {
            f(Ev::Text(&[text], str_length(text)));
        }
        return;
    }
    for (index, piece) in text.split('\n').enumerate() {
        if index > 0 {
            f(Ev::Break(Break::NewLine));
        }
        if !piece.is_empty() {
            f(Ev::Text(&[piece], str_length(piece)));
        }
    }
}

/// Sends the events of the joined parts as one literal text.
pub(super) fn parts_events(parts: &[&str], mut f: impl FnMut(Ev<'_>)) {
    if parts.iter().any(|part| part.contains('\n')) {
        literal_events(&parts.concat(), f);
    } else if parts.iter().any(|part| !part.is_empty()) {
        f(Ev::Text(parts, parts_width(parts)));
    }
}

/// The prefix of `indent` spaces, without an allocation for a small indent.
pub(super) fn spaces(indent: usize, f: impl FnOnce(&str)) {
    const SPACES: &str = "                                ";
    match SPACES.get(..indent) {
        Some(spaces) => f(spaces),
        None => f(&" ".repeat(indent)),
    }
}

/// The width of the joined parts, as `str_length` of the joined text.
pub(super) fn parts_width(parts: &[&str]) -> isize {
    match parts {
        [one] => str_length(one),
        _ if parts
            .iter()
            .all(|part| part.bytes().all(|byte| matches!(byte, b' '..=b'~'))) =>
        {
            to_isize(parts.iter().map(|part| part.len()).sum())
        }
        _ => chars_length(parts.iter().flat_map(|part| part.chars())),
    }
}
