use super::{NodeKind, NodePath, NodeRef, Poll, SourceMap, SourceSpan};
use crate::slicing::EditExt as _;
use crate::slicing::SliceExt as _;
use crate::{Block, Inline, Pandoc};

/// One record of a [`SpanRecorder`].
#[derive(Debug, Clone)]
struct Record {
    kind: NodeKind,
    span: SourceSpan,
    children: Vec<Record>,
}

/// The number of nodes that the alignment looks ahead for a record. A
/// larger number skips more nodes that a later step added, at more risk of a
/// wrong match.
const LOOK_AHEAD: usize = 32;

/// Collects the spans of nodes while a reader parses, and makes a
/// [`SourceMap`] for the finished tree.
///
/// A reader calls [`SpanRecorder::record`] after it makes a node, so a
/// container comes after its children (post-order). The recorder nests the
/// records by span containment: a record holds the records before it whose
/// spans are inside its span. A reader that tries a parse and then goes back
/// calls [`SpanRecorder::mark`] before the try and
/// [`SpanRecorder::truncate`] when the try fails.
///
/// A reader can record only some nodes, for example blocks, links and code.
/// The alignment skips the nodes without a record.
#[derive(Debug, Clone, Default)]
pub struct SpanRecorder {
    roots: Vec<Record>,
    /// The number of records, with nested records.
    count: usize,
    /// The number of roots that later records do not nest into (see
    /// [`SpanRecorder::seal`]).
    floor: usize,
}

/// A position in a [`SpanRecorder`] for [`SpanRecorder::truncate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecorderMark {
    roots: usize,
}

impl SpanRecorder {
    /// Makes an empty recorder.
    pub fn new() -> Self {
        SpanRecorder::default()
    }

    /// Returns the number of records.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` when the recorder has no record.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Returns a mark for [`SpanRecorder::truncate`].
    pub fn mark(&self) -> RecorderMark {
        RecorderMark {
            roots: self.roots.len(),
        }
    }

    /// Removes the records after a mark.
    pub fn truncate(&mut self, mark: RecorderMark) {
        while self.roots.len() > mark.roots {
            if let Some(record) = self.roots.pop() {
                self.count -= count(&record);
            }
        }
        self.floor = self.floor.min(self.roots.len());
    }

    /// Records a node that the reader made from the text of `span`. The
    /// records before it with a span inside `span` become its children.
    pub fn record(&mut self, kind: NodeKind, span: SourceSpan) {
        self.count += 1;
        let mut first = self.roots.len();
        while first > self.floor && span.contains_span(self.roots.at(first - 1).span) {
            first -= 1;
        }
        let children = self.roots.split_from(first);
        let record = Record {
            kind,
            span,
            children,
        };
        // A reader that records a container before its children: a span
        // strictly inside the last record goes into that record.
        if record.children.is_empty()
            && self.roots.len() > self.floor
            && let Some(last) = self.roots.last_mut()
            && last.span.contains_span(span)
            && last.span != span
        {
            nest(last, record);
            return;
        }
        self.roots.push(record);
    }

    /// Records a node at its place in the records so far: in the deepest
    /// record that holds its span, after the records that start before it.
    /// The records after it that its span holds become its children. A
    /// reader calls it for a node that it makes after the containers of the
    /// node, for example an inline of a paragraph that it parses at the end.
    ///
    /// The search assumes that the records of each level are in document
    /// order, so it takes `O(depth × log n)` time.
    pub fn record_nested(&mut self, kind: NodeKind, span: SourceSpan) {
        self.count += 1;
        insert_sorted(
            &mut self.roots,
            Record {
                kind,
                span,
                children: Vec::new(),
            },
        );
    }

    /// Records a block with its kind.
    pub fn record_block(&mut self, block: &Block, span: SourceSpan) {
        self.record(NodeKind::of_block(block), span);
    }

    /// Records an inline with its kind.
    pub fn record_inline(&mut self, inline: &Inline, span: SourceSpan) {
        self.record(NodeKind::of_inline(inline), span);
    }

    /// Stops the nesting of later records into the records before this
    /// call. A reader calls it between two independent parts of a document,
    /// for example between the body and the footnotes.
    pub fn seal(&mut self) {
        self.floor = self.roots.len();
    }

    /// Matches the records to the nodes of a finished tree and returns the
    /// spans by node path.
    pub fn finish(self, blocks: &[Block]) -> SourceMap {
        self.finish_with_check(blocks, &mut || true)
            .unwrap_or_default()
    }

    /// Matches the records like [`SpanRecorder::finish`] and calls `check`
    /// while it works. Returns `None` when `check` returns `false`.
    pub fn finish_with_check(
        self,
        blocks: &[Block],
        check: &mut dyn FnMut() -> bool,
    ) -> Option<SourceMap> {
        let mut map = SourceMap::new();
        let nodes: Vec<NodeRef<'_>> = blocks.iter().map(NodeRef::Block).collect();
        let mut path = NodePath::root();
        let mut poll = Poll::new(usize::MAX, check);
        align(&self.roots, &nodes, &mut path, &mut map, &mut poll);
        (!poll.budget.stopped()).then_some(map)
    }

    /// Matches the records to a finished document.
    pub fn finish_document(self, doc: &Pandoc) -> SourceMap {
        self.finish(&doc.blocks)
    }
}

fn count(record: &Record) -> usize {
    1 + record.children.iter().map(count).sum::<usize>()
}

/// Puts a record into a list in document order, or into the record of the
/// list that holds its span.
fn insert_sorted(list: &mut Vec<Record>, mut record: Record) {
    let at = list.partition_point(|r| r.span.start <= record.span.start);
    // The record before the place, or a record with the same start, can
    // hold the new record.
    for candidate in [at.checked_sub(1), Some(at)].into_iter().flatten() {
        if let Some(container) = list.get_mut(candidate)
            && container.span.contains_span(record.span)
        {
            insert_sorted(&mut container.children, record);
            return;
        }
    }
    // The records after the place that the new span holds become children.
    let mut end = at;
    while end < list.len() && record.span.contains_span(list.at(end).span) {
        end += 1;
    }
    let first = if at > 0 && record.span.contains_span(list.at(at - 1).span) {
        at - 1
    } else {
        at
    };
    record.children = list.drain(first..end).collect();
    list.insert_at(first, record);
}

/// Puts a record into the deepest last descendant of `parent` that holds
/// its span.
fn nest(parent: &mut Record, record: Record) {
    match parent.children.last_mut() {
        Some(last) if last.span.contains_span(record.span) && last.span != record.span => {
            nest(last, record);
        }
        _ => parent.children.push(record),
    }
}

/// A node of the tree with its path below the node that the alignment
/// visits.
struct Target<'a> {
    steps: Vec<u32>,
    node: NodeRef<'a>,
}

/// Replaces each part node (an item, a cell and so on) by its children, as
/// long as the records have no record of that part kind.
fn flatten_targets<'a>(nodes: &[NodeRef<'a>], keep: &dyn Fn(NodeKind) -> bool) -> Vec<Target<'a>> {
    let mut out = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        let step = u32::try_from(index).unwrap_or(u32::MAX);
        let kind = node.kind();
        if kind.is_part() && !keep(kind) {
            for inner in flatten_targets(&node.children(), keep) {
                let mut steps = Vec::with_capacity(inner.steps.len() + 1);
                steps.push(step);
                steps.extend(inner.steps);
                out.push(Target {
                    steps,
                    node: inner.node,
                });
            }
        } else {
            out.push(Target {
                steps: vec![step],
                node: *node,
            });
        }
    }
    out
}

/// Replaces each part record whose kind is not in the tree by its children.
fn flatten_records<'r>(records: &'r [Record], keep: &dyn Fn(NodeKind) -> bool) -> Vec<&'r Record> {
    let mut out = Vec::with_capacity(records.len());
    for record in records {
        if record.kind.is_part() && !keep(record.kind) {
            out.extend(flatten_records(&record.children, keep));
        } else {
            out.push(record);
        }
    }
    out
}

/// The part kinds of one level of a tree: the parts of the level and the
/// parts in its parts. Each node of the level and of its parts is visited
/// once, so the check of a kind takes constant time, not a new scan.
#[derive(Default)]
struct PartKinds(Vec<NodeKind>);

impl PartKinds {
    fn of_nodes(nodes: &[NodeRef<'_>]) -> Self {
        fn walk(nodes: &[NodeRef<'_>], out: &mut PartKinds) {
            for node in nodes {
                let kind = node.kind();
                if kind.is_part() {
                    out.add(kind);
                    walk(&node.children(), out);
                }
            }
        }
        let mut out = PartKinds::default();
        walk(nodes, &mut out);
        out
    }

    fn of_records(records: &[Record]) -> Self {
        fn walk(records: &[Record], out: &mut PartKinds) {
            for record in records {
                if record.kind.is_part() {
                    out.add(record.kind);
                    walk(&record.children, out);
                }
            }
        }
        let mut out = PartKinds::default();
        walk(records, &mut out);
        out
    }

    fn add(&mut self, kind: NodeKind) {
        if !self.0.contains(&kind) {
            self.0.push(kind);
        }
    }

    fn has(&self, kind: NodeKind) -> bool {
        self.0.contains(&kind)
    }
}

fn align(
    records: &[Record],
    nodes: &[NodeRef<'_>],
    path: &mut NodePath,
    map: &mut SourceMap,
    poll: &mut Poll<'_>,
) {
    if records.is_empty() || nodes.is_empty() {
        return;
    }
    // A part level stays when both sides have it; else both sides use the
    // children of the parts.
    let (record_parts, node_parts) = (PartKinds::of_records(records), PartKinds::of_nodes(nodes));
    let targets = flatten_targets(nodes, &|kind| record_parts.has(kind));
    let records = flatten_records(records, &|kind| node_parts.has(kind));
    let mut cursor = 0;
    for record in records {
        if !poll.keep_going() {
            return;
        }
        // Inline records are sparse (a reader can record only links and
        // code), so they look at each later inline of the parent.
        let window = if record.kind.is_inline() {
            usize::MAX
        } else {
            LOOK_AHEAD
        };
        let Some((index, target)) = targets
            .iter()
            .enumerate()
            .skip(cursor)
            .take(window)
            .find(|(_, target)| record.kind.matches(target.node.kind()))
        else {
            continue;
        };
        cursor = index + 1;
        let depth = path.0.len();
        path.0.extend_from_slice(&target.steps);
        map.insert(path.clone(), target.node.kind(), record.span);
        align(&record.children, &target.node.children(), path, map, poll);
        path.0.truncate(depth);
    }
}
