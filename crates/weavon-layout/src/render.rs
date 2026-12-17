// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.
//! The layout engine: it flattens a [`Doc`] into a list of items and lays
//! the items out into lines.

use std::borrow::Cow;

use weavon_layout_core::Stop;

use crate::style::Font;
use crate::width::{char_width, chars_length, is_space, str_length};
use crate::{Doc, Node};

mod flatten;

use flatten::{Flat, dispose, flatten, join_breaks, normalize, trim_list_end};

/// A run of output text with one font and one link target.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Attr {
    pub(crate) link: Option<String>,
    pub(crate) font: Font,
    pub(crate) text: String,
}

impl Attr {
    fn plain(text: String) -> Attr {
        Attr {
            link: None,
            font: Font::default(),
            text,
        }
    }
}

/// One output line of a block.
pub(crate) type Line = Vec<Attr>;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlockLine {
    pub(crate) spaces: isize,
    pub(crate) line: Line,
}

pub(crate) fn line_length(line: &[Attr]) -> isize {
    chars_length(line.iter().flat_map(|attr| attr.text.chars()))
}

fn line_starts_blank(line: &[Attr]) -> bool {
    line.iter()
        .flat_map(|attr| attr.text.chars())
        .next()
        .is_some_and(is_space)
}

fn text_starts_blank(text: &str) -> bool {
    text.chars().next().is_some_and(is_space)
}

struct Prefix<'a> {
    text: Cow<'a, str>,
    trimmed_len: usize,
    length: isize,
}

impl<'a> Prefix<'a> {
    fn new(text: impl Into<Cow<'a, str>>) -> Self {
        let text = text.into();
        let length = if text.as_bytes().iter().all(|&byte| byte == b' ') {
            to_isize(text.len())
        } else {
            str_length(&text)
        };
        let trimmed_len = text.trim_end_matches(is_space).len();
        Self {
            text,
            trimmed_len,
            length,
        }
    }

    fn owned_bytes(&self) -> usize {
        match &self.text {
            Cow::Owned(text) => text.len(),
            Cow::Borrowed(_) => 0,
        }
    }
}

struct State<'a> {
    output: Vec<Attr>,
    remaining_bytes: Option<usize>,
    limit_exceeded: bool,
    prefix: Prefix<'a>,
    prefix_bytes: usize,
    use_prefix: bool,
    line_length: Option<isize>,
    column: isize,
    newlines: usize,
    fonts: Vec<Font>,
    link: Option<&'a str>,
    written: usize,
}

impl<'a> State<'a> {
    fn font(&self) -> Font {
        self.fonts.last().copied().unwrap_or_default()
    }

    fn fits(&mut self, bytes: usize) -> bool {
        if self.remaining_bytes.is_some_and(|limit| bytes > limit) {
            self.limit_exceeded = true;
        }
        !self.limit_exceeded
    }

    fn push(&mut self, attr: Attr) {
        if self.reserve(attr.text.len()) {
            if let Some(last) = self.mergeable(attr.font, attr.link.as_deref()) {
                last.text.push_str(&attr.text);
            } else {
                self.output.push(attr);
            }
        }
    }

    /// Appends text without an allocation when the last run has the same
    /// font and link.
    fn push_str(&mut self, text: &str, font: Font, link: Option<&str>) {
        if self.reserve(text.len()) {
            if let Some(last) = self.mergeable(font, link) {
                last.text.push_str(text);
            } else {
                self.output.push(Attr {
                    link: link.map(str::to_owned),
                    font,
                    text: text.to_owned(),
                });
            }
        }
    }

    /// Takes `bytes` from the byte limit. Returns `true` when there is text
    /// to append and it fits.
    fn reserve(&mut self, bytes: usize) -> bool {
        if let Some(remaining) = &mut self.remaining_bytes {
            let Some(left) = remaining.checked_sub(bytes) else {
                self.limit_exceeded = true;
                return false;
            };
            *remaining = left;
        }
        self.written += bytes;
        bytes > 0
    }

    fn mergeable(&mut self, font: Font, link: Option<&str>) -> Option<&mut Attr> {
        self.output
            .last_mut()
            .filter(|last| last.font == font && last.link.as_deref() == link)
    }

    fn newline(&mut self) {
        if self.column == 0 && self.use_prefix && !self.prefix.text.is_empty() {
            let len = self.prefix.trimmed_len;
            if !self.fits(len.saturating_add(1)) {
                return;
            }
            let prefix = std::mem::take(&mut self.prefix.text);
            self.push_str(&prefix[..len], Font::default(), None);
            self.prefix.text = prefix;
        }
        self.push_str("\n", Font::default(), None);
        self.column = 0;
        self.newlines += 1;
    }

    fn current_prefix(&self) -> &str {
        if self.use_prefix {
            &self.prefix.text
        } else {
            ""
        }
    }

    fn out_text(&mut self, width: isize, text: &str) {
        let font = self.font();
        let prefix_len = if self.column == 0 {
            self.current_prefix().len()
        } else {
            0
        };
        if !self.fits(prefix_len.saturating_add(text.len())) {
            return;
        }
        let link = self.link;
        if self.column == 0 && !(prefix_len == 0 && font == Font::default()) {
            let prefix = std::mem::take(&mut self.prefix.text);
            let used = if self.use_prefix { &prefix[..] } else { "" };
            self.push_str(used, Font::default(), None);
            self.prefix.text = prefix;
            self.push_str(text, font, link);
            self.column = self.prefix.length.wrapping_add(width);
        } else {
            self.push_str(text, font, link);
            self.column = self.column.wrapping_add(width);
        }
        self.newlines = 0;
    }

    fn out_cooked(&mut self, width: isize, line: Line) {
        if self.column == 0 && !self.current_prefix().is_empty() {
            if !self.fits(self.current_prefix().len()) {
                return;
            }
            let prefix = std::mem::take(&mut self.prefix.text);
            self.push_str(&prefix, Font::default(), None);
            self.prefix.text = prefix;
            self.column = self.prefix.length.wrapping_add(width);
        } else {
            self.column = self.column.wrapping_add(width);
        }
        for attr in line {
            self.push(attr);
        }
        self.newlines = 0;
    }

    /// Lays out the items. Each nested list is a frame on an explicit
    /// stack, so the nesting depth does not use the call stack.
    fn render_list(&mut self, items: Vec<Flat<'a>>, stop: &mut Option<Stop>) {
        let mut frames = vec![Frame {
            items,
            next: 0,
            restore: Restore::Nothing,
        }];
        while let Some(frame) = frames.last_mut() {
            if self.limit_exceeded || stopped(stop) {
                self.limit_exceeded = true;
                break;
            }
            if frame.next >= frame.items.len() {
                if let Some(done) = frames.pop() {
                    match done.restore {
                        Restore::Nothing => {}
                        Restore::Prefix(prefix) => {
                            self.prefix_bytes -= self.prefix.owned_bytes();
                            self.prefix = prefix;
                        }
                        Restore::UsePrefix(use_prefix) => self.use_prefix = use_prefix,
                    }
                }
                continue;
            }
            if let Some(child) = self.step(frame) {
                frames.push(child);
            }
        }
        for frame in frames {
            dispose(frame.items);
        }
    }

    /// Lays out the next item of `frame`. Returns a frame for the content of
    /// the item when the item has content to lay out.
    fn step(&mut self, frame: &mut Frame<'a>) -> Option<Frame<'a>> {
        let i = frame.next;
        frame.next = i + 1;
        let items = &mut frame.items;
        let item = items.get_mut(i)?;
        match item {
            Flat::Text(width, text) => {
                let (width, text) = (*width, *text);
                self.out_text(width, text);
            }
            Flat::Cooked(width, line) => {
                let width = *width;
                let line = std::mem::take(&mut **line);
                self.out_cooked(width, line);
            }
            Flat::StyleOpen(style) => {
                let font = self.font().with(*style);
                self.fonts.push(font);
            }
            Flat::StyleClose => {
                self.fonts.pop();
            }
            Flat::LinkOpen(target) => {
                if self.link.is_none() {
                    self.link = Some(*target);
                } else {
                    let mut rest = items.split_off(i + 1);
                    if let Some(close) = rest.iter().position(|x| matches!(x, Flat::LinkClose)) {
                        rest.remove(close);
                    }
                    *items = rest;
                    frame.next = 0;
                }
            }
            Flat::LinkClose => self.link = None,
            Flat::Prefixed(prefixed) => {
                let (prefix, inner) = &mut **prefixed;
                let combined = if self.prefix.text.is_empty() {
                    Cow::Borrowed(*prefix)
                } else {
                    let len = self.prefix.text.len().saturating_add(prefix.len());
                    if !self.fits(self.prefix_bytes.saturating_add(len)) {
                        return None;
                    }
                    Cow::Owned(format!("{}{prefix}", self.prefix.text))
                };
                let prefix = Prefix::new(combined);
                self.prefix_bytes += prefix.owned_bytes();
                let saved = std::mem::replace(&mut self.prefix, prefix);
                return Some(Frame::new(
                    normalize(std::mem::take(inner)),
                    Restore::Prefix(saved),
                ));
            }
            Flat::Flush(inner) => {
                let inner = std::mem::take(inner);
                let saved = self.use_prefix;
                self.use_prefix = false;
                return Some(Frame::new(normalize(inner), Restore::UsePrefix(saved)));
            }
            Flat::BeforeNonBlank(inner) => {
                let inner = std::mem::take(inner);
                let next = items.iter().skip(i + 1).find(|x| x.is_printable());
                if next.is_some_and(|x| !x.starts_blank()) {
                    return Some(Frame::new(normalize(inner), Restore::Nothing));
                }
                dispose(inner);
            }
            Flat::BlankLines(num) => {
                let num = to_isize(*num);
                let newlines = to_isize(self.newlines);
                if newlines <= num {
                    let count = 1isize.wrapping_add(num).wrapping_sub(newlines);
                    if count > 0 && self.remaining_bytes.is_some() {
                        let count = count.unsigned_abs();
                        let trimmed = if self.use_prefix {
                            self.prefix.trimmed_len
                        } else {
                            0
                        };
                        let prefixed_lines = count - usize::from(self.column != 0);
                        if !self.fits(count.saturating_add(trimmed.saturating_mul(prefixed_lines)))
                        {
                            return None;
                        }
                        if trimmed == 0 {
                            self.push(Attr::plain("\n".repeat(count)));
                            self.column = 0;
                            self.newlines += count;
                            return None;
                        }
                    }
                    for _ in 0..count {
                        self.newline();
                        if self.limit_exceeded {
                            break;
                        }
                    }
                }
            }
            Flat::CarriageReturn => {
                if self.newlines == 0 {
                    self.newline();
                }
            }
            Flat::NewLine => self.newline(),
            Flat::BreakingSpace => {
                let mut j = i + 1;
                while items
                    .get(j)
                    .is_some_and(|x| matches!(x, Flat::BreakingSpace))
                {
                    j += 1;
                }
                let following = items
                    .iter()
                    .skip(j)
                    .take_while(|x| !x.is_breakable())
                    .fold(0isize, |sum, x| sum.wrapping_add(x.offset()));
                match self.line_length {
                    Some(limit) if self.column.wrapping_add(1).wrapping_add(following) > limit => {
                        self.newline();
                    }
                    _ => {
                        if self.column > 0 {
                            self.out_text(1, " ");
                        }
                    }
                }
                frame.next = j;
            }
            Flat::AfterBreak(inner) => {
                let inner = std::mem::take(inner);
                if self.newlines > 0 {
                    return Some(Frame::new(inner, Restore::Nothing));
                }
            }
            Flat::Block(..) | Flat::VFill(..) => {
                let mut j = i + 1;
                while items.get(j).is_some_and(Flat::is_block) {
                    j += 1;
                }
                let blocks: Vec<Flat<'a>> = items.drain(i..j).collect();
                frame.next = i;
                return self.render_blocks(&blocks);
            }
        }
        None
    }

    /// Joins adjacent blocks line by line. Returns the frame that lays out
    /// the joined lines with the current column as the prefix.
    fn render_blocks(&mut self, blocks: &[Flat<'a>]) -> Option<Frame<'a>> {
        let font = self.font();
        let height = blocks
            .iter()
            .map(|b| match b {
                Flat::Block(_, lines) => lines.len(),
                _ => 1,
            })
            .max()
            .unwrap_or(0);
        if self.remaining_bytes.is_some() {
            let mut bytes = 0usize;
            for (index, block) in blocks.iter().enumerate() {
                let padding = index + 1 < blocks.len();
                let cost = match block {
                    Flat::Block(columns, lines) => {
                        let missing = height.saturating_sub(lines.len());
                        let width = usize::try_from(*columns).unwrap_or(0);
                        let pad = |n| if padding { n } else { 0 };
                        lines.iter().fold(
                            pad(width.saturating_mul(missing)),
                            |total, BlockLine { spaces: left, line }| {
                                let length = left.wrapping_add(line_length(line));
                                let spaces =
                                    usize::try_from(columns.wrapping_sub(length)).unwrap_or(0);
                                let left = usize::try_from(*left).unwrap_or(0);
                                line.iter().fold(
                                    total.saturating_add(left).saturating_add(pad(spaces)),
                                    |total, attr| total.saturating_add(attr.text.len()),
                                )
                            },
                        )
                    }
                    Flat::VFill(width, text) => {
                        let spaces = if padding {
                            usize::try_from(width.wrapping_sub(str_length(text))).unwrap_or(0)
                        } else {
                            0
                        };
                        text.len().saturating_add(spaces).saturating_mul(height)
                    }
                    _ => 0,
                };
                bytes = bytes.saturating_add(cost);
            }
            if !self.fits(bytes) {
                return None;
            }
        }
        let spec = |b: &Flat<'a>| -> BlockSpec {
            match b {
                Flat::Block(width, lines) => (
                    *width,
                    lines
                        .iter()
                        .map(
                            |BlockLine {
                                 spaces: left,
                                 line: text,
                             }| {
                                let mut line = Vec::with_capacity(text.len() + 1);
                                if *left > 0 {
                                    line.push(spaces(*left));
                                }
                                line.extend_from_slice(text);
                                (line_length(&line), line)
                            },
                        )
                        .collect(),
                ),
                Flat::VFill(width, text) => {
                    let attr = Attr {
                        link: self.link.map(str::to_owned),
                        font,
                        text: (*text).to_owned(),
                    };
                    (*width, vec![(str_length(text), vec![attr]); height])
                }
                _ => (0, Vec::new()),
            }
        };
        let mut specs = blocks.iter();
        let first = specs.next().map(spec).unwrap_or_default();
        let (_, lines) = specs.fold(first, |acc, b| merge_blocks(height, acc, spec(b)));
        let extra = self.column.wrapping_sub(self.prefix.length);
        let restore = if extra > 0 {
            let extra = extra.unsigned_abs();
            let len = self.prefix.text.len().saturating_add(extra);
            if !self.fits(self.prefix_bytes.saturating_add(len)) {
                return None;
            }
            let mut text = String::with_capacity(len);
            text.push_str(&self.prefix.text);
            text.extend(std::iter::repeat_n(' ', extra));
            let prefix = Prefix {
                text: Cow::Owned(text),
                trimmed_len: self.prefix.trimmed_len,
                length: self.column,
            };
            self.prefix_bytes += len;
            Restore::Prefix(std::mem::replace(&mut self.prefix, prefix))
        } else {
            Restore::Nothing
        };
        let mut cooked = Vec::new();
        for (_, line) in lines {
            if line.iter().all(|attr| attr.text.is_empty()) {
                continue;
            }
            if !cooked.is_empty() {
                cooked.push(Flat::CarriageReturn);
            }
            cooked.push(Flat::Cooked(line_length(&line), Box::new(line)));
        }
        Some(Frame::new(cooked, restore))
    }
}

/// What to reset when a frame ends.
enum Restore<'a> {
    Nothing,
    Prefix(Prefix<'a>),
    UsePrefix(bool),
}

/// A list of items that the layout engine works through.
struct Frame<'a> {
    items: Vec<Flat<'a>>,
    next: usize,
    restore: Restore<'a>,
}

impl<'a> Frame<'a> {
    fn new(items: Vec<Flat<'a>>, restore: Restore<'a>) -> Frame<'a> {
        Frame {
            items,
            next: 0,
            restore,
        }
    }
}

fn to_isize(n: usize) -> isize {
    isize::try_from(n).unwrap_or(isize::MAX)
}

type BlockSpec = (isize, Vec<(isize, Line)>);

fn spaces(count: isize) -> Attr {
    Attr::plain(" ".repeat(usize::try_from(count).unwrap_or(0)))
}

fn merge_blocks(height: usize, first: BlockSpec, second: BlockSpec) -> BlockSpec {
    let (w1, mut lines1) = first;
    let (w2, mut lines2) = second;
    lines1.resize(height, (0, Vec::new()));
    lines2.resize(height, (0, Vec::new()));
    let merged = lines1
        .into_iter()
        .zip(lines2)
        .map(|((len1, mut l1), (len2, l2))| {
            l1.push(spaces(w1.wrapping_sub(len1)));
            l1.extend(l2);
            (w1.wrapping_add(len2), l1)
        })
        .collect();
    (w1.wrapping_add(w2), merged)
}

fn owned_break(item: &Flat<'_>) -> Option<Flat<'static>> {
    Some(match item {
        Flat::BreakingSpace => Flat::BreakingSpace,
        Flat::CarriageReturn => Flat::CarriageReturn,
        Flat::NewLine => Flat::NewLine,
        Flat::BlankLines(n) => Flat::BlankLines(*n),
        _ => return None,
    })
}

pub(crate) struct Stream {
    output: Vec<Attr>,
    remaining_bytes: Option<usize>,
    limit_exceeded: bool,
    line_length: Option<isize>,
    stop: Option<Stop>,
    column: isize,
    newlines: usize,
    carry: Vec<Flat<'static>>,
    pending: Doc,
    chomp: bool,
}

impl Stream {
    pub(crate) fn new(
        line_length: Option<isize>,
        remaining_bytes: Option<usize>,
        stop: Option<Stop>,
    ) -> Stream {
        Stream {
            output: Vec::new(),
            remaining_bytes,
            limit_exceeded: false,
            line_length,
            stop,
            column: 0,
            newlines: 2,
            carry: Vec::new(),
            pending: Doc::default(),
            chomp: false,
        }
    }

    pub(crate) fn chomp_end(&mut self) {
        self.chomp = true;
    }

    pub(crate) fn set_stop(&mut self, stop: Option<Stop>) {
        self.stop = stop;
    }

    pub(crate) fn push(&mut self, doc: Doc) {
        if self.limit_exceeded {
            return;
        }
        if is_safe_split(&self.pending, &doc) {
            let part = std::mem::take(&mut self.pending);
            self.lay_out(&part, false);
        }
        self.pending += doc;
    }

    fn lay_out(&mut self, doc: &Doc, last: bool) {
        let carry = std::mem::take(&mut self.carry);
        let already_joined = carry.len();
        let Some(list) = flatten(carry, doc, &mut self.stop) else {
            self.limit_exceeded = true;
            return;
        };
        let mut list = join_breaks(list, already_joined);
        if last {
            list = trim_list_end(list);
        } else {
            let head = list
                .iter()
                .rposition(|item| owned_break(item).is_none())
                .map_or(0, |index| index + 1);
            self.carry = list[head..].iter().filter_map(owned_break).collect();
            list.truncate(head);
        }
        let mut state = State {
            output: std::mem::take(&mut self.output),
            remaining_bytes: self.remaining_bytes,
            limit_exceeded: false,
            prefix: Prefix::new(""),
            prefix_bytes: 0,
            use_prefix: true,
            line_length: self.line_length,
            column: self.column,
            newlines: self.newlines,
            fonts: Vec::new(),
            link: None,
            written: 0,
        };
        state.render_list(list, &mut self.stop);
        crate::spend_kept(state.written);
        self.output = state.output;
        self.remaining_bytes = state.remaining_bytes;
        self.limit_exceeded = state.limit_exceeded;
        self.column = state.column;
        self.newlines = state.newlines;
    }

    pub(crate) fn finish(mut self) -> Option<Vec<Attr>> {
        if !self.limit_exceeded {
            let mut part = std::mem::take(&mut self.pending);
            if self.chomp {
                part = crate::chomp(part);
            }
            self.lay_out(&part, true);
        }
        self.output.retain(|attr| !attr.text.is_empty());
        (!self.limit_exceeded).then_some(self.output)
    }
}

fn is_safe_split(pending: &Doc, next: &Doc) -> bool {
    crate::item_count(pending) >= crate::PART_ITEMS
        && !only_breaks(next)
        && (edge_is_break(next, <[Doc]>::first) || edge_is_break(pending, <[Doc]>::last))
}

fn only_breaks(doc: &Doc) -> bool {
    let is_break = |node: &Node| {
        matches!(
            node,
            Node::Empty
                | Node::BreakingSpace
                | Node::CarriageReturn
                | Node::NewLine
                | Node::BlankLines(_)
        )
    };
    let Node::Concat(items, _) = &doc.0 else {
        return is_break(&doc.0);
    };
    if items
        .iter()
        .any(|item| !is_break(&item.0) && !matches!(item.0, Node::Concat(..)))
    {
        return false;
    }
    let mut nodes: Vec<&Node> = items.iter().map(|item| &item.0).collect();
    while let Some(node) = nodes.pop() {
        match node {
            Node::Concat(items, _) => nodes.extend(items.iter().map(|item| &item.0)),
            node if is_break(node) => {}
            _ => return false,
        }
    }
    true
}

fn edge_is_break(doc: &Doc, edge: fn(&[Doc]) -> Option<&Doc>) -> bool {
    let mut node = &doc.0;
    loop {
        match node {
            Node::Concat(items, _) => match edge(items) {
                Some(item) => node = &item.0,
                None => return false,
            },
            Node::BreakingSpace | Node::CarriageReturn | Node::NewLine | Node::BlankLines(_) => {
                return true;
            }
            _ => return false,
        }
    }
}

/// Lays out a document into attributed output text.
pub(crate) fn prerender(doc: &Doc, line_length: Option<isize>) -> Vec<Attr> {
    layout(doc, line_length, None, None).unwrap_or_default()
}

fn stopped(stop: &mut Option<Stop>) -> bool {
    stop.as_mut().is_some_and(Stop::step)
}

fn layout(
    doc: &Doc,
    line_length: Option<isize>,
    remaining_bytes: Option<usize>,
    stop: Option<Stop>,
) -> Option<Vec<Attr>> {
    let mut stream = Stream::new(line_length, remaining_bytes, stop);
    stream.lay_out(doc, true);
    stream.output.retain(|attr| !attr.text.is_empty());
    (!stream.limit_exceeded).then_some(stream.output)
}

pub(crate) fn prerender_limited(
    doc: &Doc,
    line_length: Option<isize>,
    max_bytes: usize,
) -> Option<Vec<Attr>> {
    layout(doc, line_length, Some(max_bytes), None)
}

pub(crate) fn render_plain_limited(
    doc: &Doc,
    line_length: Option<isize>,
    max_bytes: usize,
    stop: Option<Stop>,
) -> Option<String> {
    let mut attrs = layout(doc, line_length, Some(max_bytes), stop)?.into_iter();
    let mut out = attrs.next().map_or_else(String::new, |attr| attr.text);
    for attr in attrs {
        out.push_str(&attr.text);
    }
    Some(out)
}

pub(crate) fn render_plain(doc: &Doc, line_length: Option<isize>) -> String {
    prerender(doc, line_length)
        .into_iter()
        .map(|attr| attr.text)
        .collect()
}

pub(crate) fn render_ansi(doc: &Doc, line_length: Option<isize>) -> String {
    encode_ansi(prerender(doc, line_length), usize::MAX).unwrap_or_default()
}

pub(crate) fn render_ansi_limited(
    doc: &Doc,
    line_length: Option<isize>,
    max_bytes: usize,
    stop: Option<Stop>,
) -> Option<String> {
    encode_ansi(layout(doc, line_length, Some(max_bytes), stop)?, max_bytes)
}

fn encode_ansi(attrs: Vec<Attr>, max_bytes: usize) -> Option<String> {
    const OSC8_BYTES: usize = "\x1b]8;;\x1b\\".len();
    const RESET_BYTES: usize = "\x1b[0m".len() + OSC8_BYTES;
    let budget = max_bytes.checked_sub(RESET_BYTES)?;
    let mut out = String::new();
    let mut sgr = String::new();
    let mut link: Option<String> = None;
    let mut font = Font::default();
    for attr in attrs {
        sgr.clear();
        if attr.font != font {
            attr.font.write_sgr(&mut sgr);
        }
        let link_bytes = if attr.link != link {
            OSC8_BYTES.saturating_add(attr.link.as_ref().map_or(0, String::len))
        } else {
            0
        };
        if attr
            .text
            .len()
            .saturating_add(sgr.len())
            .saturating_add(link_bytes)
            > budget.saturating_sub(out.len())
        {
            return None;
        }
        out.push_str(&sgr);
        if attr.link != link {
            crate::style::write_osc8(attr.link.as_deref(), &mut out);
        }
        out.push_str(&attr.text);
        font = attr.font;
        link = attr.link;
    }
    Font::default().write_sgr(&mut out);
    crate::style::write_osc8(None, &mut out);
    Some(out)
}

/// Splits attributed text into lines at each newline.
fn split_lines(attrs: Vec<Attr>, max_lines: usize) -> Option<Vec<Line>> {
    let mut lines = Vec::new();
    let mut current = Vec::new();
    for attr in attrs {
        for (index, piece) in attr.text.split('\n').enumerate() {
            if index > 0 {
                if lines.len() == max_lines {
                    return None;
                }
                lines.push(std::mem::take(&mut current));
            }
            if !piece.is_empty() {
                current.push(Attr {
                    link: attr.link.clone(),
                    font: attr.font,
                    text: piece.to_owned(),
                });
            }
        }
    }
    lines.push(current);
    Some(lines)
}

/// Splits each line that is wider than `width` into lines of at most
/// `width` columns. A character of width 0 never starts a new line.
pub(crate) fn chop(width: isize, attrs: Vec<Attr>, max_lines: usize) -> Option<Vec<Line>> {
    let mut lines: Vec<(isize, Line)> = split_lines(attrs, max_lines)?
        .into_iter()
        .map(|line| (line_length(&line), line))
        .collect();
    if lines.last().is_some_and(|(len, _)| *len == 0) {
        lines.pop();
    }
    let mut out = Vec::new();
    for (len, line) in lines {
        if out.len() == max_lines {
            return None;
        }
        if len <= width {
            out.push(line);
            continue;
        }
        let mut used = 0;
        let mut current: Line = Vec::new();
        for attr in line {
            let mut pending = String::new();
            for c in attr.text.chars() {
                let cw = isize::try_from(char_width(c)).unwrap_or(0);
                if used + cw > width && used > 0 {
                    if !pending.is_empty() {
                        current.push(Attr {
                            link: attr.link.clone(),
                            font: attr.font,
                            text: std::mem::take(&mut pending),
                        });
                    }
                    out.push(std::mem::take(&mut current));
                    if out.len() == max_lines {
                        return None;
                    }
                    used = cw;
                } else {
                    used += cw;
                }
                pending.push(c);
            }
            if !pending.is_empty() {
                current.push(Attr {
                    link: attr.link,
                    font: attr.font,
                    text: pending,
                });
            }
        }
        out.push(current);
    }
    Some(out)
}
