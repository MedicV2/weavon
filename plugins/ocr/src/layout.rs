//! The reading order and the blocks of a page.
//!
//! Segments in a ruled grid become the cells of a table. The other segments
//! and the tables go through a recursive XY cut: a region splits first at
//! its widest vertical gutter, else at its widest horizontal gap, so
//! columns read one after the other. Segments in reading order then join
//! into rows, rows into paragraphs, and a row much taller than the body
//! text becomes a heading.

use crate::image::Rect;
use crate::preprocess::Grid;

/// One recognized text box.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// The box.
    pub rect: Rect,
    /// The text.
    pub text: String,
    /// The confidence, from 0 to 1.
    pub confidence: f32,
}

/// What a block is.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockKind {
    /// A heading of `level` 1 to 6. Level 1 has the tallest text.
    Heading {
        /// The level.
        level: usize,
        /// The text.
        text: String,
    },
    /// A paragraph.
    Paragraph {
        /// The text.
        text: String,
    },
    /// A ruled table. The first row is the header row.
    Table {
        /// The text of each cell, row by row.
        rows: Vec<Vec<String>>,
    },
}

/// One block of the page, in reading order.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// What the block is.
    pub kind: BlockKind,
    /// The mean confidence of its characters.
    pub confidence: f32,
    /// The bounding box.
    pub rect: Rect,
}

const HEADING_RATIO: f64 = 1.3;

const PARAGRAPH_GAP: f64 = 0.75;

enum Item {
    Text(Segment),
    Table(Block),
}

impl Item {
    fn rect(&self) -> Rect {
        match self {
            Item::Text(segment) => segment.rect,
            Item::Table(block) => block.rect,
        }
    }
}

/// Returns the blocks of the page in reading order.
pub fn layout(segments: Vec<Segment>, grids: &[Grid]) -> Vec<Block> {
    let mut items = Vec::new();
    let mut in_grid: Vec<Vec<Segment>> = vec![Vec::new(); grids.len()];
    for segment in segments {
        let (cx, cy) = segment.rect.center2();
        let grid = grids.iter().position(|grid| {
            (2 * grid.rect.x0..2 * grid.rect.x1).contains(&cx)
                && (2 * grid.rect.y0..2 * grid.rect.y1).contains(&cy)
        });
        match grid {
            Some(index) => in_grid[index].push(segment),
            None => items.push(Item::Text(segment)),
        }
    }
    for (grid, segments) in grids.iter().zip(in_grid) {
        items.push(Item::Table(table(grid, segments)));
    }
    let mut heights: Vec<usize> = items
        .iter()
        .filter_map(|item| match item {
            Item::Text(segment) => Some(segment.rect.height()),
            Item::Table(_) => None,
        })
        .collect();
    heights.sort_unstable();
    let body = heights.get(heights.len() / 2).copied().unwrap_or(1).max(1) as f64;
    let ordered = xy_order(items, body.round() as usize);
    blocks(ordered, body)
}

fn table(grid: &Grid, segments: Vec<Segment>) -> Block {
    let rows = grid.rows.len().saturating_sub(1);
    let columns = grid.columns.len().saturating_sub(1);
    let mut cells: Vec<Vec<Vec<Segment>>> = vec![vec![Vec::new(); columns]; rows];
    let mut weight = Confidence::default();
    for segment in segments {
        let (cx, cy) = segment.rect.center2();
        let row = grid
            .rows
            .windows(2)
            .position(|pair| (2 * pair[0]..2 * pair[1]).contains(&cy));
        let column = grid
            .columns
            .windows(2)
            .position(|pair| (2 * pair[0]..2 * pair[1]).contains(&cx));
        if let (Some(row), Some(column)) = (row, column) {
            weight.add(&segment.text, segment.confidence);
            cells[row][column].push(segment);
        }
    }
    let rows = cells
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|mut cell| {
                    cell.sort_by_key(|s| (s.rect.y0, s.rect.x0));
                    cell.iter()
                        .fold(String::new(), |text, s| join(&text, &s.text))
                })
                .collect()
        })
        .collect();
    Block {
        kind: BlockKind::Table { rows },
        confidence: weight.mean(),
        rect: grid.rect,
    }
}

fn xy_order(items: Vec<Item>, gutter: usize) -> Vec<Item> {
    let mut out = Vec::with_capacity(items.len());
    let mut regions = vec![items];
    while let Some(mut region) = regions.pop() {
        if region.len() <= 1 {
            out.append(&mut region);
            continue;
        }
        let cut = widest_gap(&region, |r| (r.x0, r.x1), gutter.max(1))
            .map(|x| (x, true))
            .or_else(|| widest_gap(&region, |r| (r.y0, r.y1), 1).map(|y| (y, false)));
        match cut {
            Some((at, across)) => {
                let (first, second): (Vec<Item>, Vec<Item>) =
                    region.into_iter().partition(|item| {
                        let rect = item.rect();
                        if across { rect.x0 < at } else { rect.y0 < at }
                    });
                regions.push(second);
                regions.push(first);
            }
            None => out.extend(in_lines(region)),
        }
    }
    out
}

fn same_line(a: &Rect, b: &Rect) -> bool {
    a.row_overlap(b) * 2 >= a.height().min(b.height())
}

fn in_lines(mut items: Vec<Item>) -> Vec<Item> {
    items.sort_by_key(|item| item.rect().y0);
    let mut lines: Vec<(Rect, Vec<Item>)> = Vec::new();
    for item in items {
        let rect = item.rect();
        match lines.last_mut() {
            Some((line, members)) if same_line(line, &rect) => {
                *line = line.union(&rect);
                members.push(item);
            }
            _ => lines.push((rect, vec![item])),
        }
    }
    lines
        .into_iter()
        .flat_map(|(_, mut members)| {
            members.sort_by_key(|item| item.rect().x0);
            members
        })
        .collect()
}

fn widest_gap(
    items: &[Item],
    span: impl Fn(&Rect) -> (usize, usize),
    minimum: usize,
) -> Option<usize> {
    let mut spans: Vec<(usize, usize)> = items.iter().map(|item| span(&item.rect())).collect();
    spans.sort_unstable();
    let mut end = spans.first()?.1;
    let mut best: Option<(usize, usize)> = None;
    for &(start, stop) in &spans[1..] {
        if start > end
            && start - end >= minimum
            && best.is_none_or(|(width, _)| start - end > width)
        {
            best = Some((start - end, start));
        }
        end = end.max(stop);
    }
    best.map(|(_, at)| at)
}

#[derive(Default)]
struct Confidence {
    total: f64,
    weight: f64,
}

impl Confidence {
    fn add(&mut self, text: &str, confidence: f32) {
        let weight = text.chars().filter(|c| !c.is_whitespace()).count().max(1) as f64;
        self.total += f64::from(confidence) * weight;
        self.weight += weight;
    }

    fn mean(&self) -> f32 {
        if self.weight == 0.0 {
            0.0
        } else {
            (self.total / self.weight) as f32
        }
    }
}

struct Row {
    rect: Rect,
    line_height: usize,
    text: String,
    confidence: Confidence,
}

fn blocks(items: Vec<Item>, body: f64) -> Vec<Block> {
    let mut out: Vec<(Block, usize)> = Vec::new();
    let mut pending: Vec<Row> = Vec::new();
    for item in items {
        match item {
            Item::Table(block) => {
                out.extend(group(std::mem::take(&mut pending), body));
                out.push((block, 0));
            }
            Item::Text(segment) => {
                let same_row = pending.last().is_some_and(|row| {
                    same_line(&row.rect, &segment.rect)
                        && segment.rect.center2().0 >= 2 * row.rect.x1
                });
                match pending.last_mut() {
                    Some(row) if same_row => {
                        row.text = join(&row.text, &segment.text);
                        row.rect = row.rect.union(&segment.rect);
                        row.line_height = row.line_height.max(segment.rect.height());
                        row.confidence.add(&segment.text, segment.confidence);
                    }
                    _ => {
                        let mut confidence = Confidence::default();
                        confidence.add(&segment.text, segment.confidence);
                        pending.push(Row {
                            rect: segment.rect,
                            line_height: segment.rect.height(),
                            text: segment.text,
                            confidence,
                        });
                    }
                }
            }
        }
    }
    out.extend(group(pending, body));
    let mut heights: Vec<usize> = out
        .iter()
        .filter(|(block, _)| matches!(block.kind, BlockKind::Heading { .. }))
        .map(|&(_, height)| height)
        .collect();
    heights.sort_unstable_by(|a, b| b.cmp(a));
    let mut levels: Vec<usize> = Vec::new();
    for height in heights {
        if levels
            .last()
            .is_none_or(|&last| (height as f64) < last as f64 * 0.87)
        {
            levels.push(height);
        }
    }
    out.into_iter()
        .map(|(mut block, height)| {
            if let BlockKind::Heading { level, .. } = &mut block.kind {
                *level = levels
                    .iter()
                    .position(|&h| height as f64 >= h as f64 * 0.87)
                    .map_or(levels.len(), |index| index + 1)
                    .min(6);
            }
            block
        })
        .collect()
}

fn group(rows: Vec<Row>, body: f64) -> Vec<(Block, usize)> {
    let mut out: Vec<(bool, Row)> = Vec::new();
    for row in rows {
        let heading = row.line_height as f64 >= body * HEADING_RATIO;
        let joins = out.last().is_some_and(|(last_heading, last)| {
            let gap = row.rect.y0 as f64 - last.rect.y1 as f64;
            let line = if heading {
                row.line_height as f64
            } else {
                body
            };
            *last_heading == heading
                && gap >= 0.0
                && gap <= line * PARAGRAPH_GAP
                && last.rect.column_overlap(&row.rect) > 0
                && (!heading || last.line_height.abs_diff(row.line_height) * 8 <= row.line_height)
        });
        match out.last_mut() {
            Some((_, last)) if joins => {
                last.text = join(&last.text, &row.text);
                last.confidence.total += row.confidence.total;
                last.confidence.weight += row.confidence.weight;
                last.line_height = last.line_height.max(row.line_height);
                last.rect = last.rect.union(&row.rect);
            }
            _ => out.push((heading, row)),
        }
    }
    out.into_iter()
        .map(|(heading, row)| {
            let kind = if heading {
                BlockKind::Heading {
                    level: 1,
                    text: row.text,
                }
            } else {
                BlockKind::Paragraph { text: row.text }
            };
            let block = Block {
                kind,
                confidence: row.confidence.mean(),
                rect: row.rect,
            };
            (block, row.line_height)
        })
        .collect()
}

/// Joins two pieces of text of one paragraph. Chinese and Japanese text has
/// no space between words, so a break next to such a character joins with
/// no space.
pub fn join(first: &str, second: &str) -> String {
    if first.is_empty() {
        return second.to_owned();
    }
    let tight = first.chars().next_back().is_some_and(is_unspaced)
        || second.chars().next().is_some_and(is_unspaced);
    if tight {
        format!("{first}{second}")
    } else {
        format!("{first} {second}")
    }
}

fn is_unspaced(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3FFFF
    )
}

#[cfg(test)]
mod tests {
    use super::{BlockKind, Segment, join, layout};
    use crate::image::Rect;
    use crate::preprocess::Grid;

    fn segment(x0: usize, y0: usize, width: usize, height: usize, text: &str) -> Segment {
        Segment {
            rect: Rect {
                x0,
                y0,
                x1: x0 + width,
                y1: y0 + height,
            },
            text: text.to_owned(),
            confidence: 0.9,
        }
    }

    fn texts(blocks: &[super::Block]) -> Vec<String> {
        blocks
            .iter()
            .map(|block| match &block.kind {
                BlockKind::Heading { level, text } => format!("h{level} {text}"),
                BlockKind::Paragraph { text } => format!("p {text}"),
                BlockKind::Table { rows } => format!("t {rows:?}"),
            })
            .collect()
    }

    #[test]
    fn two_columns_read_one_after_the_other_under_a_full_width_heading() {
        let segments = vec![
            segment(400, 300, 300, 48, "right two"),
            segment(0, 0, 700, 80, "Title"),
            segment(0, 160, 300, 48, "left one"),
            segment(400, 160, 300, 48, "right one"),
            segment(0, 230, 300, 48, "left two"),
            segment(400, 230, 300, 48, "right more"),
            segment(0, 300, 300, 48, "left three"),
            segment(0, 400, 200, 64, "Section"),
            segment(0, 500, 700, 48, "after"),
        ];
        assert_eq!(
            texts(&layout(segments, &[])),
            [
                "h1 Title",
                "p left one left two left three",
                "p right one right more right two",
                "h2 Section",
                "p after",
            ]
        );
    }

    #[test]
    fn segments_in_a_grid_become_cells_and_the_table_keeps_its_place() {
        let grid = Grid {
            rect: Rect {
                x0: 0,
                y0: 100,
                x1: 400,
                y1: 220,
            },
            rows: vec![100, 160, 219],
            columns: vec![0, 200, 399],
        };
        let segments = vec![
            segment(10, 110, 100, 40, "Region"),
            segment(210, 110, 100, 40, "Total"),
            segment(10, 170, 100, 40, "North"),
            segment(210, 170, 100, 40, "1,200"),
            segment(0, 0, 300, 40, "before"),
            segment(0, 300, 300, 40, "after"),
        ];
        assert_eq!(
            texts(&layout(segments, &[grid])),
            [
                "p before",
                r#"t [["Region", "Total"], ["North", "1,200"]]"#,
                "p after",
            ]
        );
    }

    #[test]
    fn the_pieces_of_a_tilted_line_join_from_left_to_right() {
        let segments = vec![
            segment(0, 100, 500, 40, "full width text"),
            segment(520, 97, 200, 40, "under both"),
            segment(0, 160, 300, 40, "next"),
        ];
        assert_eq!(
            texts(&layout(segments, &[])),
            ["p full width text under both next"]
        );
    }

    #[test]
    fn chinese_and_japanese_lines_join_with_no_space() {
        assert_eq!(join("今日は", "晴れ"), "今日は晴れ");
        assert_eq!(join("中文，", "abc"), "中文，abc");
        assert_eq!(join("한국어", "문장"), "한국어 문장");
        assert_eq!(join("two", "lines"), "two lines");
    }
}
