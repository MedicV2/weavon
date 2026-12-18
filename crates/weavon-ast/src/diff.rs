//! Semantic diff of two documents.
//!
//! [`diff_documents`] compares two documents in two stages:
//!
//! 1. It aligns the two lists of blocks. Two blocks match when they are
//!    equal. Between matches, it pairs an old block with a new block of the
//!    same kind and with similar words. For a pair of `Div`, `BlockQuote`,
//!    `BulletList`, `OrderedList` or `Table` blocks, it compares the
//!    content (list items, table rows and table cells) in the same way.
//! 2. In a pair of `Para`, `Plain` or `Header` blocks, it splits the inlines
//!    into words, spaces and formatted units, and aligns these units.
//!
//! The result is a normal document. Inserted and deleted text is in a `Span`
//! with the class `insertion` or `deletion`, the same form that the Pandoc
//! DOCX reader gives for tracked changes. An inserted or deleted block is in a
//! `Div` with the same classes. Each mark has the `author` and `date` pairs
//! from [`DiffOptions`], when they are set.
//!
//! The alignment uses the Myers algorithm. It stops at a fixed edit distance
//! and a fixed number of comparisons. All searches of one diff also share
//! one total budget of comparisons. After a stop, the remaining part is one
//! deletion and one insertion, so the time and memory stay bounded for all
//! inputs. The result is deterministic. [`diff_documents_with_check`] also
//! calls a check at regular intervals, so a server can stop a diff when its
//! deadline passes or its cancel token is set.
//!
//! ```
//! use weavon_ast::diff::{DiffOptions, diff_documents, render_criticmarkup_diff};
//! use weavon_ast::{Block, Inline, Pandoc};
//!
//! fn doc(words: &[&str]) -> Pandoc {
//!     let mut inlines = Vec::new();
//!     for word in words {
//!         if !inlines.is_empty() {
//!             inlines.push(Inline::Space);
//!         }
//!         inlines.push(Inline::Str((*word).into()));
//!     }
//!     Pandoc { meta: Default::default(), blocks: vec![Block::Para(inlines)] }
//! }
//!
//! let result = diff_documents(
//!     &doc(&["a", "red", "door"]),
//!     &doc(&["a", "blue", "door"]),
//!     &DiffOptions::default(),
//! );
//! assert_eq!(result.stats.blocks_modified, 1);
//! assert_eq!(render_criticmarkup_diff(&result.document), "a {~~red~>blue~~} door");
//! ```

use crate::slicing::SliceExt as _;

mod criticmarkup;

use std::fmt;
use std::mem::discriminant;

use crate::align::{
    BlockHashes, Budget, Edit, MIN_SIMILARITY_PERCENT, NoteBodies, SearchLimits, SpacelessTokens,
    StructuralHash, contains_spaceless_script, dice_percent, key, myers, word_bag, word_count,
};
use crate::walk::Walkable;
use crate::{
    Attr, Block, Caption, Cell, Inline, Pandoc, Row, Table, TableBody, TableFoot, TableHead, Text,
};

pub use criticmarkup::render_criticmarkup_diff;

/// The class of an inserted `Span` or `Div`.
pub const INSERTION_CLASS: &str = "insertion";
/// The class of a deleted `Span` or `Div`.
pub const DELETION_CLASS: &str = "deletion";

/// The settings of a diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffOptions {
    /// The value of the `author` pair of each mark. `None` writes no pair.
    pub author: Option<Text>,
    /// The value of the `date` pair of each mark. `None` writes no pair.
    pub date: Option<Text>,
    /// Compare the words of a changed `Para`, `Plain` or `Header`. When this
    /// is `false`, a changed block becomes a deleted block and an inserted
    /// block.
    pub word_level: bool,
}

impl Default for DiffOptions {
    fn default() -> Self {
        DiffOptions {
            author: None,
            date: None,
            word_level: true,
        }
    }
}

/// The counts of a diff.
///
/// The block counts are for the top-level blocks of the documents. Thus
/// `blocks_unchanged + blocks_removed + blocks_modified` is the number of old
/// blocks, and `blocks_unchanged + blocks_added + blocks_modified` is the
/// number of new blocks. The word counts are for all levels. A word is a
/// `Str`, or a word in code, math or raw text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DiffStats {
    /// Top-level blocks that are the same in the two documents.
    pub blocks_unchanged: usize,
    /// Top-level blocks that only the new document has.
    pub blocks_added: usize,
    /// Top-level blocks that only the old document has.
    pub blocks_removed: usize,
    /// Top-level old blocks that have a changed new block.
    pub blocks_modified: usize,
    /// Words in insertion marks.
    pub words_added: usize,
    /// Words in deletion marks.
    pub words_removed: usize,
}

/// The result of [`diff_documents`].
#[derive(Debug, Clone, PartialEq)]
pub struct DiffResult {
    /// The new document with insertion and deletion marks. The metadata is
    /// the metadata of the new document.
    pub document: Pandoc,
    /// The counts of the changes.
    pub stats: DiffStats,
}

/// The error of [`diff_documents_with_check`] when the check stops the diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffCancelled;

impl fmt::Display for DiffCancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The diff was stopped before it completed.")
    }
}

impl std::error::Error for DiffCancelled {}

/// Compares two documents and returns the new document with change marks.
pub fn diff_documents(old: &Pandoc, new: &Pandoc, options: &DiffOptions) -> DiffResult {
    run(old, new, options, &mut || true).0
}

/// Compares two documents like [`diff_documents`], and calls `check` at
/// regular intervals during the work.
///
/// # Errors
///
/// Returns [`DiffCancelled`] when `check` returns `false`. A server can
/// give a check that reads a cancel token or a deadline.
pub fn diff_documents_with_check(
    old: &Pandoc,
    new: &Pandoc,
    options: &DiffOptions,
    check: &mut dyn FnMut() -> bool,
) -> Result<DiffResult, DiffCancelled> {
    match run(old, new, options, check) {
        (_, true) => Err(DiffCancelled),
        (result, false) => Ok(result),
    }
}

/// Runs a diff. The flag is `true` when `check` stopped it.
fn run(
    old: &Pandoc,
    new: &Pandoc,
    options: &DiffOptions,
    check: &mut dyn FnMut() -> bool,
) -> (DiffResult, bool) {
    let mut differ = Differ {
        hashes: BlockHashes::new(NoteBodies::Hash),
        options,
        words_added: 0,
        words_removed: 0,
        changes: 0,
        budget: Budget::new(TOTAL_WORK, check),
    };
    let (blocks, counts) = if differ.budget.stopped() {
        (Vec::new(), Counts::default())
    } else {
        differ.blocks(&old.blocks, &new.blocks, false)
    };
    let result = DiffResult {
        document: Pandoc {
            meta: new.meta.clone(),
            blocks,
        },
        stats: DiffStats {
            blocks_unchanged: counts.unchanged,
            blocks_added: counts.added,
            blocks_removed: counts.removed,
            blocks_modified: counts.modified,
            words_added: differ.words_added,
            words_removed: differ.words_removed,
        },
    };
    (result, differ.budget.stopped())
}

// ---------------------------------------------------------------------------
// Alignment

const SEARCH: SearchLimits = SearchLimits {
    max_edit_distance: 1024,
    max_work: 20_000_000,
};
const TOTAL_WORK: usize = 200_000_000;
/// The number of new items that the pairing examines for each old item.
const PAIR_WINDOW: usize = 4;

/// One step of an alignment.
enum Step<'a, T> {
    /// The old item and the new item are equal.
    Same(&'a T),
    /// The new item is a changed form of the old item.
    Pair(&'a T, &'a T),
    /// Only the old list has the item.
    Old(&'a T),
    /// Only the new list has the item.
    New(&'a T),
}

impl<T> Clone for Step<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Step<'_, T> {}

/// Aligns two lists. `pair` tells if an old item and a new item between two
/// matches are one changed item. Its last argument is `true` when the gap has
/// exactly one old item and one new item. `unequal` tells that the lists are
/// known to differ, so that two lists of one item need no comparison. With
/// `hashes`, two items whose hashes differ need no deep comparison.
fn align<'a, T: PartialEq + StructuralHash>(
    old: &'a [T],
    new: &'a [T],
    pair: &mut dyn FnMut(&T, &T, bool) -> bool,
    budget: &mut Budget<'_>,
    mut hashes: Option<&mut BlockHashes<'a>>,
    unequal: bool,
) -> Vec<Step<'a, T>> {
    let known = unequal && old.len() == 1 && new.len() == 1;
    let shorter = if known { 0 } else { old.len().min(new.len()) };
    let mut equal = |a: &'a T, b: &'a T| {
        hashes
            .as_deref_mut()
            .is_none_or(|hashes| hashes.key(a) == hashes.key(b))
            && a == b
    };
    let prefix = (0..shorter)
        .take_while(|&i| equal(old.at(i), new.at(i)))
        .count();
    let suffix = (0..shorter - prefix)
        .take_while(|&i| equal(old.at(old.len() - 1 - i), new.at(new.len() - 1 - i)))
        .count();
    let (n, m) = (old.len() - prefix - suffix, new.len() - prefix - suffix);
    budget.spend(old.len() + new.len());
    if budget.stopped() {
        return Vec::new();
    }
    if n == 0 && m == 0 {
        return new.iter().map(Step::Same).collect();
    }
    let old_mid = old.at(prefix..old.len() - suffix);
    let new_mid = new.at(prefix..new.len() - suffix);
    let edits = if n == 0 {
        vec![Edit::New; m]
    } else if m == 0 {
        vec![Edit::Old; n]
    } else {
        let mut keys = |items: &'a [T]| -> Vec<u64> {
            if known {
                return Vec::new();
            }
            items
                .iter()
                .map(|item| match hashes.as_deref_mut() {
                    Some(hashes) => hashes.key(item),
                    None => key(item, NoteBodies::Hash),
                })
                .collect()
        };
        let (old_keys, new_keys) = (keys(old_mid), keys(new_mid));
        let same = |i: usize, j: usize| {
            !known && old_keys.copy_at(i) == new_keys.copy_at(j) && old_mid.at(i) == new_mid.at(j)
        };
        let edits = myers(n, m, SEARCH, budget, same);
        if budget.stopped() {
            return Vec::new();
        }
        edits.unwrap_or_else(|| {
            let mut edits = vec![Edit::Old; n];
            edits.resize(n + m, Edit::New);
            edits
        })
    };

    let mut steps: Vec<Step<'a, T>> = Vec::with_capacity(old.len().max(new.len()));
    steps.extend(new.at(..prefix).iter().map(Step::Same));
    let (mut i, mut j) = (prefix, prefix);
    let mut edits = edits.into_iter().peekable();
    while let Some(edit) = edits.next() {
        if edit == Edit::Same {
            steps.push(Step::Same(new.at(j)));
            i += 1;
            j += 1;
            continue;
        }
        // A gap: the edits up to the next `Same`.
        let (start_i, start_j) = (i, j);
        let mut edit = Some(edit);
        while let Some(current) = edit {
            // The gap holds no `Same` edit.
            if current == Edit::Old {
                i += 1;
            } else {
                j += 1;
            }
            edit = edits.next_if(|next| *next != Edit::Same);
        }
        pair_gap(old.at(start_i..i), new.at(start_j..j), pair, &mut steps);
    }
    steps.extend(new.at(new.len() - suffix..).iter().map(Step::Same));
    steps
}

/// Pairs the old items and the new items of a gap in order. Each old item
/// can pair with one of the next [`PAIR_WINDOW`] new items.
fn pair_gap<'a, T>(
    old: &'a [T],
    new: &'a [T],
    pair: &mut dyn FnMut(&T, &T, bool) -> bool,
    steps: &mut Vec<Step<'a, T>>,
) {
    let one_to_one = old.len() == 1 && new.len() == 1;
    let mut next = 0;
    for old_item in old {
        let end = (next + PAIR_WINDOW).min(new.len());
        match (next..end).find(|&j| pair(old_item, &new[j], one_to_one)) {
            Some(j) => {
                steps.extend(new.at(next..j).iter().map(Step::New));
                steps.push(Step::Pair(old_item, &new[j]));
                next = j + 1;
            }
            None => steps.push(Step::Old(old_item)),
        }
    }
    steps.extend(new.at(next..).iter().map(Step::New));
}

fn has_spaceless_str(inlines: &[Inline]) -> bool {
    inlines
        .iter()
        .any(|inline| matches!(inline, Inline::Str(text) if contains_spaceless_script(text)))
}

fn split_spaceless_inlines(inlines: &[Inline]) -> Vec<Inline> {
    let mut out = Vec::with_capacity(inlines.len());
    for inline in inlines {
        if let Inline::Str(text) = inline
            && contains_spaceless_script(text)
        {
            for token in SpacelessTokens::new(text) {
                out.push(Inline::Str(token.into()));
            }
        } else {
            out.push(inline.clone());
        }
    }
    out
}

fn merge_adjacent_strs(inlines: &mut Vec<Inline>) {
    enum StrRun {
        Empty,
        Single(Text),
        Merged(String),
    }

    fn flush_run(run: &mut StrRun, out: &mut Vec<Inline>) {
        match std::mem::replace(run, StrRun::Empty) {
            StrRun::Empty => {}
            StrRun::Single(text) => out.push(Inline::Str(text)),
            StrRun::Merged(buf) => out.push(Inline::Str(buf.into())),
        }
    }

    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    let mut run = StrRun::Empty;
    for inline in std::mem::take(inlines) {
        if let Inline::Str(next) = inline {
            match &mut run {
                StrRun::Empty => run = StrRun::Single(next),
                StrRun::Single(prev) => {
                    let mut buf = String::with_capacity(prev.len() + next.len());
                    buf.push_str(prev);
                    buf.push_str(&next);
                    run = StrRun::Merged(buf);
                }
                StrRun::Merged(buf) => buf.push_str(&next),
            }
        } else {
            flush_run(&mut run, &mut out);
            out.push(inline);
        }
    }
    flush_run(&mut run, &mut out);
    *inlines = out;
}

/// Returns `true` when the word sets of `a` and `b` have a Dice coefficient
/// of at least [`MIN_SIMILARITY_PERCENT`].
fn similar<T: Walkable>(a: &[T], b: &[T]) -> bool {
    dice_percent(&word_bag(a), &word_bag(b)) >= MIN_SIMILARITY_PERCENT
}

// ---------------------------------------------------------------------------
// Diff

#[derive(Default)]
struct Counts {
    unchanged: usize,
    added: usize,
    removed: usize,
    modified: usize,
}

struct Differ<'d, 'o, 'c> {
    /// The hashes of the blocks of the two documents.
    hashes: BlockHashes<'d>,
    options: &'o DiffOptions,
    words_added: usize,
    words_removed: usize,
    /// The number of marks so far.
    changes: usize,
    budget: Budget<'c>,
}

impl<'d> Differ<'d, '_, '_> {
    fn mark(&self, class: &str) -> Attr {
        let mut attributes = Vec::new();
        if let Some(author) = &self.options.author {
            attributes.push(("author".into(), author.clone()));
        }
        if let Some(date) = &self.options.date {
            attributes.push(("date".into(), date.clone()));
        }
        Attr::new("", vec![class.into()], attributes)
    }

    fn removed_blocks(&mut self, blocks: &[Block]) -> Block {
        self.changes += 1;
        self.words_removed += word_count(blocks);
        Block::div(self.mark(DELETION_CLASS), blocks.to_vec())
    }

    fn added_blocks(&mut self, blocks: &[Block]) -> Block {
        self.changes += 1;
        self.words_added += word_count(blocks);
        Block::div(self.mark(INSERTION_CLASS), blocks.to_vec())
    }

    /// Diffs two block lists. `unequal` tells that they are known to differ.
    fn blocks(
        &mut self,
        old: &'d [Block],
        new: &'d [Block],
        unequal: bool,
    ) -> (Vec<Block>, Counts) {
        let mut pair = |a: &Block, b: &Block, one_to_one: bool| {
            discriminant(a) == discriminant(b)
                && (one_to_one || similar(std::slice::from_ref(a), std::slice::from_ref(b)))
        };
        let mut out = Vec::with_capacity(new.len());
        let mut counts = Counts::default();
        let pair_differs = old.len() == 1 && new.len() == 1;
        for step in align(
            old,
            new,
            &mut pair,
            &mut self.budget,
            Some(&mut self.hashes),
            unequal,
        ) {
            if !self.budget.spend(1) && self.budget.stopped() {
                break;
            }
            match step {
                Step::Same(block) => {
                    counts.unchanged += 1;
                    out.push(block.clone());
                }
                Step::Old(block) => {
                    counts.removed += 1;
                    out.push(self.removed_blocks(std::slice::from_ref(block)));
                }
                Step::New(block) => {
                    counts.added += 1;
                    out.push(self.added_blocks(std::slice::from_ref(block)));
                }
                Step::Pair(old_block, new_block) => {
                    let before = self.changes;
                    self.changed_block(old_block, new_block, &mut out, pair_differs);
                    if self.changes > before {
                        counts.modified += 1;
                    } else {
                        counts.unchanged += 1;
                    }
                }
            }
        }
        (out, counts)
    }

    fn changed_block(
        &mut self,
        old: &'d Block,
        new: &'d Block,
        out: &mut Vec<Block>,
        unequal: bool,
    ) {
        let word_level = self.options.word_level;
        let block = match (old, new) {
            (Block::Para(a), Block::Para(b)) if word_level => Block::Para(self.inlines(a, b)),
            (Block::Plain(a), Block::Plain(b)) if word_level => Block::Plain(self.inlines(a, b)),
            (Block::Header(a), Block::Header(b)) if word_level && a.0 == b.0 => {
                Block::header(b.0, b.1.clone(), self.inlines(&a.2, &b.2))
            }
            (Block::Div(a), Block::Div(b)) if a.0 == b.0 => {
                Block::div(b.0.clone(), self.blocks(&a.1, &b.1, unequal).0)
            }
            (Block::BlockQuote(a), Block::BlockQuote(b)) => {
                Block::BlockQuote(self.blocks(a, b, unequal).0)
            }
            (Block::BulletList(a), Block::BulletList(b)) => {
                Block::BulletList(self.items(a, b, unequal))
            }
            (Block::OrderedList(a), Block::OrderedList(b)) if a.0 == b.0 => {
                Block::ordered_list(b.0, self.items(&a.1, &b.1, unequal))
            }
            (Block::Table(a), Block::Table(b)) if same_table_shape(a, b) => {
                Block::Table(Box::new(self.table(a, b)))
            }
            _ => {
                let removed = self.removed_blocks(std::slice::from_ref(old));
                out.push(removed);
                self.added_blocks(std::slice::from_ref(new))
            }
        };
        out.push(block);
    }

    fn items(
        &mut self,
        old: &'d [Vec<Block>],
        new: &'d [Vec<Block>],
        unequal: bool,
    ) -> Vec<Vec<Block>> {
        let mut pair = |a: &Vec<Block>, b: &Vec<Block>, one_to_one: bool| {
            one_to_one || similar(a.as_slice(), b.as_slice())
        };
        let pair_differs = old.len() == 1 && new.len() == 1;
        align(
            old,
            new,
            &mut pair,
            &mut self.budget,
            Some(&mut self.hashes),
            unequal,
        )
        .into_iter()
        .map(|step| match step {
            Step::Same(item) => item.clone(),
            Step::Old(item) => vec![self.removed_blocks(item)],
            Step::New(item) => vec![self.added_blocks(item)],
            Step::Pair(a, b) => self.blocks(a, b, pair_differs).0,
        })
        .collect()
    }

    fn table(&mut self, old: &'d Table, new: &'d Table) -> Table {
        let bodies = old
            .bodies
            .iter()
            .zip(&new.bodies)
            .map(|(a, b)| TableBody {
                attr: b.attr.clone(),
                row_head_columns: b.row_head_columns,
                head: self.rows(&a.head, &b.head),
                body: self.rows(&a.body, &b.body),
            })
            .collect();
        Table {
            attr: new.attr.clone(),
            caption: Caption {
                short: new.caption.short.clone(),
                long: self.blocks(&old.caption.long, &new.caption.long, false).0,
            },
            col_specs: new.col_specs.clone(),
            head: TableHead {
                attr: new.head.attr.clone(),
                rows: self.rows(&old.head.rows, &new.head.rows),
            },
            bodies,
            foot: TableFoot {
                attr: new.foot.attr.clone(),
                rows: self.rows(&old.foot.rows, &new.foot.rows),
            },
        }
    }

    /// Aligns table rows. A deleted or inserted row keeps its cells, and the
    /// content of each cell is in a mark.
    fn rows(&mut self, old: &'d [Row], new: &'d [Row]) -> Vec<Row> {
        let mut pair = |a: &Row, b: &Row, _: bool| a.cells.len() == b.cells.len();
        align(
            old,
            new,
            &mut pair,
            &mut self.budget,
            Some(&mut self.hashes),
            false,
        )
        .into_iter()
        .map(|step| match step {
            Step::Same(row) => row.clone(),
            Step::Old(row) => self.marked_row(row, false),
            Step::New(row) => self.marked_row(row, true),
            Step::Pair(a, b) => Row {
                attr: b.attr.clone(),
                cells: a
                    .cells
                    .iter()
                    .zip(&b.cells)
                    .map(|(old_cell, cell)| Cell {
                        content: self.blocks(&old_cell.content, &cell.content, false).0,
                        ..cell_without_content(cell)
                    })
                    .collect(),
            },
        })
        .collect()
    }

    fn marked_row(&mut self, row: &Row, added: bool) -> Row {
        let cells = row
            .cells
            .iter()
            .map(|cell| {
                let content = if cell.content.is_empty() {
                    Vec::new()
                } else if added {
                    vec![self.added_blocks(&cell.content)]
                } else {
                    vec![self.removed_blocks(&cell.content)]
                };
                Cell {
                    content,
                    ..cell_without_content(cell)
                }
            })
            .collect();
        Row {
            attr: row.attr.clone(),
            cells,
        }
    }

    /// Stage 2: aligns inline units and marks the changed runs.
    fn inlines(&mut self, old: &[Inline], new: &[Inline]) -> Vec<Inline> {
        if has_spaceless_str(old) || has_spaceless_str(new) {
            let old_split = split_spaceless_inlines(old);
            let new_split = split_spaceless_inlines(new);
            let mut out = self.inlines_aligned(&old_split, &new_split, true);
            merge_adjacent_strs(&mut out);
            out
        } else {
            self.inlines_aligned(old, new, false)
        }
    }

    fn inlines_aligned(&mut self, old: &[Inline], new: &[Inline], merge_strs: bool) -> Vec<Inline> {
        let mut pair = |a: &Inline, b: &Inline, _: bool| same_inline_shape(a, b);
        let steps = absorb_spaces(align(old, new, &mut pair, &mut self.budget, None, false));
        let mut out = Vec::with_capacity(new.len());
        let mut deleted: Vec<Inline> = Vec::new();
        let mut inserted: Vec<Inline> = Vec::new();
        for step in steps {
            if !self.budget.spend(1) && self.budget.stopped() {
                break;
            }
            match step {
                Step::Old(inline) => deleted.push(inline.clone()),
                Step::New(inline) => inserted.push(inline.clone()),
                Step::Same(inline) => {
                    self.flush(&mut deleted, &mut inserted, &mut out, merge_strs);
                    out.push(inline.clone());
                }
                Step::Pair(a, b) => {
                    self.flush(&mut deleted, &mut inserted, &mut out, merge_strs);
                    out.push(self.changed_inline(a, b));
                }
            }
        }
        self.flush(&mut deleted, &mut inserted, &mut out, merge_strs);
        out
    }

    /// Writes one deletion span and one insertion span for a changed run.
    fn flush(
        &mut self,
        deleted: &mut Vec<Inline>,
        inserted: &mut Vec<Inline>,
        out: &mut Vec<Inline>,
        merge_strs: bool,
    ) {
        if !deleted.is_empty() {
            if merge_strs {
                merge_adjacent_strs(deleted);
            }
            self.changes += 1;
            self.words_removed += word_count(deleted.as_slice());
            out.push(Inline::span(
                self.mark(DELETION_CLASS),
                std::mem::take(deleted),
            ));
        }
        if !inserted.is_empty() {
            if merge_strs {
                merge_adjacent_strs(inserted);
            }
            self.changes += 1;
            self.words_added += word_count(inserted.as_slice());
            out.push(Inline::span(
                self.mark(INSERTION_CLASS),
                std::mem::take(inserted),
            ));
        }
    }

    /// Compares the content of two inline containers of the same shape.
    fn changed_inline(&mut self, old: &Inline, new: &Inline) -> Inline {
        let content = self.inlines(inline_children(old), inline_children(new));
        match new {
            Inline::Emph(_) => Inline::Emph(content),
            Inline::Underline(_) => Inline::Underline(content),
            Inline::Strong(_) => Inline::Strong(content),
            Inline::Strikeout(_) => Inline::Strikeout(content),
            Inline::Superscript(_) => Inline::Superscript(content),
            Inline::Subscript(_) => Inline::Subscript(content),
            Inline::SmallCaps(_) => Inline::SmallCaps(content),
            Inline::Quoted(quote, _) => Inline::Quoted(*quote, content),
            Inline::Span(b) => Inline::span(b.0.clone(), content),
            Inline::Link(b) => Inline::link(b.0.clone(), content, b.2.clone()),
            _ => new.clone(),
        }
    }
}

fn cell_without_content(cell: &Cell) -> Cell {
    Cell {
        attr: cell.attr.clone(),
        align: cell.align,
        row_span: cell.row_span,
        col_span: cell.col_span,
        content: Vec::new(),
    }
}

fn same_table_shape(a: &Table, b: &Table) -> bool {
    a.col_specs.len() == b.col_specs.len() && a.bodies.len() == b.bodies.len()
}

fn inline_children(inline: &Inline) -> &[Inline] {
    match inline {
        Inline::Emph(c)
        | Inline::Underline(c)
        | Inline::Strong(c)
        | Inline::Strikeout(c)
        | Inline::Superscript(c)
        | Inline::Subscript(c)
        | Inline::SmallCaps(c)
        | Inline::Quoted(_, c) => c,
        Inline::Span(b) => &b.1,
        Inline::Link(b) => &b.1,
        _ => &[],
    }
}

/// Returns `true` for two containers whose content the diff can compare:
/// the same formatting, or the same attributes and target.
fn same_inline_shape(a: &Inline, b: &Inline) -> bool {
    match (a, b) {
        (Inline::Emph(_), Inline::Emph(_))
        | (Inline::Underline(_), Inline::Underline(_))
        | (Inline::Strong(_), Inline::Strong(_))
        | (Inline::Strikeout(_), Inline::Strikeout(_))
        | (Inline::Superscript(_), Inline::Superscript(_))
        | (Inline::Subscript(_), Inline::Subscript(_))
        | (Inline::SmallCaps(_), Inline::SmallCaps(_)) => true,
        (Inline::Quoted(q1, _), Inline::Quoted(q2, _)) => q1 == q2,
        (Inline::Span(a), Inline::Span(b)) => a.0 == b.0,
        (Inline::Link(a), Inline::Link(b)) => a.0 == b.0 && a.2 == b.2,
        _ => false,
    }
}

/// Moves a run of unchanged spaces between two changes into the changes, so
/// that `a b` to `x y` gives one deletion and one insertion, not two of each.
fn absorb_spaces<'a>(steps: Vec<Step<'a, Inline>>) -> Vec<Step<'a, Inline>> {
    let is_change = |step: &Step<'_, Inline>| matches!(step, Step::Old(_) | Step::New(_));
    let is_space =
        |step: &Step<'_, Inline>| matches!(step, Step::Same(Inline::Space | Inline::SoftBreak));
    let mut out = Vec::with_capacity(steps.len());
    let mut i = 0;
    while i < steps.len() {
        if !is_space(steps.at(i)) {
            out.push(steps.copy_at(i));
            i += 1;
            continue;
        }
        let start = i;
        while i < steps.len() && is_space(steps.at(i)) {
            i += 1;
        }
        let absorb = start > 0
            && i < steps.len()
            && is_change(steps.at(start - 1))
            && is_change(steps.at(i));
        for step in steps.at(start..i) {
            match (*step, absorb) {
                (Step::Same(space), true) => out.extend([Step::Old(space), Step::New(space)]),
                (other, _) => out.push(other),
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// CriticMarkup text

#[cfg(test)]
mod tests;

#[cfg(test)]
mod multilingual_tests {
    use super::*;

    fn para_str(text: &str) -> Block {
        let mut inlines = Vec::new();
        for part in text.split(' ') {
            if !inlines.is_empty() {
                inlines.push(Inline::Space);
            }
            inlines.push(Inline::Str(part.into()));
        }
        Block::Para(inlines)
    }

    fn doc(blocks: Vec<Block>) -> Pandoc {
        Pandoc {
            meta: Default::default(),
            blocks,
        }
    }

    #[test]
    fn chinese_single_char_edit_is_surgical() {
        let old = doc(vec![para_str(
            "人工智能技术近年来在自然语言处理领域取得了重大突破，本次报告分析了二零二五年至二零二六年期间全球主要市场的应用趋势。",
        )]);
        let new = doc(vec![para_str(
            "人工智能技术近年来在自然语言处理领域取得了重大突破，本次报告分析了二零二五年至二零二七年期间全球主要市场的应用趋势。",
        )]);
        let result = diff_documents(&old, &new, &DiffOptions::default());
        assert_eq!(result.stats.blocks_modified, 1);
        assert_eq!(result.stats.words_removed, 1);
        assert_eq!(result.stats.words_added, 1);
        assert_eq!(
            render_criticmarkup_diff(&result.document),
            "人工智能技术近年来在自然语言处理领域取得了重大突破，本次报告分析了二零二五年至二零二{~~六~>七~~}年期间全球主要市场的应用趋势。"
        );
    }

    #[test]
    fn japanese_and_thai_single_char_edits_are_surgical_and_grapheme_safe() {
        let old_ja = doc(vec![para_str(
            "自然言語処理技術は近年大きく進歩しており、二〇二五年の報告書では高い精度が確認されました。",
        )]);
        let new_ja = doc(vec![para_str(
            "自然言語処理技術は近年大きく進歩しており、二〇二六年の報告書では高い精度が確認されました。",
        )]);
        let ja_res = diff_documents(&old_ja, &new_ja, &DiffOptions::default());
        assert_eq!(ja_res.stats.blocks_modified, 1);
        assert_eq!(
            render_criticmarkup_diff(&ja_res.document),
            "自然言語処理技術は近年大きく進歩しており、二〇二{~~五~>六~~}年の報告書では高い精度が確認されました。"
        );

        let old_th = doc(vec![para_str(
            "การประมวลผลภาษาธรรมชาติด้วยปัญญาประดิษฐ์ช่วยให้การแบ่งส่วนเอกสารภาษาไทยมีประสิทธิภาพสูงขึ้นมาก",
        )]);
        let new_th = doc(vec![para_str(
            "การประมวลผลภาษาธรรมชาติด้วยปัญญาประดิษฐ์ช่วยให้การแบ่งส่วนเอกสารภาษาไทยมีประสิทธิภาพดีขึ้นมาก",
        )]);
        let th_res = diff_documents(&old_th, &new_th, &DiffOptions::default());
        assert_eq!(th_res.stats.blocks_modified, 1);
        assert_eq!(
            render_criticmarkup_diff(&th_res.document),
            "การประมวลผลภาษาธรรมชาติด้วยปัญญาประดิษฐ์ช่วยให้การแบ่งส่วนเอกสารภาษาไทยมีประสิทธิภาพ{~~สูง~>ดี~~}ขึ้นมาก"
        );
    }

    #[test]
    fn adjacent_modified_spaceless_paragraphs_pair_with_high_dice_similarity() {
        let old = doc(vec![
            para_str(
                "人工智能技术近年来在自然语言处理领域取得了重大突破，本次报告分析了二零二六年市场趋势。",
            ),
            para_str("การประมวลผลภาษาธรรมชาติด้วยปัญญาประดิษฐ์ช่วยให้การวิเคราะห์เอกสารภาษาไทยแม่นยำขึ้นมาก"),
        ]);
        let new = doc(vec![
            para_str(
                "人工智能技术近年来在自然语言处理领域取得了重大突破，本次报告分析了二零二七年市场趋势。",
            ),
            para_str("การประมวลผลภาษาธรรมชาติด้วยปัญญาประดิษฐ์ช่วยให้การวิเคราะห์เอกสารภาษาไทยรวดเร็วขึ้นมาก"),
        ]);
        let result = diff_documents(&old, &new, &DiffOptions::default());
        assert_eq!(result.stats.blocks_modified, 2);
        assert_eq!(result.stats.blocks_added, 0);
        assert_eq!(result.stats.blocks_removed, 0);
        let critic = render_criticmarkup_diff(&result.document);
        assert!(critic.contains("{~~六~>七~~}"), "{critic}");
        assert!(critic.contains("{~~แม่นยำ~>รวดเร็ว~~}"), "{critic}");
    }

    #[test]
    fn unrelated_thai_paragraphs_do_not_falsely_pair() {
        let a = para_str("การประชุมประจำปีของบริษัทจัดขึ้นที่กรุงเทพมหานครเมื่อเดือนมกราคมที่ผ่านมา");
        let b = para_str("สูตรอาหารพื้นบ้านภาคเหนือใช้สมุนไพรสดและเครื่องเทศหลายชนิดในการปรุงรส");
        assert!(!similar(std::slice::from_ref(&a), std::slice::from_ref(&b)));
    }

    #[test]
    fn space_delimited_korean_and_arabic_words_remain_word_level() {
        let old_ko = doc(vec![para_str("한국어 문서를 빠르게 변환합니다")]);
        let new_ko = doc(vec![para_str("한국어 문서를 정확하게 변환합니다")]);
        let ko_res = diff_documents(&old_ko, &new_ko, &DiffOptions::default());
        assert_eq!(
            render_criticmarkup_diff(&ko_res.document),
            "한국어 문서를 {~~빠르게~>정확하게~~} 변환합니다"
        );

        let old_ar = doc(vec![para_str("تقرير التحليل المالي السنوي")]);
        let new_ar = doc(vec![para_str("تقرير التحليل التقني السنوي")]);
        let ar_res = diff_documents(&old_ar, &new_ar, &DiffOptions::default());
        assert_eq!(
            render_criticmarkup_diff(&ar_res.document),
            "تقرير التحليل {~~المالي~>التقني~~} السنوي"
        );
    }

    #[test]
    fn merge_adjacent_strs_merges_long_cjk_run_linearly() {
        let mut inlines: Vec<Inline> = (0..10_000).map(|_| Inline::Str("漢".into())).collect();
        inlines.push(Inline::Space);
        inlines.push(Inline::Str("".into()));
        inlines.push(Inline::Str("".into()));
        inlines.push(Inline::Space);
        inlines.push(Inline::Str("字".into()));
        merge_adjacent_strs(&mut inlines);
        assert_eq!(inlines.len(), 5);
        assert_eq!(inlines[0], Inline::Str("漢".repeat(10_000).into()));
        assert_eq!(inlines[1], Inline::Space);
        assert_eq!(inlines[2], Inline::Str("".into()));
        assert_eq!(inlines[3], Inline::Space);
        assert_eq!(inlines[4], Inline::Str("字".into()));
    }
}
