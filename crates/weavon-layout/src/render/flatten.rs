// Ported from `doclayout` 0.6 (BSD-3-Clause), Copyright John MacFarlane.
// See third_party/licences/doclayout.txt.

use weavon_layout_core::Stop;

use super::{BlockLine, Line, line_starts_blank, stopped, text_starts_blank};
use crate::style::StyleReq;
use crate::width::str_length;
use crate::{Doc, Node};

/// A layout item. Styled and linked content becomes a pair of open and
/// close items around the content.
// The engine moves many items, so a larger item costs time and memory.
const _: () = assert!(std::mem::size_of::<Flat<'static>>() <= 32);

#[derive(Debug, Clone)]
pub(super) enum Flat<'a> {
    Text(isize, &'a str),
    Block(isize, &'a [BlockLine]),
    VFill(isize, &'a str),
    // The boxes keep an item at 32 bytes; the layout engine moves many items.
    Cooked(isize, Box<Line>),
    /// The prefix and the items, in one box.
    Prefixed(Box<(&'a str, Vec<Flat<'a>>)>),
    BeforeNonBlank(Vec<Flat<'a>>),
    Flush(Vec<Flat<'a>>),
    BreakingSpace,
    AfterBreak(Vec<Flat<'a>>),
    CarriageReturn,
    NewLine,
    BlankLines(usize),
    StyleOpen(StyleReq),
    StyleClose,
    LinkOpen(&'a str),
    LinkClose,
}

impl<'a> Flat<'a> {
    pub(super) fn is_breakable(&self) -> bool {
        matches!(
            self,
            Flat::BreakingSpace | Flat::CarriageReturn | Flat::NewLine | Flat::BlankLines(_)
        )
    }

    pub(super) fn is_printable(&self) -> bool {
        !matches!(
            self,
            Flat::StyleOpen(_) | Flat::StyleClose | Flat::LinkOpen(_) | Flat::LinkClose
        )
    }

    pub(super) fn is_block(&self) -> bool {
        matches!(self, Flat::Block(..) | Flat::VFill(..))
    }

    pub(super) fn offset(&self) -> isize {
        match self {
            Flat::Text(width, _)
            | Flat::Block(width, _)
            | Flat::VFill(width, _)
            | Flat::Cooked(width, _) => *width,
            Flat::BreakingSpace => 1,
            _ => 0,
        }
    }

    pub(super) fn starts_blank(&self) -> bool {
        let mut item = self;
        loop {
            return match item {
                Flat::Text(_, text) => text_starts_blank(text),
                Flat::Cooked(_, line) => line_starts_blank(line),
                Flat::Block(width, lines) => {
                    *width > 0
                        && lines
                            .iter()
                            .all(|line| line.spaces > 0 || line_starts_blank(&line.line))
                }
                Flat::VFill(width, text) => *width > 0 && text_starts_blank(text),
                Flat::Prefixed(prefixed) => match prefixed.1.first() {
                    Some(first) => {
                        item = first;
                        continue;
                    }
                    None => false,
                },
                Flat::BeforeNonBlank(items) | Flat::Flush(items) | Flat::AfterBreak(items) => {
                    match items.first() {
                        Some(first) => {
                            item = first;
                            continue;
                        }
                        None => false,
                    }
                }
                Flat::BreakingSpace
                | Flat::CarriageReturn
                | Flat::NewLine
                | Flat::BlankLines(_)
                | Flat::StyleOpen(_)
                | Flat::StyleClose
                | Flat::LinkOpen(_)
                | Flat::LinkClose => true,
            };
        }
    }

    fn children_mut(&mut self) -> Option<&mut Vec<Flat<'a>>> {
        match self {
            Flat::Prefixed(prefixed) => Some(&mut prefixed.1),
            Flat::BeforeNonBlank(items) | Flat::Flush(items) | Flat::AfterBreak(items) => {
                Some(items)
            }
            _ => None,
        }
    }
}

/// A wrapper item whose content `flatten` is still collecting.
enum Open<'a> {
    Prefixed(&'a str),
    BeforeNonBlank,
    Flush,
}

pub(super) fn flatten<'a>(
    mut before: Vec<Flat<'a>>,
    doc: &'a Doc,
    stop: &mut Option<Stop>,
) -> Option<Vec<Flat<'a>>> {
    enum Work<'a> {
        Doc(&'a Doc),
        Emit(Flat<'a>),
        Close(Open<'a>),
    }
    before.reserve(crate::item_count(doc));
    let mut levels: Vec<Vec<Flat<'_>>> = vec![before];
    let mut work = vec![Work::Doc(doc)];
    while let Some(step) = work.pop() {
        if stopped(stop) {
            for level in levels {
                dispose(level);
            }
            return None;
        }
        crate::steps::count(1);
        match step {
            Work::Emit(item) => push_flat(&mut levels, item),
            Work::Close(kind) => {
                let items = levels.pop().unwrap_or_default();
                if !items.is_empty() {
                    push_flat(
                        &mut levels,
                        match kind {
                            Open::Prefixed(prefix) => Flat::Prefixed(Box::new((prefix, items))),
                            Open::BeforeNonBlank => Flat::BeforeNonBlank(items),
                            Open::Flush => Flat::Flush(items),
                        },
                    );
                }
            }
            Work::Doc(d) => match &d.0 {
                Node::Empty => {}
                Node::Text(width, text) => {
                    push_flat(&mut levels, Flat::Text(*width, text.as_str()));
                }
                Node::Block(width, lines) => push_flat(&mut levels, Flat::Block(*width, lines)),
                Node::VFill(width, text) => push_flat(&mut levels, Flat::VFill(*width, text)),
                Node::Prefixed(prefix, inner) => {
                    levels.push(Vec::with_capacity(crate::item_count(inner)));
                    work.push(Work::Close(Open::Prefixed(prefix)));
                    work.push(Work::Doc(inner));
                }
                Node::BeforeNonBlank(_, inner) => {
                    levels.push(Vec::with_capacity(crate::item_count(inner)));
                    work.push(Work::Close(Open::BeforeNonBlank));
                    work.push(Work::Doc(inner));
                }
                Node::Flush(_, inner) => {
                    levels.push(Vec::with_capacity(crate::item_count(inner)));
                    work.push(Work::Close(Open::Flush));
                    work.push(Work::Doc(inner));
                }
                Node::BreakingSpace => push_flat(&mut levels, Flat::BreakingSpace),
                Node::CarriageReturn => push_flat(&mut levels, Flat::CarriageReturn),
                Node::NewLine => push_flat(&mut levels, Flat::NewLine),
                Node::BlankLines(n) => push_flat(&mut levels, Flat::BlankLines(*n)),
                Node::AfterBreak(text) => {
                    let mut items = Vec::new();
                    flatten_literal(text, &mut items);
                    if !items.is_empty() {
                        push_flat(&mut levels, Flat::AfterBreak(items));
                    }
                }
                Node::Concat(items, _) => work.extend(items.iter().rev().map(Work::Doc)),
                Node::Styled(style, inner) => {
                    push_flat(&mut levels, Flat::StyleOpen(*style));
                    work.push(Work::Emit(Flat::StyleClose));
                    work.push(Work::Doc(inner));
                }
                Node::Linked(target, inner) => {
                    push_flat(&mut levels, Flat::LinkOpen(target));
                    work.push(Work::Emit(Flat::LinkClose));
                    work.push(Work::Doc(inner));
                }
            },
        }
    }
    Some(levels.pop().unwrap_or_default())
}

fn push_flat<'a>(levels: &mut [Vec<Flat<'a>>], item: Flat<'a>) {
    if let Some(level) = levels.last_mut() {
        level.push(item);
    }
}

/// Drops nested items without recursion.
pub(super) fn dispose(items: Vec<Flat<'_>>) {
    let mut pending = vec![items];
    while let Some(mut items) = pending.pop() {
        for item in &mut items {
            if let Some(children) = item.children_mut() {
                pending.push(std::mem::take(children));
            }
        }
    }
}

/// Flattens the text as `literal` would make it.
fn flatten_literal<'a>(text: &'a str, out: &mut Vec<Flat<'a>>) {
    for (index, piece) in text.split('\n').enumerate() {
        if index > 0 {
            out.push(Flat::NewLine);
        }
        if !piece.is_empty() {
            out.push(Flat::Text(str_length(piece), piece));
        }
    }
}

/// Joins two adjacent line-break items into one, or returns `None`.
fn join<'a>(first: &Flat<'a>, second: &Flat<'a>) -> Option<Flat<'a>> {
    use Flat::{BlankLines, BreakingSpace, CarriageReturn, NewLine};
    match (first, second) {
        (BlankLines(m), BlankLines(n)) => Some(BlankLines(*m.max(n))),
        (BlankLines(m), BreakingSpace | CarriageReturn | NewLine) => Some(BlankLines(*m)),
        (NewLine | CarriageReturn | BreakingSpace, BlankLines(m)) => Some(BlankLines(*m)),
        (NewLine, BreakingSpace | CarriageReturn) => Some(NewLine),
        (CarriageReturn, CarriageReturn | BreakingSpace) => Some(CarriageReturn),
        (BreakingSpace, CarriageReturn) => Some(CarriageReturn),
        (BreakingSpace, NewLine) => Some(NewLine),
        (BreakingSpace, BreakingSpace) => Some(BreakingSpace),
        _ => None,
    }
}

/// Joins adjacent line breaks and spaces. A line break at the end becomes a
/// carriage return, and a space at the end goes away.
pub(super) fn normalize(items: Vec<Flat<'_>>) -> Vec<Flat<'_>> {
    trim_list_end(join_breaks(items, 0))
}

pub(super) fn join_breaks(mut items: Vec<Flat<'_>>, already_joined: usize) -> Vec<Flat<'_>> {
    // `join` takes and gives only line-break items, which own no memory, so
    // the list is compacted in place.
    let mut len = already_joined;
    for next in already_joined..items.len() {
        if let Some(joined) = len
            .checked_sub(1)
            .and_then(|last| join(&items[last], &items[next]))
        {
            items[len - 1] = joined;
        } else {
            items.swap(len, next);
            len += 1;
        }
    }
    items.truncate(len);
    items
}

pub(super) fn trim_list_end(mut items: Vec<Flat<'_>>) -> Vec<Flat<'_>> {
    match items.last() {
        Some(Flat::NewLine | Flat::BlankLines(_)) => {
            items.pop();
            items.push(Flat::CarriageReturn);
        }
        Some(Flat::BreakingSpace) => {
            items.pop();
        }
        _ => {}
    }
    items
}
