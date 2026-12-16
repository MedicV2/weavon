// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.

use super::tape::{Break, Cursor, Ev, Event, Tape};
use super::to_isize;
use crate::Stop;
use crate::width::{is_space, str_length};

/// The pending breaks of one level, joined as `normalize` joins them. The
/// joined items are in the order: a carriage return, `nl` newlines, a
/// blank line. A breakable space is only ever alone.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Run {
    pub(super) space: bool,
    pub(super) cr: bool,
    pub(super) nl: usize,
    pub(super) blank: Option<usize>,
}

impl Run {
    pub(super) fn is_empty(&self) -> bool {
        !self.space && !self.cr && self.nl == 0 && self.blank.is_none()
    }

    /// Joins `next` to the last item, as `join` of the render module does.
    pub(super) fn push(&mut self, next: Break) {
        if self.space {
            // A breakable space joins into any next break.
            *self = Run::default();
        }
        if let Some(m) = self.blank {
            if let Break::Blank(n) = next {
                self.blank = Some(m.max(n));
            }
            return;
        }
        match next {
            Break::Space if self.is_empty() => self.space = true,
            Break::Cr if self.is_empty() => self.cr = true,
            Break::Space | Break::Cr => {}
            Break::NewLine => self.nl += 1,
            Break::Blank(n) => {
                // A blank line takes the place of the last newline or
                // carriage return.
                if self.nl > 0 {
                    self.nl -= 1;
                } else {
                    self.cr = false;
                }
                self.blank = Some(n);
            }
        }
    }
}

/// What a level restores when it ends.
pub(super) enum Restore {
    Prefix {
        len: usize,
        width: isize,
        trimmed: usize,
        owned: usize,
    },
    UsePrefix(bool),
}

/// A container that has no content yet, with the index of its event in
/// the replayed tape.
#[derive(Clone, Copy)]
pub(super) enum Pending {
    /// The prefix is `pending_text[start..end]`.
    Prefix(usize, usize, usize),
    Flush(usize),
}

impl Pending {
    fn index(self) -> usize {
        match self {
            Pending::Prefix(_, _, index) | Pending::Flush(index) => index,
        }
    }
}

/// The look-ahead after a breakable space of the current level, while the
/// events arrive one by one.
#[derive(Clone, Copy)]
pub(super) struct Look {
    /// The width of the items of the level after the space.
    pub(super) following: isize,
    /// The containers that are open in the buffer.
    pub(super) depth: usize,
    /// `true` while every buffered event is a top-level `Ev::Text`.
    pub(super) all_text: bool,
    /// `true` once at least one `Ev::Text` has been buffered while `all_text`.
    pub(super) has_text: bool,
}

/// What ends a look-ahead: the event that the engine executes after the
/// replay of the buffer.
#[derive(Clone, Copy)]
pub(super) enum Term {
    Break(Break),
    Close,
    End,
}

impl Term {
    pub(super) fn as_ev(self) -> Ev<'static> {
        match self {
            Term::Break(kind) => Ev::Break(kind),
            Term::Close => Ev::Close,
            Term::End => Ev::End,
        }
    }
}

/// A replayed tape and the position of the current event in it. In a
/// replay the look-ahead of a breakable space reads the tape.
type Source<'t> = Option<(&'t Tape, usize)>;

/// The layout state. The fields follow the state of the render module.
pub(super) struct Engine {
    pub(super) out: String,
    /// `true` to count the lines only, for [`Tape::height`].
    pub(super) count_only: bool,
    pub(super) lines: usize,
    pub(super) written: usize,
    pub(super) limit: usize,
    pub(super) exceeded: bool,
    pub(super) stop: Option<Stop>,
    pub(super) line_length: Option<isize>,
    pub(super) column: isize,
    pub(super) newlines: usize,
    pub(super) prefix: String,
    pub(super) prefix_width: isize,
    prefix_trimmed: usize,
    pub(super) use_prefix: bool,
    /// The bytes of the joined prefixes, which count against the limit.
    prefix_owned: usize,
    /// The pending breaks of each open level; the first is the root.
    pub(super) runs: Vec<Run>,
    pub(super) restores: Vec<Restore>,
    pub(super) pending: Vec<Pending>,
    pending_text: String,
    pub(super) look: Option<Look>,
    /// Optimistic in-place look-ahead for a breakable space when `self.prefix`
    /// is empty and `self.column > 0`: `(space_byte_offset_in_out, following_width)`.
    /// A `' '` is already written at `space_byte_offset_in_out` followed directly
    /// by the run's text; if the run crosses `line_length`, that single byte is
    /// replaced with `'\n'` in place.
    pub(super) in_place: Option<(usize, isize)>,
    /// The events of the current look-ahead.
    pub(super) buffer: Tape,
    /// The event that ended the look-ahead, which follows the buffer, together
    /// with the total width when every buffered event is a top-level `Ev::Text`.
    pub(super) term: Option<(Term, Option<isize>)>,
}

impl Engine {
    pub(super) fn new(
        width: Option<usize>,
        max_bytes: usize,
        stop: Option<Stop>,
        count_only: bool,
    ) -> Engine {
        Engine {
            out: String::new(),
            count_only,
            lines: 0,
            written: 0,
            limit: max_bytes,
            exceeded: false,
            stop,
            line_length: width.map(to_isize),
            column: 0,
            newlines: 2,
            prefix: String::new(),
            prefix_width: 0,
            prefix_trimmed: 0,
            use_prefix: true,
            prefix_owned: 0,
            runs: vec![Run::default()],
            restores: Vec::new(),
            pending: Vec::new(),
            pending_text: String::new(),
            look: None,
            in_place: None,
            buffer: Tape::default(),
            term: None,
        }
    }

    pub(super) fn finish(mut self) -> Option<String> {
        self.feed(Ev::End);
        (!self.exceeded).then_some(self.out)
    }

    /// Takes in the events of a tape one by one.
    pub(super) fn append(&mut self, tape: &Tape) {
        if !tape.has_containers {
            let events = &tape.events;
            let mut text_pos = 0usize;
            let mut idx = 0usize;
            while idx < events.len() {
                if self.exceeded {
                    return;
                }
                match events[idx] {
                    Event::Text { len, width } => {
                        let s = tape.text.get(text_pos..text_pos + len).unwrap_or("");
                        text_pos += len;
                        if matches!(events.get(idx + 1), Some(Event::Break(Break::Space))) {
                            self.feed_word_space(s, width);
                            idx += 2;
                            continue;
                        }
                        self.feed_text_one(s, width);
                    }
                    Event::Break(Break::Space) => self.feed_space(),
                    Event::Break(kind) => self.feed_break(kind),
                    Event::AfterBreak { len } => {
                        let s = tape.text.get(text_pos..text_pos + len).unwrap_or("");
                        text_pos += len;
                        self.feed(Ev::AfterBreak(s));
                    }
                    _ => {}
                }
                idx += 1;
            }
            return;
        }
        let mut cursor = Cursor::default();
        for index in 0..tape.events.len() {
            if self.exceeded {
                return;
            }
            match cursor.next(tape, index) {
                (Some(ev), _) => self.feed(ev),
                (None, parts) => self.feed(Ev::Text(&parts, tape.text_width(index))),
            }
        }
    }

    /// Lays out a whole tape. Each look-ahead reads the tape, so nothing
    /// goes to the buffer.
    pub(super) fn run(&mut self, tape: &Tape) {
        let mut cursor = Cursor::default();
        for index in 0..tape.events.len() {
            if self.exceeded {
                return;
            }
            let source = Some((tape, index));
            match cursor.next(tape, index) {
                (Some(ev), _) => self.step(ev, source),
                (None, parts) => self.step(Ev::Text(&parts, tape.text_width(index)), source),
            }
        }
    }

    fn stopped(&mut self) -> bool {
        self.stop.as_mut().is_some_and(Stop::step)
    }

    /// Executes or buffers one event.
    pub(super) fn step(&mut self, ev: Ev<'_>, source: Source<'_>) {
        if self.exceeded {
            return;
        }
        if self.stopped() {
            self.exceeded = true;
            return;
        }
        if self.in_place.is_some() {
            match ev {
                Ev::Break(_) | Ev::Close | Ev::End => self.commit_in_place(),
                Ev::Text(..) | Ev::Prefix(_) | Ev::Flush | Ev::AfterBreak(_) => {
                    self.materialize_in_place();
                }
            }
        }
        if self.look.is_some() {
            self.buffered(ev);
            return;
        }
        let index = source.map_or(usize::MAX, |(_, index)| index);
        match ev {
            Ev::Prefix(prefix) => {
                let start = self.pending_text.len();
                self.pending_text.push_str(prefix);
                self.pending
                    .push(Pending::Prefix(start, self.pending_text.len(), index));
            }
            Ev::Flush => self.pending.push(Pending::Flush(index)),
            // Empty after-break text is no item.
            Ev::AfterBreak("") => {}
            Ev::Close => match self.pending.pop() {
                Some(Pending::Prefix(start, _, _)) => self.pending_text.truncate(start),
                Some(Pending::Flush(_)) => {}
                None => self.close_level(),
            },
            Ev::End => {
                let run = self.runs.pop().unwrap_or_default();
                self.execute(run, true);
            }
            Ev::Text(..) | Ev::Break(_) | Ev::AfterBreak(_) => {
                self.open_pending(source.map(|(tape, _)| tape));
                if self.look.is_some() {
                    self.buffered(ev);
                    return;
                }
                match ev {
                    Ev::Break(kind) => {
                        if let Some(run) = self.runs.last_mut() {
                            run.push(kind);
                        }
                    }
                    Ev::Text(parts, width) => {
                        self.item_start(source);
                        if self.look.is_some() {
                            self.buffered(ev);
                            return;
                        }
                        self.out_text(width, parts);
                    }
                    Ev::AfterBreak(text) => {
                        self.item_start(source);
                        if self.look.is_some() {
                            self.buffered(ev);
                            return;
                        }
                        self.after_break(text);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Keeps an event of a look-ahead. An event that ends the look-ahead
    /// decides the breakable space and becomes the pending terminator.
    fn buffered(&mut self, ev: Ev<'_>) {
        let Some(look) = self.look.as_mut() else {
            return;
        };
        let was_all_text = look.all_text;
        let prev_following = look.following;
        let had_text = look.has_text;
        let term = match ev {
            Ev::Prefix(_) | Ev::Flush => {
                look.depth += 1;
                look.all_text = false;
                None
            }
            Ev::Close if look.depth > 0 => {
                look.depth -= 1;
                look.all_text = false;
                None
            }
            Ev::Close => Some(Term::Close),
            Ev::End => Some(Term::End),
            Ev::Break(kind) if look.depth == 0 => Some(Term::Break(kind)),
            Ev::Text(_, width) if look.depth == 0 => {
                look.following = look.following.wrapping_add(width);
                look.has_text = true;
                None
            }
            Ev::Text(..) | Ev::Break(_) | Ev::AfterBreak(_) => {
                look.all_text = false;
                None
            }
        };
        let now_all_text = look.all_text;
        match term {
            None => {
                if now_all_text && self.stop.is_none() && !self.count_only {
                    if let Ev::Text(parts, _) = ev {
                        for part in parts {
                            self.buffer.text.push_str(part);
                        }
                    }
                } else {
                    if was_all_text && !now_all_text && had_text && self.buffer.events.is_empty() {
                        let len = self.buffer.text.len();
                        self.buffer.events.push(Event::Text {
                            len,
                            width: prev_following,
                        });
                    }
                    self.buffer.push(ev);
                }
            }
            Some(term) => {
                let (following, fast_width) = match self.look.take() {
                    Some(look) => (
                        look.following,
                        (look.all_text && (look.has_text || !self.buffer.events.is_empty()))
                            .then_some(look.following),
                    ),
                    None => (0, None),
                };
                self.space(following);
                self.term = Some((term, fast_width));
            }
        }
    }

    /// Lays out a breakable space before items of width `following`.
    fn space(&mut self, following: isize) {
        match self.line_length {
            Some(limit) if self.column.wrapping_add(1).wrapping_add(following) > limit => {
                self.newline();
            }
            _ => {
                if self.column > 0 {
                    self.out_text(1, &[" "]);
                }
            }
        }
    }

    /// Opens the containers that wait for content. Each container is an
    /// item of its parent level.
    fn open_pending(&mut self, tape: Option<&Tape>) {
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        for (index, open) in pending.iter().enumerate() {
            self.item_start(tape.map(|tape| (tape, open.index())));
            if self.look.is_some() {
                // The look-ahead keeps the containers in its buffer.
                for open in &pending[index..] {
                    if let Some(look) = self.look.as_mut() {
                        look.depth += 1;
                        look.all_text = false;
                    }
                    match *open {
                        Pending::Prefix(start, end, _) => {
                            let prefix = self.pending_text.get(start..end).unwrap_or_default();
                            self.buffer.push(Ev::Prefix(prefix));
                        }
                        Pending::Flush(_) => self.buffer.push(Ev::Flush),
                    }
                }
                break;
            }
            match *open {
                Pending::Prefix(start, end, _) => {
                    let text = std::mem::take(&mut self.pending_text);
                    self.open_prefix(text.get(start..end).unwrap_or_default());
                    self.pending_text = text;
                }
                Pending::Flush(_) => {
                    self.restores.push(Restore::UsePrefix(self.use_prefix));
                    self.use_prefix = false;
                    self.runs.push(Run::default());
                }
            }
            if self.exceeded {
                break;
            }
        }
        self.pending = pending;
        self.pending.clear();
        self.pending_text.clear();
    }

    fn open_prefix(&mut self, prefix: &str) {
        let joined = !self.prefix.is_empty();
        if joined {
            let len = self.prefix.len().saturating_add(prefix.len());
            if !self.fits(self.prefix_owned.saturating_add(len)) {
                return;
            }
        }
        self.restores.push(Restore::Prefix {
            len: self.prefix.len(),
            width: self.prefix_width,
            trimmed: self.prefix_trimmed,
            owned: if joined {
                self.prefix.len() + prefix.len()
            } else {
                0
            },
        });
        self.prefix.push_str(prefix);
        if joined {
            self.prefix_owned += self.prefix.len();
        }
        self.prefix_width = str_length(&self.prefix);
        self.prefix_trimmed = self.prefix.trim_end_matches(is_space).len();
        self.runs.push(Run::default());
    }

    fn close_level(&mut self) {
        let run = self.runs.pop().unwrap_or_default();
        self.execute(run, true);
        match self.restores.pop() {
            Some(Restore::Prefix {
                len,
                width,
                trimmed,
                owned,
            }) => {
                self.prefix.truncate(len);
                self.prefix_width = width;
                self.prefix_trimmed = trimmed;
                self.prefix_owned -= owned;
            }
            Some(Restore::UsePrefix(use_prefix)) => self.use_prefix = use_prefix,
            None => {}
        }
    }

    /// Executes the pending breaks of the current level before an item at
    /// `source`. A breakable space with a line width reads the items after
    /// it in the replayed tape, or starts a look-ahead.
    fn item_start(&mut self, source: Source<'_>) {
        let Some(run) = self.runs.last_mut() else {
            return;
        };
        let run = std::mem::take(run);
        if run.space {
            match (self.line_length, source) {
                (Some(_), Some((tape, index))) => self.space(tape.following(index)),
                (Some(_), None) => {
                    self.look = Some(Look {
                        following: 0,
                        depth: 0,
                        all_text: true,
                        has_text: false,
                    });
                }
                (None, _) => self.space(0),
            }
        } else if !run.is_empty() {
            self.execute(run, false);
        }
    }
    /// Executes joined breaks. At the end of a level the last break is a
    /// carriage return and a breakable space goes away, as in `normalize`.
    pub(super) fn execute(&mut self, run: Run, at_end: bool) {
        let Run {
            cr,
            mut nl,
            mut blank,
            ..
        } = run;
        let mut tail_cr = false;
        if at_end {
            if blank.is_some() {
                blank = None;
                tail_cr = true;
            } else if nl > 0 {
                nl -= 1;
                tail_cr = true;
            }
        }
        if cr && self.newlines == 0 {
            self.newline();
        }
        for _ in 0..nl {
            if self.exceeded {
                return;
            }
            self.newline();
        }
        if let Some(num) = blank {
            let num = to_isize(num);
            let newlines = to_isize(self.newlines);
            if newlines <= num {
                let count = 1isize.wrapping_add(num).wrapping_sub(newlines);
                for _ in 0..count {
                    if self.exceeded {
                        return;
                    }
                    self.newline();
                }
            }
        }
        if tail_cr && self.newlines == 0 {
            self.newline();
        }
    }

    pub(super) fn fits(&mut self, bytes: usize) -> bool {
        if bytes > self.limit.saturating_sub(self.written) {
            self.exceeded = true;
        }
        !self.exceeded
    }

    fn emit(&mut self, text: &str) {
        if self.exceeded {
            return;
        }
        if text.len() > self.limit.saturating_sub(self.written) {
            self.exceeded = true;
            return;
        }
        self.written += text.len();
        if self.count_only {
            self.lines += text.bytes().filter(|&byte| byte == b'\n').count();
        } else {
            self.out.push_str(text);
        }
    }

    pub(super) fn newline(&mut self) {
        if self.column == 0 && self.use_prefix && !self.prefix.is_empty() {
            let len = self.prefix_trimmed;
            if !self.fits(len.saturating_add(1)) {
                return;
            }
            let prefix = std::mem::take(&mut self.prefix);
            self.emit(prefix.get(..len).unwrap_or_default());
            self.prefix = prefix;
        }
        self.emit("\n");
        self.column = 0;
        self.newlines += 1;
    }

    fn out_text(&mut self, width: isize, parts: &[&str]) {
        let prefix_len = if self.column == 0 && self.use_prefix {
            self.prefix.len()
        } else {
            0
        };
        let len = parts
            .iter()
            .fold(0usize, |sum, part| sum.saturating_add(part.len()));
        if !self.fits(prefix_len.saturating_add(len)) {
            return;
        }
        if self.column == 0 && prefix_len != 0 {
            let prefix = std::mem::take(&mut self.prefix);
            self.emit(&prefix);
            self.prefix = prefix;
            self.column = self.prefix_width.wrapping_add(width);
        } else {
            self.column = self.column.wrapping_add(width);
        }
        for part in parts {
            self.emit(part);
        }
        self.newlines = 0;
    }

    fn after_break(&mut self, text: &str) {
        if self.newlines == 0 {
            return;
        }
        for (index, piece) in text.split('\n').enumerate() {
            if index > 0 {
                self.newline();
            }
            if !piece.is_empty() {
                self.out_text(str_length(piece), &[piece]);
            }
        }
    }
}
