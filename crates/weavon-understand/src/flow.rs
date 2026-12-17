use weavon_ast::{Attr, Block};
use weavon_core::{Context, Result};
use weavon_pages::{DocumentSummary, Rect};

use crate::figures::{CaptionKind, caption_kind, figure_block};
use crate::inlines::{Bold, Lexicon, paragraph_inlines};
use crate::layout::Element;
use crate::lists::{self, ItemDraft, Marker, MarkerKind, parse_marker};
use crate::runs::union_all;
use crate::segments::{TextLine, cluster_lines};
use crate::{BlockKind, TableReport};

const HEADING_LEVELS: [(f32, i64); 2] = [(1.5, 1), (1.25, 2)];
const SIZE_HEADING_LEVEL: i64 = 3;
const BOLD_HEADING_LEVELS: [(f32, i64); 2] = [(1.05, 3), (0.95, 4)];
const MAX_HEADING_LINES: usize = 3;
const MAX_HEADING_WORDS: usize = 20;
const MAX_BOLD_HEADING_WORDS: usize = 12;
const SIZE_STEP: f32 = 0.5;
const LINE_GAP_EM: f32 = 0.4;
const PARAGRAPH_GAP_EM: f32 = 0.35;
const CODE_GAP_EM: f32 = 2.5;
const INDENT_EM: f32 = 0.8;
const MARGIN_EM: f32 = 0.5;
const SHORT_LINE_EM: f32 = 2.0;
const MAX_LOOKAHEAD: usize = 64;
const MAX_BLANK_CODE_LINES: usize = 8;
const MAX_CODE_INDENT: usize = 200;

pub(crate) struct Draft {
    pub(crate) block: Block,
    pub(crate) kind: BlockKind,
    pub(crate) bbox: Rect,
    pub(crate) caption: Option<CaptionKind>,
    pub(crate) table: Option<TableReport>,
}

impl Draft {
    pub(crate) fn new(block: Block, kind: BlockKind, bbox: Rect) -> Self {
        Self {
            block,
            kind,
            bbox,
            caption: None,
            table: None,
        }
    }
}

pub(crate) struct PageFacts<'a> {
    pub(crate) body: f32,
    pub(crate) summary: Option<&'a DocumentSummary>,
    pub(crate) lexicon: &'a Lexicon,
    pub(crate) max_list_depth: usize,
    pub(crate) check_table_sums: bool,
    pub(crate) context: &'a Context,
}

impl PageFacts<'_> {
    fn heading_level(&self, size: f32, bold: bool, lines: usize, words: usize) -> Option<i64> {
        let ratio = size / self.body;
        let larger = match self
            .summary
            .filter(|summary| summary.dominant_body_font_size().is_some())
        {
            Some(summary) => summary.is_heading_candidate(size),
            None => ratio >= DocumentSummary::HEADING_SIZE_RATIO,
        };
        if larger {
            let level = HEADING_LEVELS
                .iter()
                .find(|(minimum, _)| ratio >= *minimum)
                .map_or(SIZE_HEADING_LEVEL, |&(_, level)| level);
            return Some(level);
        }
        if !(bold && lines == 1 && words <= MAX_BOLD_HEADING_WORDS) {
            return None;
        }
        BOLD_HEADING_LEVELS
            .iter()
            .find(|(minimum, _)| ratio >= *minimum)
            .map(|&(_, level)| level)
    }
}

pub(crate) fn blocks(flow: Vec<Element<'_>>, facts: &PageFacts<'_>) -> Result<Vec<Draft>> {
    let mut segments = Vec::new();
    let mut others = Vec::new();
    for element in flow {
        match element {
            Element::Text(segment) => segments.push(segment),
            other => others.push(other),
        }
    }
    let mut items = cluster_lines(segments, |segment| segment.bbox)
        .into_iter()
        .filter_map(|line| TextLine::join(line).transpose())
        .map(|line| line.map(Element::Text))
        .collect::<Result<Vec<_>>>()?;
    items.extend(others);
    items.sort_by(|a, b| a.bbox().y0().total_cmp(&b.bbox().y0()));
    let mut drafts = Vec::new();
    let mut run = Vec::new();
    for item in items {
        match item {
            Element::Text(line) => run.push(line),
            Element::Image(image) => {
                drafts.extend(text_blocks(std::mem::take(&mut run), facts)?);
                drafts.push(Draft::new(
                    figure_block(image),
                    BlockKind::Figure,
                    image.bbox,
                ));
            }
            Element::Table(table) => {
                drafts.extend(text_blocks(std::mem::take(&mut run), facts)?);
                let bbox = table.bbox;
                let (block, report) = table.into_block(facts.lexicon, facts.check_table_sums)?;
                drafts.push(Draft {
                    table: Some(report),
                    ..Draft::new(block, BlockKind::Table, bbox)
                });
            }
        }
    }
    drafts.extend(text_blocks(run, facts)?);
    Ok(drafts)
}

struct Geometry {
    left: f32,
    right: f32,
    line_gap: f32,
}

impl Geometry {
    fn new(lines: &[TextLine<'_>]) -> Self {
        let mut starts: Vec<i64> = lines
            .iter()
            .map(|line| line.bbox.x0().round() as i64)
            .collect();
        starts.sort_unstable();
        let mut left = starts.first().copied().unwrap_or(0);
        let mut best = 0;
        for chunk in starts.chunk_by(|a, b| a == b) {
            if chunk.len() > best {
                best = chunk.len();
                left = chunk[0];
            }
        }
        let mut gaps: Vec<f32> = lines
            .windows(2)
            .map(|pair| (pair[1].bbox.y0() - pair[0].bbox.y1()).max(0.0))
            .collect();
        gaps.sort_by(f32::total_cmp);
        Self {
            left: left as f32,
            right: lines
                .iter()
                .map(|line| line.bbox.x1())
                .fold(f32::NEG_INFINITY, f32::max),
            line_gap: gaps.get(gaps.len() / 4).copied().unwrap_or(0.0),
        }
    }

    fn paragraph_gap(&self, size: f32) -> f32 {
        self.line_gap.min(LINE_GAP_EM * size) + PARAGRAPH_GAP_EM * size
    }
}

#[derive(Clone, Copy)]
enum GroupKind {
    Text,
    Code,
    Item {
        marker: Marker,
        marker_x: f32,
        text_x: f32,
    },
}

struct Group<'p> {
    kind: GroupKind,
    paragraphs: Vec<Vec<TextLine<'p>>>,
}

impl<'p> Group<'p> {
    fn new(kind: GroupKind, line: TextLine<'p>) -> Self {
        Self {
            kind,
            paragraphs: vec![vec![line]],
        }
    }

    fn push(&mut self, line: TextLine<'p>) {
        if let Some(paragraph) = self.paragraphs.last_mut() {
            paragraph.push(line);
        }
    }
}

struct Previous {
    bbox: Rect,
    size: f32,
    bold: bool,
    lead_in: bool,
}

fn text_blocks(lines: Vec<TextLine<'_>>, facts: &PageFacts<'_>) -> Result<Vec<Draft>> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let geometry = Geometry::new(&lines);
    let texts: Vec<String> = lines.iter().map(TextLine::text).collect();
    let markers: Vec<Option<Marker>> = texts.iter().map(|text| parse_marker(text)).collect();
    let starts: Vec<f32> = lines.iter().map(|line| line.bbox.x0()).collect();
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut previous: Option<Previous> = None;
    for (index, line) in lines.into_iter().enumerate() {
        facts.context.check_deadline()?;
        let size = line.size;
        let x0 = line.bbox.x0();
        let gap_break = previous
            .as_ref()
            .is_some_and(|before| line.bbox.y0() - before.bbox.y1() > geometry.paragraph_gap(size));
        let style_break = previous.as_ref().is_some_and(|before| {
            (before.size - size).abs() > SIZE_STEP || before.bold != line.style.bold
        });
        let short_before = previous.as_ref().is_none_or(|before| {
            before.lead_in || before.bbox.x1() < geometry.right - SHORT_LINE_EM * size
        });
        let indented = x0 - geometry.left >= INDENT_EM * size;
        let next = Previous {
            bbox: line.bbox,
            size,
            bold: line.style.bold,
            lead_in: texts[index].trim_end().ends_with(':'),
        };
        let last = groups.last_mut();
        if line.style.mono {
            match last {
                Some(group)
                    if matches!(group.kind, GroupKind::Code)
                        && previous.as_ref().is_some_and(|before| {
                            line.bbox.y0() - before.bbox.y1() <= CODE_GAP_EM * size
                        }) =>
                {
                    group.push(line);
                }
                _ => groups.push(Group::new(GroupKind::Code, line)),
            }
            previous = Some(next);
            continue;
        }
        let in_list = last
            .as_ref()
            .is_some_and(|group| matches!(group.kind, GroupKind::Item { .. }));
        let item = markers[index].filter(|marker| {
            let opens = marker.unambiguous
                || in_list
                || gap_break
                || style_break
                || short_before
                || indented;
            let decimal_or_bullet = match marker.kind {
                MarkerKind::Bullet => true,
                MarkerKind::Ordered { numbering, .. } => {
                    numbering.preferred.style == weavon_ast::ListNumberStyle::Decimal
                }
            };
            opens
                && (decimal_or_bullet
                    || continues_list(&groups, marker, x0, size)
                    || has_successor(&markers, &starts, index, size))
        });
        let last = groups.last_mut();
        if let Some(marker) = item {
            let text_x = line.x_at(marker.content_start);
            groups.push(Group::new(
                GroupKind::Item {
                    marker,
                    marker_x: x0,
                    text_x,
                },
                line,
            ));
        } else {
            match last {
                Some(group) if !style_break && continues_item(group, x0, size) => {
                    if gap_break {
                        group.paragraphs.push(vec![line]);
                    } else {
                        group.push(line);
                    }
                }
                Some(group)
                    if matches!(group.kind, GroupKind::Text)
                        && !gap_break
                        && !style_break
                        && !(indented
                            && previous.as_ref().is_some_and(|before| {
                                before.bbox.x0() - geometry.left < MARGIN_EM * before.size
                            })) =>
                {
                    group.push(line);
                }
                _ => groups.push(Group::new(GroupKind::Text, line)),
            }
        }
        previous = Some(next);
    }
    emit(groups, facts)
}

fn continues_item(group: &Group<'_>, x0: f32, size: f32) -> bool {
    match group.kind {
        GroupKind::Item { text_x, .. } => x0 >= text_x - MARGIN_EM * size,
        _ => false,
    }
}

fn continues_list(groups: &[Group<'_>], marker: &Marker, x0: f32, size: f32) -> bool {
    for group in groups.iter().rev().take(MAX_LOOKAHEAD) {
        let GroupKind::Item {
            marker: open,
            marker_x,
            ..
        } = group.kind
        else {
            return false;
        };
        if (marker_x - x0).abs() <= MARGIN_EM * size {
            return open.precedes(marker);
        }
    }
    false
}

fn has_successor(markers: &[Option<Marker>], starts: &[f32], index: usize, size: f32) -> bool {
    let (Some(Some(marker)), Some(&x0)) = (markers.get(index), starts.get(index)) else {
        return false;
    };
    for (next, &start) in markers
        .iter()
        .zip(starts)
        .skip(index + 1)
        .take(MAX_LOOKAHEAD)
    {
        if start < x0 - MARGIN_EM * size {
            return false;
        }
        if let Some(next) = next
            && (start - x0).abs() <= MARGIN_EM * size
        {
            return marker.precedes(next);
        }
    }
    false
}

fn line_text(lines: &[TextLine<'_>]) -> String {
    lines
        .iter()
        .map(TextLine::text)
        .collect::<Vec<_>>()
        .join(" ")
}

fn bbox_of<'a, 'p: 'a>(lines: impl IntoIterator<Item = &'a TextLine<'p>>) -> Result<Option<Rect>> {
    union_all(lines.into_iter().map(|line| line.bbox))
}

fn emit(groups: Vec<Group<'_>>, facts: &PageFacts<'_>) -> Result<Vec<Draft>> {
    let mut drafts = Vec::new();
    let mut items = Vec::new();
    for group in groups {
        let GroupKind::Item {
            marker, marker_x, ..
        } = group.kind
        else {
            flush_items(&mut items, &mut drafts, facts)?;
            drafts.extend(group_draft(group, facts)?);
            continue;
        };
        let Some(bbox) = bbox_of(group.paragraphs.iter().flatten())? else {
            continue;
        };
        let mut paragraphs = group.paragraphs;
        if let Some(first) = paragraphs.first_mut().and_then(|lines| lines.first_mut()) {
            *first = first.after(marker.content_start);
        }
        let single = paragraphs.len() == 1;
        let blocks = paragraphs
            .iter()
            .map(|lines| {
                let inlines = paragraph_inlines(lines, facts.lexicon, Bold::Keep);
                if single {
                    Block::Plain(inlines)
                } else {
                    Block::Para(inlines)
                }
            })
            .collect();
        items.push(ItemDraft {
            marker,
            marker_x,
            blocks,
            bbox,
        });
    }
    flush_items(&mut items, &mut drafts, facts)?;
    Ok(drafts)
}

fn flush_items(
    items: &mut Vec<ItemDraft>,
    drafts: &mut Vec<Draft>,
    facts: &PageFacts<'_>,
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    for list in lists::nest(std::mem::take(items), facts.body, facts.max_list_depth)? {
        let kind = if list.ordered {
            BlockKind::OrderedList
        } else {
            BlockKind::BulletList
        };
        drafts.push(Draft::new(list.block, kind, list.bbox));
    }
    Ok(())
}

fn group_draft(group: Group<'_>, facts: &PageFacts<'_>) -> Result<Option<Draft>> {
    let lines: Vec<TextLine<'_>> = group.paragraphs.into_iter().flatten().collect();
    let Some(bbox) = bbox_of(&lines)? else {
        return Ok(None);
    };
    if matches!(group.kind, GroupKind::Code) {
        return Ok(Some(Draft::new(
            Block::code_block(Attr::default(), code_text(&lines).into()),
            BlockKind::CodeBlock,
            bbox,
        )));
    }
    let text = line_text(&lines);
    let caption = caption_kind(&text);
    let words = text.split_whitespace().count();
    let sentence = text.trim_end().ends_with(['.', ',', ';']);
    let level = (caption.is_none()
        && !sentence
        && lines.len() <= MAX_HEADING_LINES
        && words <= MAX_HEADING_WORDS)
        .then(|| {
            let bold = lines.iter().all(|line| line.style.bold);
            facts.heading_level(lines[0].size, bold, lines.len(), words)
        })
        .flatten();
    let draft = match level {
        Some(level) => Draft::new(
            Block::header(
                level,
                Attr::default(),
                paragraph_inlines(&lines, facts.lexicon, Bold::Drop),
            ),
            BlockKind::Heading { level: level as u8 },
            bbox,
        ),
        None => Draft {
            caption,
            ..Draft::new(
                Block::Para(paragraph_inlines(&lines, facts.lexicon, Bold::Keep)),
                BlockKind::Paragraph,
                bbox,
            )
        },
    };
    Ok(Some(draft))
}

fn code_text(lines: &[TextLine<'_>]) -> String {
    let mut widths: Vec<f32> = lines
        .iter()
        .flat_map(|line| &line.runs)
        .filter_map(|run| {
            let count = run.text.chars().count();
            (count > 0).then(|| run.bbox.width() / count as f32)
        })
        .filter(|width| *width > 0.0)
        .collect();
    widths.sort_by(f32::total_cmp);
    let Some(&advance) = widths.get(widths.len() / 2) else {
        return line_text(lines);
    };
    let mut pitches: Vec<f32> = lines
        .windows(2)
        .map(|pair| pair[1].bbox.y0() - pair[0].bbox.y0())
        .filter(|pitch| *pitch > 0.0)
        .collect();
    pitches.sort_by(f32::total_cmp);
    let pitch = pitches.first().copied();
    let left = lines
        .iter()
        .map(|line| line.bbox.x0())
        .fold(f32::INFINITY, f32::min);
    let steps = |distance: f32, unit: f32, limit: usize| {
        ((distance / unit).round().max(0.0) as usize).min(limit)
    };
    let mut text = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            let distance = line.bbox.y0() - lines[index - 1].bbox.y0();
            let blank = pitch.map_or(0, |pitch| {
                steps(distance, pitch, MAX_BLANK_CODE_LINES + 1).saturating_sub(1)
            });
            text.push_str(&"\n".repeat(blank + 1));
        }
        text.push_str(&" ".repeat(steps(line.bbox.x0() - left, advance, MAX_CODE_INDENT)));
        for (position, run) in line.runs.iter().enumerate() {
            if position > 0 {
                let gap = run.bbox.x0() - line.runs[position - 1].bbox.x1();
                text.push_str(&" ".repeat(steps(gap, advance, MAX_CODE_INDENT)));
            }
            text.push_str(run.text);
        }
    }
    text
}
