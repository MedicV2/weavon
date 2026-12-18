use std::collections::BTreeSet;
use std::ops::Range;

use super::super::index::{DocxParagraph, PackagePart};
use super::super::runs::{Runs, groups};
use super::super::scan::{NodeKind, PartTree};
use super::tags::{Tag, TagKind, tokenize};
use super::{TemplateIssue, TemplateIssueKind};

const MAX_NESTING: usize = 64;

#[derive(Debug)]
pub(super) struct Unit {
    pub(super) range: Range<usize>,
    pub(super) first_paragraph: usize,
    pub(super) runs: Runs,
    pub(super) tags: Vec<Tag>,
    node: usize,
    lone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Inline,
    Rows,
    Paragraphs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TagAt {
    pub(super) unit: usize,
    pub(super) tag: usize,
}

#[derive(Debug)]
pub(super) struct Section {
    pub(super) name: String,
    pub(super) inverted: bool,
    pub(super) shape: Shape,
    pub(super) open: TagAt,
    pub(super) close: TagAt,
    pub(super) extent: Range<usize>,
    pub(super) body: Range<usize>,
}

#[derive(Debug)]
pub(super) enum Item {
    Unit(usize),
    Section { section: usize, items: Vec<Item> },
}

#[derive(Debug, Default)]
pub(super) struct PartTemplate {
    pub(super) units: Vec<Unit>,
    pub(super) sections: Vec<Section>,
    pub(super) items: Vec<Item>,
}

impl PartTemplate {
    pub(super) fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
}

pub(super) struct Found {
    pub(super) paragraph_index: usize,
    pub(super) offset: usize,
    pub(super) issue: TemplateIssue,
}

pub(super) fn read_part(
    part: &PackagePart,
    paragraphs: &[DocxParagraph],
    keys: &mut BTreeSet<String>,
    issues: &mut Vec<Found>,
) -> PartTemplate {
    let mut template = PartTemplate {
        units: read_units(part, paragraphs, keys, issues),
        ..PartTemplate::default()
    };
    let mut report = |tag: &Tag, kind: TemplateIssueKind| {
        if let Some(paragraph) = paragraphs.get(tag.paragraph_index) {
            issues.push(Found {
                paragraph_index: tag.paragraph_index,
                offset: tag.own_range.start,
                issue: TemplateIssue {
                    locator: paragraph.locator.clone(),
                    kind,
                },
            });
        }
    };
    let pairs = pair(&template.units, &mut report);
    for (open, close) in pairs {
        let Some(open_unit) = template.units.get(open.unit) else {
            continue;
        };
        let Some(tag) = open_unit.tags.get(open.tag) else {
            continue;
        };
        let placed = place(&part.tree, &template.units, open, close);
        let Some((shape, extent, body)) = placed else {
            let name = tag.name.clone();
            report(tag, TemplateIssueKind::Placement { name });
            continue;
        };
        let section = template.sections.len();
        template.sections.push(Section {
            name: tag.name.clone(),
            inverted: tag.kind == (TagKind::Open { inverted: true }),
            shape,
            open,
            close,
            extent,
            body,
        });
        for at in [open, close] {
            if let Some(tag) = template
                .units
                .get_mut(at.unit)
                .and_then(|unit| unit.tags.get_mut(at.tag))
            {
                tag.section = Some(section);
            }
        }
    }
    let (items, misplaced) = build_items(&template);
    template.items = items;
    for section in misplaced {
        if let Some(section) = template.sections.get(section)
            && let Some(unit) = template.units.get(section.open.unit)
            && let Some(tag) = unit.tags.get(section.open.tag)
        {
            let name = section.name.clone();
            report(tag, TemplateIssueKind::Placement { name });
        }
    }
    template
}

fn read_units(
    part: &PackagePart,
    paragraphs: &[DocxParagraph],
    keys: &mut BTreeSet<String>,
    issues: &mut Vec<Found>,
) -> Vec<Unit> {
    let nodes: Vec<usize> = part
        .tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.kind == NodeKind::Paragraph)
        .map(|(at, _)| at)
        .collect();
    let ranges: Vec<_> = paragraphs
        .iter()
        .map(|paragraph| paragraph.xml_range.clone())
        .collect();
    let mut units = Vec::new();
    for group in groups(&ranges) {
        let in_group = paragraphs.get(group.paragraphs.clone()).unwrap_or_default();
        if !in_group
            .iter()
            .any(|paragraph| paragraph.text.contains("{{"))
        {
            continue;
        }
        let Ok(runs) = Runs::read(&part.bytes, &part.path, &part.tree, &group) else {
            continue;
        };
        let mut tags = Vec::new();
        let mut segment_base = 0;
        for (own, paragraph) in in_group.iter().enumerate() {
            let segments: Vec<_> = runs.segments(own).collect();
            let tokens = tokenize(runs.text(own), &segments);
            for (offset, tag) in tokens.invalid {
                issues.push(Found {
                    paragraph_index: group.paragraphs.start + own,
                    offset,
                    issue: TemplateIssue {
                        locator: paragraph.locator.clone(),
                        kind: TemplateIssueKind::InvalidTag { tag },
                    },
                });
            }
            tags.extend(tokens.tags.into_iter().map(|tag| Tag {
                paragraph_index: group.paragraphs.start + own,
                segment: segment_base + tag.segment,
                ..tag
            }));
            segment_base += segments.len();
        }
        if tags.is_empty() {
            continue;
        }
        tags.sort_by_key(|tag| {
            runs.position(
                tag.paragraph_index - group.paragraphs.start,
                tag.own_range.start,
            )
        });
        keys.extend(tags.iter().map(|tag| tag.name.clone()));
        let text = runs.text(0);
        let lone = match tags.as_slice() {
            [tag] if group.paragraphs.len() == 1 => {
                text.get(tag.own_range.clone()) == Some(text.trim())
            }
            _ => false,
        };
        units.push(Unit {
            range: ranges
                .get(group.paragraphs.start)
                .cloned()
                .unwrap_or_default(),
            first_paragraph: group.paragraphs.start,
            runs,
            tags,
            node: nodes
                .get(group.paragraphs.start)
                .copied()
                .unwrap_or_default(),
            lone,
        });
    }
    units
}

fn pair(units: &[Unit], report: &mut impl FnMut(&Tag, TemplateIssueKind)) -> Vec<(TagAt, TagAt)> {
    let mut pairs = Vec::new();
    let mut open: Vec<TagAt> = Vec::new();
    for (u, unit) in units.iter().enumerate() {
        for (t, tag) in unit.tags.iter().enumerate() {
            let at = TagAt { unit: u, tag: t };
            match tag.kind {
                TagKind::Variable => {}
                TagKind::Open { .. } => open.push(at),
                TagKind::Close => {
                    let top = open.pop();
                    let top_name = top
                        .and_then(|top| units.get(top.unit)?.tags.get(top.tag))
                        .map(|tag| tag.name.as_str());
                    match (top, top_name) {
                        (Some(top), Some(name)) if name == tag.name => pairs.push((top, at)),
                        (Some(_), Some(name)) => {
                            let kind = TemplateIssueKind::Mismatched {
                                open: name.to_owned(),
                                close: tag.name.clone(),
                            };
                            report(tag, kind);
                        }
                        _ => {
                            let name = tag.name.clone();
                            report(tag, TemplateIssueKind::UnexpectedClose { name });
                        }
                    }
                }
            }
        }
    }
    for at in open {
        if let Some(tag) = units.get(at.unit).and_then(|unit| unit.tags.get(at.tag)) {
            let name = tag.name.clone();
            report(tag, TemplateIssueKind::Unclosed { name });
        }
    }
    pairs
}

fn place(
    tree: &PartTree,
    units: &[Unit],
    open: TagAt,
    close: TagAt,
) -> Option<(Shape, Range<usize>, Range<usize>)> {
    let (first, last) = (units.get(open.unit)?, units.get(close.unit)?);
    if open.unit == close.unit {
        let same_segment = first.tags.get(open.tag)?.segment == first.tags.get(close.tag)?.segment;
        return same_segment.then(|| (Shape::Inline, first.range.clone(), first.range.clone()));
    }
    let row = |unit: &Unit| tree.ancestor(unit.node, NodeKind::Row);
    let cell = |unit: &Unit| tree.ancestor(unit.node, NodeKind::Cell);
    let rows = row(first).zip(row(last)).filter(|&(a, b)| {
        let table = |row| tree.ancestor(row, NodeKind::Table);
        table(a).is_some() && table(a) == table(b)
    });
    if let Some((a, b)) = rows
        && cell(first) != cell(last)
    {
        let (a, b) = (tree.nodes.get(a)?, tree.nodes.get(b)?);
        let extent = a.range.start..b.range.end;
        return (a.parent_element_start == b.parent_element_start)
            .then(|| (Shape::Rows, extent.clone(), extent));
    }
    let (a, b) = (tree.nodes.get(first.node)?, tree.nodes.get(last.node)?);
    (first.lone && last.lone && a.parent_element_start == b.parent_element_start).then_some((
        Shape::Paragraphs,
        first.range.start..last.range.end,
        first.range.end..last.range.start,
    ))
}

struct Entry {
    range: Range<usize>,
    kind: EntryKind,
}

enum EntryKind {
    Section(usize),
    Unit(usize),
}

struct Frame {
    section: Option<usize>,
    tags: Option<(TagAt, TagAt)>,
    extent_end: usize,
    body: Range<usize>,
    items: Vec<Item>,
}

fn build_items(template: &PartTemplate) -> (Vec<Item>, Vec<usize>) {
    let tag_paragraphs: BTreeSet<usize> = template
        .sections
        .iter()
        .filter(|section| section.shape == Shape::Paragraphs)
        .flat_map(|section| [section.open.unit, section.close.unit])
        .collect();
    let mut entries: Vec<Entry> = template
        .sections
        .iter()
        .enumerate()
        .filter(|(_, section)| section.shape != Shape::Inline)
        .map(|(at, section)| Entry {
            range: section.extent.clone(),
            kind: EntryKind::Section(at),
        })
        .chain(
            template
                .units
                .iter()
                .enumerate()
                .filter(|(at, _)| !tag_paragraphs.contains(at))
                .map(|(at, unit)| Entry {
                    range: unit.range.clone(),
                    kind: EntryKind::Unit(at),
                }),
        )
        .collect();
    entries.sort_by_key(|entry| {
        let sections_first = match entry.kind {
            EntryKind::Section(section) => (0, section),
            EntryKind::Unit(unit) => (1, unit),
        };
        (
            entry.range.start,
            std::cmp::Reverse(entry.range.end),
            sections_first,
        )
    });
    let mut misplaced = Vec::new();
    let mut stack = vec![Frame {
        section: None,
        tags: None,
        extent_end: usize::MAX,
        body: 0..usize::MAX,
        items: Vec::new(),
    }];
    for entry in entries {
        while stack.len() > 1
            && stack
                .last()
                .is_some_and(|top| entry.range.start >= top.extent_end)
        {
            close_frame(&mut stack);
        }
        let deep = stack.len() > MAX_NESTING;
        let Some(top) = stack.last_mut() else {
            break;
        };
        let inside = top.body.start <= entry.range.start && entry.range.end <= top.body.end;
        match entry.kind {
            EntryKind::Section(at) => {
                let Some(section) = template.sections.get(at) else {
                    continue;
                };
                let nested = top
                    .tags
                    .is_none_or(|(open, close)| open < section.open && section.close < close);
                if !inside || !nested || deep {
                    misplaced.push(at);
                    continue;
                }
                stack.push(Frame {
                    section: Some(at),
                    tags: Some((section.open, section.close)),
                    extent_end: entry.range.end,
                    body: section.body.clone(),
                    items: Vec::new(),
                });
            }
            EntryKind::Unit(unit) if inside => top.items.push(Item::Unit(unit)),
            EntryKind::Unit(_) => {}
        }
    }
    while stack.len() > 1 {
        close_frame(&mut stack);
    }
    let items = stack.pop().map(|root| root.items).unwrap_or_default();
    (items, misplaced)
}

fn close_frame(stack: &mut Vec<Frame>) {
    if let Some(frame) = stack.pop()
        && let (Some(section), Some(parent)) = (frame.section, stack.last_mut())
    {
        parent.items.push(Item::Section {
            section,
            items: frame.items,
        });
    }
}
