use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Block, Inline, ListAttributes, ListNumberDelim, ListNumberStyle};
use weavon_core::Extension;

use super::Parser;
use super::blocks::{Boundaries, block_mark, heading, silent_greater_block};
use super::directives::Affiliated;

#[derive(Clone, Copy)]
pub(super) struct Marker<'a> {
    pub(super) indent: usize,
    ordering: Option<(ListNumberStyle, ListNumberDelim)>,
    text: &'a str,
}

pub(super) fn marker(line: &str, fancy: bool) -> Option<Marker<'_>> {
    let text = line.trim_start_matches([' ', '\t']);
    let indent = line.len() - text.len();
    let bytes = text.as_bytes();
    let bullet = *bytes.first()?;
    let (ordering, end) = if matches!(bullet, b'-' | b'+') || (bullet == b'*' && indent > 0) {
        (None, 1)
    } else {
        let (style, end) = if bullet.is_ascii_digit() {
            (
                if fancy {
                    ListNumberStyle::Decimal
                } else {
                    ListNumberStyle::DefaultStyle
                },
                bytes.iter().take_while(|b| b.is_ascii_digit()).count(),
            )
        } else if fancy && bullet.is_ascii_alphabetic() {
            (
                if bullet.is_ascii_lowercase() {
                    ListNumberStyle::LowerAlpha
                } else {
                    ListNumberStyle::UpperAlpha
                },
                1,
            )
        } else {
            return None;
        };
        let delimiter = match (bytes.get(end), fancy) {
            (Some(b'.'), true) => ListNumberDelim::Period,
            (Some(b')'), true) => ListNumberDelim::OneParen,
            (Some(b'.' | b')'), false) => ListNumberDelim::DefaultDelim,
            _ => return None,
        };
        (Some((style, delimiter)), end + 1)
    };
    let tail = text.get(end..)?;
    if !tail.starts_with([' ', '\t']) && !tail.is_empty() {
        return None;
    }
    let text = tail.trim_start_matches([' ', '\t']);
    Some(Marker {
        indent,
        ordering,
        text,
    })
}

impl Marker<'_> {
    fn same_list(self, item: Self) -> bool {
        self.indent == item.indent && self.ordering.is_some() == item.ordering.is_some()
    }
}

/// Moves the blank lines before the next line of an item into `child`. Two
/// blank lines stay two, so that a nested single-line item still ends there.
fn keep_gap(child: &mut Vec<&str>, blank: &mut usize, pending_blank: &mut bool) {
    let lines = if *blank > 0 {
        (*blank).min(2)
    } else {
        usize::from(*pending_blank)
    };
    child.extend(std::iter::repeat_n("", lines));
    (*blank, *pending_blank) = (0, false);
}

struct ItemLines<'a> {
    child: Vec<&'a str>,
    blank: usize,
    pending_blank: bool,
    position: usize,
}

fn checkbox_item(blocks: &mut Vec<Block>, checkbox: &str) {
    if let Some(Block::Para(text) | Block::Plain(text)) = blocks.first_mut() {
        text.splice(
            0..0,
            [
                Inline::Str(weavon_core::shared::text_from(checkbox)),
                Inline::Space,
            ],
        );
    } else {
        blocks.insert_at(
            0,
            Block::Para(vec![
                Inline::Str(weavon_core::shared::text_from(checkbox)),
                Inline::Space,
            ]),
        );
    }
}

impl Parser<'_> {
    /// Reads the list that starts at `lines[start]` and returns it with its
    /// number of lines and whether two blank lines ended it. `boundaries`
    /// belong to `lines`.
    pub(super) fn list(
        &mut self,
        lines: &[&str],
        start: usize,
        boundaries: &Boundaries,
        first: Marker<'_>,
        depth: usize,
    ) -> Result<(Block, usize, bool)> {
        self.check_depth(depth + 1)?;
        let offset = start;
        let lines = lines.get(start..).unwrap_or_default();
        let fancy = self.enabled(Extension::FancyLists);
        let tasks = self.enabled(Extension::TaskLists);
        let definitions = first.ordering.is_none() && definition(first.text).is_some();
        let mut position = 0;
        let mut items = Vec::new();
        let mut terms = Vec::new();
        let mut start = 1;
        let mut loose = false;
        let mut ended = false;
        while let Some(item) = lines.get(position).and_then(|line| marker(line, fancy)) {
            if !first.same_list(item) || (definitions && definition(item.text).is_none()) {
                break;
            }
            position += 1;
            let mut body = item.text;
            if let Some((number, text)) = counter_cookie(body) {
                if item.ordering.is_some() && items.is_empty() {
                    start = number;
                }
                body = text.trim_start();
            }
            if definitions && let Some((term, text)) = definition(body) {
                terms.push(self.inlines(term.trim(), depth + 1)?);
                body = text.trim_start();
            }
            // In Pandoc, an item with a headline as its text has no content.
            let headline = heading(body).is_some();
            let mut checkbox = None;
            if tasks
                && !definitions
                && let Some((mark, text)) = body.split_at_checked(3)
                && weavon_ast::is_name!(mark, "[ ]" | "[X]" | "[-]")
            {
                checkbox = Some(if mark == "[X]" { "☒" } else { "☐" });
                body = text.trim_start();
            }
            let marker_column = self.item_offset + item.indent;
            // A `#+begin_` block after a nested list belongs to its last item when
            // the block starts at or right of this column, even at or before the
            // marker of that item.
            let threshold = self
                .item_parent
                .map_or(marker_column + 1, |(parent, threshold)| {
                    threshold.max(marker_column.saturating_sub(parent))
                });
            let start = ItemLines {
                child: vec![body],
                blank: 0,
                pending_blank: false,
                position,
            };
            let ItemLines {
                child,
                blank,
                pending_blank,
                position: end,
            } = self.item_lines(lines, offset, boundaries, item, threshold, start);
            position = end;
            // Two blank lines after the marker line end the whole list.
            ended = blank >= 2 && child.len() == 1;
            let blank_or_end_after =
                blank > 0 || pending_blank || (position == lines.len() && self.blank_or_end_after);
            let outer = (self.item_offset, self.item_parent, self.in_plain_item);
            let outer_blank_or_end =
                std::mem::replace(&mut self.blank_or_end_after, blank_or_end_after);
            self.item_offset = marker_column + 1;
            self.item_parent = Some((marker_column, threshold));
            self.in_plain_item |= !definitions;
            let mut tightness = ItemTightness::default();
            let blocks = if headline {
                Ok(Vec::new())
            } else {
                self.item_blocks(&child, depth + 1, &mut tightness, definitions)
            };
            (self.item_offset, self.item_parent, self.in_plain_item) = outer;
            self.blank_or_end_after = outer_blank_or_end;
            if outer.1.is_none() {
                self.moved_columns.clear();
            }
            let mut blocks = blocks?;
            if let Some(checkbox) = checkbox {
                checkbox_item(&mut blocks, checkbox);
            }
            let next_item = !ended
                && lines
                    .get(position)
                    .and_then(|line| marker(line, fancy))
                    .is_some_and(|next| {
                        first.same_list(next) && (!definitions || definition(next.text).is_some())
                    });
            if definitions {
                // Inside a bullet or ordered list item, text that a list
                // follows directly is plain.
                if self.in_plain_item {
                    tightness.plain_before_lists(&mut blocks);
                }
                // In Pandoc, a paragraph that is the last block of a definition
                // stays a paragraph only when a blank line or lines without
                // output follow it. In the last item, the definition also needs
                // another paragraph.
                let separated = blank_or_end_after
                    || tightness
                        .trailing_para_end
                        .is_some_and(|end| end < child.len());
                let mut earlier = blocks.iter().rev().skip(1);
                let has_earlier_para = earlier.any(|block| matches!(block, Block::Para(_)));
                let keep_last = separated && (next_item || has_earlier_para);
                if !keep_last && let Some(last) = blocks.last_mut() {
                    make_plain(last);
                }
            } else {
                let trailing_blank = blank > 0 || pending_blank;
                loose |= tightness.loosens_list(child.len(), trailing_blank, next_item);
            }
            items.push(blocks);
            if ended {
                break;
            }
        }
        if !loose && !definitions {
            items.iter_mut().flatten().for_each(make_plain);
        }
        Ok((
            if definitions {
                Block::DefinitionList(
                    terms
                        .into_iter()
                        .zip(items.into_iter().map(|item| vec![item]))
                        .collect(),
                )
            } else if let Some((style, delim)) = first.ordering {
                Block::ordered_list(
                    ListAttributes {
                        start,
                        style,
                        delim,
                    },
                    items,
                )
            } else {
                Block::BulletList(items)
            },
            position,
            ended,
        ))
    }

    fn item_lines<'a>(
        &mut self,
        lines: &[&'a str],
        offset: usize,
        boundaries: &Boundaries,
        item: Marker<'_>,
        threshold: usize,
        start: ItemLines<'a>,
    ) -> ItemLines<'a> {
        let ItemLines {
            mut child,
            mut blank,
            mut pending_blank,
            mut position,
        } = start;
        while let Some(&line) = lines.get(position) {
            let bytes = line.as_bytes();
            let indent = bytes
                .iter()
                .position(|&b| b != b' ' && b != b'\t')
                .unwrap_or(bytes.len());
            let text = weavon_core::shared::str_from(line, indent).trim_start();
            if text.trim_end().is_empty() {
                blank += 1;
                position += 1;
                // Two blank lines end an item only while it is still its
                // marker line alone.
                if blank == 2 && child.len() == 1 {
                    break;
                }
                continue;
            }
            let outdented =
                |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len() <= item.indent;
            let rest = lines.get(position..).unwrap_or_default();
            let owned = if indent <= item.indent {
                self.owned_block(rest, offset + position, boundaries, threshold)
            } else if text.starts_with("#+")
                && position
                    .checked_sub(1)
                    .and_then(|previous| lines.get(previous))
                    .is_some_and(|previous| !Affiliated::default().read(previous))
            {
                // A keyword inside the item takes along a block that starts
                // left of the item's text. Checking only the first keyword of
                // a run keeps the time linear.
                self.owned_block(rest, offset + position, boundaries, 0)
                    .filter(|&(count, _)| {
                        count > 1 && rest.get(count - 1).is_some_and(|line| outdented(line))
                    })
            } else {
                None
            };
            if let Some((count, emits_block)) = owned {
                if emits_block {
                    keep_gap(&mut child, &mut blank, &mut pending_blank);
                } else {
                    pending_blank |= blank > 0;
                    blank = 0;
                }
                // The keywords and the first line of the block move to the
                // start of the item's lines. Their columns are kept aside.
                for &line in rest.get(..count).unwrap_or_default() {
                    if indent > item.indent && !outdented(line) {
                        child.push(weavon_core::shared::str_from(line, item.indent + 1));
                        continue;
                    }
                    let column = self.column(line);
                    let text = line.trim_start_matches([' ', '\t']);
                    self.moved_columns.insert(text.as_ptr().addr(), column);
                    child.push(text);
                }
                position += count - 1;
                if let Some(end) = boundaries.block_end(offset + position) {
                    child.extend(lines.at(position + 1..=end - offset));
                    position = end - offset;
                }
                position += 1;
                continue;
            }
            if indent <= item.indent {
                break;
            }
            keep_gap(&mut child, &mut blank, &mut pending_blank);
            child.push(weavon_core::shared::str_from(line, item.indent + 1));
            // A block belongs to the item when its first line does. Its other
            // lines keep their indentation.
            if let Some(end) = boundaries.block_end(offset + position) {
                child.extend(lines.at(position + 1..=end - offset));
                position = end - offset;
            }
            position += 1;
        }
        ItemLines {
            child,
            blank,
            pending_blank,
            position,
        }
    }
}

impl Parser<'_> {
    /// Returns the source column of `line`, one of the lines of the list item
    /// being read.
    fn column(&self, line: &str) -> usize {
        let text = line.trim_start_matches([' ', '\t']);
        self.moved_columns
            .get(&text.as_ptr().addr())
            .copied()
            .unwrap_or(self.item_offset + line.len() - text.len())
    }

    /// Returns the number of lines up to the `#+begin_` line and whether the
    /// block produces output when `lines` start with a block, after any
    /// affiliated keywords, that belongs to the list item before it. `index` is
    /// the position of `lines[0]` in `boundaries`.
    fn owned_block(
        &self,
        lines: &[&str],
        index: usize,
        boundaries: &Boundaries,
        threshold: usize,
    ) -> Option<(usize, bool)> {
        let mut affiliated = Affiliated::default();
        let mut count = 0;
        while lines.get(count).is_some_and(|line| affiliated.read(line)) {
            count += 1;
        }
        let (name, args) = block_mark(lines.get(count)?, "#+begin_")?;
        boundaries.block_end(index + count)?;
        count += 1;
        lines
            .get(..count)?
            .iter()
            .all(|line| self.column(line) >= threshold)
            .then(|| (count, !silent_greater_block(name, args, &affiliated)))
    }

    /// Reads the blocks of a list item and records whether any paragraph at
    /// this level makes the list loose. The text on the line of the marker of
    /// a bullet or ordered item always starts a paragraph. The text after the
    /// term of a definition item can start any kind of block.
    fn item_blocks(
        &mut self,
        lines: &[&str],
        depth: usize,
        tightness: &mut ItemTightness,
        definition: bool,
    ) -> Result<Vec<Block>> {
        self.check_depth(depth)?;
        // Unlike `blocks`, this keeps the source columns of the item's lines
        // for the lists nested in it.
        let boundaries = Boundaries::new(lines);
        let mut blocks = Vec::new();
        let mut end = 0;
        if !definition && lines.first().is_some_and(|line| !line.trim().is_empty()) {
            end = self.paragraph_end(lines, &boundaries, 0);
            let text = self.inlines(&lines.get(..end).unwrap_or_default().join("\n"), depth + 1)?;
            if !text.is_empty() {
                blocks.push(Block::Para(text));
                tightness.push_blocks(0, end, &blocks);
            }
        }
        if end < lines.len() {
            blocks.extend(self.item_blocks_from(lines, end, &boundaries, depth, tightness)?);
        }
        Ok(blocks)
    }
}

/// Tracks whether a paragraph at the current level of a list item makes its
/// list loose.
///
/// A paragraph loosens the list when another emitted block follows it after a
/// gap (blank line, comment, or silent block), when a non-list block follows it
/// directly, or when it is the item's last emitted block and either trailing
/// lines in the item or a single blank line separate it from a next item of the
/// same list.
#[derive(Default)]
pub(super) struct ItemTightness {
    loose: bool,
    trailing_para_end: Option<usize>,
    block_count: usize,
    paras_before_list: Vec<usize>,
}

impl ItemTightness {
    pub(super) fn push_blocks(&mut self, start: usize, end: usize, blocks: &[Block]) {
        let Some(first) = blocks.first() else {
            return;
        };
        if let Some(para_end) = self.trailing_para_end {
            if start > para_end || !is_list_block(first) {
                self.loose = true;
            } else {
                self.paras_before_list.push(self.block_count - 1);
            }
        }
        self.block_count += blocks.len();
        self.trailing_para_end = matches!(blocks.last(), Some(Block::Para(_))).then_some(end);
    }

    /// Records that the next blocks do not follow the last paragraph directly.
    /// In Pandoc this is so for the blocks of an included file, also when they
    /// start with a list.
    pub(super) fn separate(&mut self) {
        self.loose |= self.trailing_para_end.take().is_some();
    }

    pub(super) fn plain_before_lists(&self, blocks: &mut [Block]) {
        for &index in &self.paras_before_list {
            if let Some(block) = blocks.get_mut(index) {
                make_plain(block);
            }
        }
    }

    fn loosens_list(&self, line_count: usize, trailing_blank: bool, next_item: bool) -> bool {
        self.loose
            || self
                .trailing_para_end
                .is_some_and(|end| next_item && (end < line_count || trailing_blank))
    }
}

fn make_plain(block: &mut Block) {
    if let Block::Para(text) = block {
        *block = Block::Plain(std::mem::take(text));
    }
}

pub(super) fn is_list_block(block: &Block) -> bool {
    matches!(
        block,
        Block::BulletList(_) | Block::OrderedList(_) | Block::DefinitionList(_)
    )
}

fn counter_cookie(text: &str) -> Option<(i64, &str)> {
    let (value, rest) = text.strip_prefix("[@")?.split_once(']')?;
    let number = match value.as_bytes() {
        [letter] if letter.is_ascii_alphabetic() => {
            i64::from(letter.to_ascii_lowercase() - b'a') + 1
        }
        digits if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) => {
            digits.iter().fold(0_i64, |number, digit| {
                number
                    .wrapping_mul(10)
                    .wrapping_add(i64::from(digit - b'0'))
            })
        }
        _ => return None,
    };
    Some((number, rest))
}

fn definition(text: &str) -> Option<(&str, &str)> {
    text.split_once(" :: ")
        .or_else(|| text.strip_suffix(" ::").map(|term| (term, "")))
}
