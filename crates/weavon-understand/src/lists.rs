use weavon_ast::{Block, ListAttributes, ListNumberDelim, ListNumberStyle};
use weavon_core::Result;
use weavon_core::shared::parse_roman_numeral;
use weavon_pages::Rect;

use crate::runs::union;

const UNAMBIGUOUS_BULLETS: &[char] = &[
    '\u{2022}', '\u{25e6}', '\u{25aa}', '\u{2023}', '\u{2219}', '\u{25cf}', '\u{25cb}', '\u{25a0}',
    '\u{25a1}', '\u{25ba}', '\u{25b8}', '\u{f0b7}',
];
const AMBIGUOUS_BULLETS: &[char] = &['-', '*', '+', '\u{2013}', '\u{2014}'];
const MAX_DECIMAL_DIGITS: usize = 3;
const MAX_ROMAN_LETTERS: usize = 8;
const LEVEL_EM: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Number {
    pub(crate) style: ListNumberStyle,
    pub(crate) value: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Numbering {
    pub(crate) preferred: Number,
    pub(crate) alternative: Option<Number>,
}

impl Numbering {
    fn alone(style: ListNumberStyle, value: i64) -> Self {
        Self {
            preferred: Number { style, value },
            alternative: None,
        }
    }

    fn numbers(self) -> impl Iterator<Item = Number> {
        std::iter::once(self.preferred).chain(self.alternative)
    }

    fn value_in(self, style: ListNumberStyle) -> Option<i64> {
        self.numbers()
            .find(|number| number.style == style)
            .map(|number| number.value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkerKind {
    Bullet,
    Ordered {
        delim: ListNumberDelim,
        numbering: Numbering,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Marker {
    pub(crate) kind: MarkerKind,
    pub(crate) unambiguous: bool,
    pub(crate) content_start: usize,
}

impl Marker {
    pub(crate) fn precedes(&self, next: &Self) -> bool {
        let (
            MarkerKind::Ordered { delim, numbering },
            MarkerKind::Ordered {
                delim: next_delim,
                numbering: next_numbering,
            },
        ) = (self.kind, next.kind)
        else {
            return false;
        };
        delim == next_delim
            && numbering
                .numbers()
                .any(|number| next_numbering.value_in(number.style) == Some(number.value + 1))
    }
}

pub(crate) fn parse_marker(text: &str) -> Option<Marker> {
    let token = text.trim_start();
    let first = token.chars().next()?;
    let (kind, unambiguous, rest) = if UNAMBIGUOUS_BULLETS.contains(&first) {
        (MarkerKind::Bullet, true, &token[first.len_utf8()..])
    } else if AMBIGUOUS_BULLETS.contains(&first) {
        let rest = &token[first.len_utf8()..];
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        (MarkerKind::Bullet, false, rest)
    } else {
        let (kind, rest) = ordered(token)?;
        (kind, false, rest)
    };
    let content = rest.trim_start();
    (!content.is_empty()).then(|| Marker {
        kind,
        unambiguous,
        content_start: text.len() - content.len(),
    })
}

pub(crate) fn is_bare_marker(text: &str) -> bool {
    let probe = format!("{} x", text.trim());
    parse_marker(&probe).is_some_and(|marker| &probe[marker.content_start..] == "x")
}

fn ordered(token: &str) -> Option<(MarkerKind, &str)> {
    let (open, body) = match token.strip_prefix('(') {
        Some(body) => (true, body),
        None => (false, token),
    };
    let end = body
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(body.len());
    let (number, after) = body.split_at(end);
    let delim = match (open, after.chars().next()?) {
        (true, ')') => ListNumberDelim::TwoParens,
        (false, ')') => ListNumberDelim::OneParen,
        (false, '.') => ListNumberDelim::Period,
        _ => return None,
    };
    let rest = &after[1..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let numbering = numbering(number)?;
    Some((MarkerKind::Ordered { delim, numbering }, rest))
}

fn numbering(number: &str) -> Option<Numbering> {
    if !number.is_empty()
        && number.len() <= MAX_DECIMAL_DIGITS
        && number.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(Numbering::alone(
            ListNumberStyle::Decimal,
            number.parse().ok()?,
        ));
    }
    let upper = number.chars().all(|c| c.is_ascii_uppercase());
    let lower = number.chars().all(|c| c.is_ascii_lowercase());
    if !upper && !lower {
        return None;
    }
    let roman = roman_value(number).map(|value| {
        let style = if upper {
            ListNumberStyle::UpperRoman
        } else {
            ListNumberStyle::LowerRoman
        };
        Number { style, value }
    });
    let alpha = (number.len() == 1).then(|| {
        let style = if upper {
            ListNumberStyle::UpperAlpha
        } else {
            ListNumberStyle::LowerAlpha
        };
        let index = number
            .to_ascii_lowercase()
            .bytes()
            .next()
            .map_or(0, |b| b - b'a');
        Number {
            style,
            value: i64::from(index) + 1,
        }
    });
    let (preferred, alternative) = match (roman, alpha) {
        (Some(roman), Some(alpha)) if number.eq_ignore_ascii_case("i") => (roman, Some(alpha)),
        (roman, Some(alpha)) => (alpha, roman),
        (Some(roman), None) => (roman, None),
        (None, None) => return None,
    };
    Some(Numbering {
        preferred,
        alternative,
    })
}

fn roman_value(token: &str) -> Option<i64> {
    if token.len() > MAX_ROMAN_LETTERS {
        return None;
    }
    parse_roman_numeral(token).and_then(|value| i64::try_from(value).ok())
}

pub(crate) struct ItemDraft {
    pub(crate) marker: Marker,
    pub(crate) marker_x: f32,
    pub(crate) blocks: Vec<Block>,
    pub(crate) bbox: Rect,
}

pub(crate) struct ListDraft {
    pub(crate) block: Block,
    pub(crate) bbox: Rect,
    pub(crate) ordered: bool,
}

#[derive(Clone, Copy)]
enum ListKind {
    Bullet,
    Ordered(ListAttributes),
}

struct OpenList {
    marker_x: f32,
    kind: ListKind,
    items: Vec<Vec<Block>>,
    bbox: Rect,
}

impl OpenList {
    fn new(item: ItemDraft) -> Self {
        let kind = match item.marker.kind {
            MarkerKind::Bullet => ListKind::Bullet,
            MarkerKind::Ordered { delim, numbering } => ListKind::Ordered(ListAttributes {
                start: numbering.preferred.value,
                style: numbering.preferred.style,
                delim,
            }),
        };
        Self {
            marker_x: item.marker_x,
            kind,
            items: vec![item.blocks],
            bbox: item.bbox,
        }
    }

    fn accepts(&self, marker: &Marker) -> bool {
        match (self.kind, marker.kind) {
            (ListKind::Bullet, MarkerKind::Bullet) => true,
            (ListKind::Ordered(attributes), MarkerKind::Ordered { delim, numbering }) => {
                let next = i64::try_from(self.items.len())
                    .ok()
                    .and_then(|count| attributes.start.checked_add(count));
                attributes.delim == delim
                    && next.is_some_and(|next| numbering.value_in(attributes.style) == Some(next))
            }
            _ => false,
        }
    }

    fn push(&mut self, item: ItemDraft) -> Result<()> {
        self.bbox = union(self.bbox, item.bbox)?;
        self.items.push(item.blocks);
        Ok(())
    }

    fn adopt(&mut self, child: ListDraft) -> Result<()> {
        self.bbox = union(self.bbox, child.bbox)?;
        if let Some(last) = self.items.last_mut() {
            last.push(child.block);
        }
        Ok(())
    }

    fn close(self) -> ListDraft {
        let block = match self.kind {
            ListKind::Bullet => Block::BulletList(self.items),
            ListKind::Ordered(attributes) => Block::ordered_list(attributes, self.items),
        };
        ListDraft {
            block,
            bbox: self.bbox,
            ordered: matches!(self.kind, ListKind::Ordered(_)),
        }
    }
}

pub(crate) fn nest(items: Vec<ItemDraft>, em: f32, max_depth: usize) -> Result<Vec<ListDraft>> {
    let tolerance = LEVEL_EM * em;
    let mut stack: Vec<OpenList> = Vec::new();
    let mut lists = Vec::new();
    for item in items {
        while stack
            .last()
            .is_some_and(|top| top.marker_x > item.marker_x + tolerance)
        {
            close_top(&mut stack, &mut lists)?;
        }
        let depth = stack.len();
        match stack.last_mut() {
            Some(top) if (top.marker_x - item.marker_x).abs() <= tolerance => {
                if top.accepts(&item.marker) {
                    top.push(item)?;
                } else {
                    close_top(&mut stack, &mut lists)?;
                    stack.push(OpenList::new(item));
                }
            }
            Some(top) if depth >= max_depth => top.push(item)?,
            _ => stack.push(OpenList::new(item)),
        }
    }
    while !stack.is_empty() {
        close_top(&mut stack, &mut lists)?;
    }
    Ok(lists)
}

fn close_top(stack: &mut Vec<OpenList>, lists: &mut Vec<ListDraft>) -> Result<()> {
    let Some(list) = stack.pop().map(OpenList::close) else {
        return Ok(());
    };
    match stack.last_mut() {
        Some(parent) => parent.adopt(list)?,
        None => lists.push(list),
    }
    Ok(())
}
