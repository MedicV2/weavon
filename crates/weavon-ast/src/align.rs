//! Tools to align two lists of document nodes.
//!
//! [`crate::diff`] and the layout link of `weavon-align` share these tools:
//!
//! - [`StructuralHash`] and [`key`]: a hash of the structure of a node that
//!   agrees with `PartialEq`. With [`NoteBodies::Mark`], a `Note` adds only
//!   its kind and not its body, so an edit in a note does not change the key
//!   of the paragraph that holds the note.
//! - [`myers`]: a shortest edit script with a cap on the edit distance and on
//!   the steps, and a [`Budget`] that all searches of one task share.
//! - [`add_words`], [`word_bag`] and [`dice_percent`]: word sets for a
//!   similarity score. A word of a script with spaces is one token. A script
//!   with no spaces (for example Chinese or Thai) gives pairs of adjacent
//!   characters, the bigram method of the Lucene CJK analyzer.
//!
//! ```
//! use weavon_ast::align::{Budget, Edit, SearchLimits, myers};
//!
//! let old = ["a", "b", "c"];
//! let new = ["a", "c", "d"];
//! let mut check = || true;
//! let mut budget = Budget::new(1_000, &mut check);
//! let limits = SearchLimits { max_edit_distance: 8, max_work: 1_000 };
//! let edits = myers(3, 3, limits, &mut budget, |i, j| old[i] == new[j]).unwrap();
//! assert_eq!(edits, [Edit::Same, Edit::Old, Edit::Same, Edit::New]);
//! ```

use crate::slicing::SliceExt as _;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem::discriminant;

use crate::walk::{Visitor, Walkable};
use crate::{
    Block, Caption, Cell, Citation, ColSpec, ColWidth, Format, Inline, Row, Table, TableBody,
    TableFoot, TableHead,
};

const CHECK_INTERVAL: usize = 1 << 16;

/// The work budget of one task, shared by all its searches.
pub struct Budget<'c> {
    left: usize,
    spent: usize,
    since_check: usize,
    check: &'c mut dyn FnMut() -> bool,
    stopped: bool,
}

impl<'c> Budget<'c> {
    /// Makes a budget of `steps` steps. It calls `check` one time now, and
    /// again after each 65,536 steps. When `check` returns `false`, the
    /// budget stops.
    pub fn new(steps: usize, check: &'c mut dyn FnMut() -> bool) -> Self {
        let stopped = !check();
        Self {
            left: steps,
            spent: 0,
            since_check: 0,
            check,
            stopped,
        }
    }

    /// Spends `steps`. Returns `false` when the budget is empty or when the
    /// check stopped it.
    pub fn spend(&mut self, steps: usize) -> bool {
        if self.stopped {
            return false;
        }
        self.spent = self.spent.saturating_add(steps);
        self.since_check += steps;
        if self.since_check >= CHECK_INTERVAL {
            self.since_check = 0;
            if !(self.check)() {
                self.stopped = true;
                return false;
            }
        }
        match self.left.checked_sub(steps) {
            Some(left) => {
                self.left = left;
                true
            }
            None => {
                self.left = 0;
                false
            }
        }
    }

    /// Calls the check now, unless the budget is stopped. Returns `false`
    /// when the budget is stopped.
    pub fn poll(&mut self) -> bool {
        if !self.stopped && !(self.check)() {
            self.stopped = true;
        }
        !self.stopped
    }

    /// `true` after the check returned `false`.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    /// `true` when no step is left.
    pub fn is_empty(&self) -> bool {
        self.left == 0
    }

    /// The number of steps that the calls of [`Budget::spend`] asked for.
    pub fn spent(&self) -> usize {
        self.spent
    }
}

/// The caps of one [`myers`] search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchLimits {
    /// The largest edit distance that the search finds.
    pub max_edit_distance: usize,
    /// The largest number of comparisons and diagonal steps.
    pub max_work: usize,
}

/// One step of an edit script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// The old item and the new item are equal.
    Same,
    /// Only the old list has the item.
    Old,
    /// Only the new list has the item.
    New,
}

/// Finds a shortest edit script from `n` old items to `m` new items with the
/// Myers algorithm. Returns `None` when the search exceeds `limits` or when
/// `budget` ends.
///
/// The trace holds at most `limits.max_edit_distance` squared entries of 4
/// bytes.
pub fn myers(
    n: usize,
    m: usize,
    limits: SearchLimits,
    budget: &mut Budget<'_>,
    mut eq: impl FnMut(usize, usize) -> bool,
) -> Option<Vec<Edit>> {
    let max_d = (n + m).min(limits.max_edit_distance);
    let mut trace: Vec<u32> = Vec::new();
    let mut work = 0usize;
    let row = |trace: &[u32], d: usize, k: isize| -> usize {
        let index = d * d + usize::try_from(k + d as isize).unwrap_or(0);
        trace.copy_at(index) as usize
    };
    let mut end = None;
    'search: for d in 0..=max_d {
        let di = d as isize;
        trace.resize(trace.len() + 2 * d + 1, 0);
        let mut k = -di;
        while k <= di {
            let mut x = if d == 0 {
                0
            } else if k == -di || (k != di && row(&trace, d - 1, k - 1) < row(&trace, d - 1, k + 1))
            {
                row(&trace, d - 1, k + 1)
            } else {
                row(&trace, d - 1, k - 1) + 1
            };
            let mut y = usize::try_from(x as isize - k).unwrap_or(0);
            while x < n && y < m && eq(x, y) {
                x += 1;
                y += 1;
                work += 1;
                if !budget.spend(1) {
                    return None;
                }
            }
            work += 1;
            if work > limits.max_work || !budget.spend(1) {
                return None;
            }
            *trace.at_mut(d * d + (k + di) as usize) = u32::try_from(x).ok()?;
            if x >= n && y >= m {
                end = Some(d);
                break 'search;
            }
            k += 2;
        }
    }
    let total = end?;
    let mut edits = Vec::with_capacity(n + m);
    let (mut x, mut y) = (n, m);
    for d in (1..=total).rev() {
        let di = d as isize;
        let k = x as isize - y as isize;
        let prev_k =
            if k == -di || (k != di && row(&trace, d - 1, k - 1) < row(&trace, d - 1, k + 1)) {
                k + 1
            } else {
                k - 1
            };
        let prev_x = row(&trace, d - 1, prev_k);
        let prev_y = usize::try_from(prev_x as isize - prev_k).unwrap_or(0);
        while x > prev_x && y > prev_y {
            edits.push(Edit::Same);
            x -= 1;
            y -= 1;
        }
        if x == prev_x {
            edits.push(Edit::New);
        } else {
            edits.push(Edit::Old);
        }
        x = prev_x;
        y = prev_y;
    }
    edits.extend(std::iter::repeat_n(Edit::Same, x));
    edits.reverse();
    Some(edits)
}

/// What the key of a `Note` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteBodies {
    /// The note body is part of the key.
    Hash,
    /// Only the kind `Note` is part of the key.
    Mark,
}

/// The hasher of [`StructuralHash`].
pub struct KeyHasher {
    hasher: DefaultHasher,
    notes: NoteBodies,
    /// The hashes of the blocks hashed so far, by address, for a
    /// [`BlockHashes`].
    memo: Option<HashMap<usize, u64>>,
}

impl KeyHasher {
    /// Makes a hasher that treats `Note` bodies as `notes` says.
    pub fn new(notes: NoteBodies) -> Self {
        Self {
            hasher: DefaultHasher::new(),
            notes,
            memo: None,
        }
    }

    /// Adds the hash that `add` gives `block`. With a memo, `add` runs once
    /// for each block.
    fn block(&mut self, block: &Block, add: impl FnOnce(&mut Self)) {
        let Some(mut memo) = self.memo.take() else {
            add(self);
            return;
        };
        let address = std::ptr::from_ref(block).addr();
        let hash = if let Some(&hash) = memo.get(&address) {
            hash
        } else {
            let mut inner = KeyHasher {
                hasher: DefaultHasher::new(),
                notes: self.notes,
                memo: Some(memo),
            };
            add(&mut inner);
            let hash = inner.finish();
            memo = inner.memo.unwrap_or_default();
            memo.insert(address, hash);
            hash
        };
        self.memo = Some(memo);
        hash.hash(self);
    }
}

/// Structural hashes of values that stay borrowed for `'a`. Each block is
/// hashed once, so the hashes of all levels of a deep tree cost the size of
/// the tree. The values differ from [`key`], and equal values still have
/// equal hashes.
pub(crate) struct BlockHashes<'a> {
    notes: NoteBodies,
    memo: HashMap<usize, u64>,
    /// The memo finds a block by its address, which the borrow keeps.
    borrowed: PhantomData<&'a Block>,
}

impl<'a> BlockHashes<'a> {
    pub(crate) fn new(notes: NoteBodies) -> Self {
        Self {
            notes,
            memo: HashMap::new(),
            borrowed: PhantomData,
        }
    }

    pub(crate) fn key<T: StructuralHash + ?Sized>(&mut self, value: &'a T) -> u64 {
        let mut state = KeyHasher {
            hasher: DefaultHasher::new(),
            notes: self.notes,
            memo: Some(std::mem::take(&mut self.memo)),
        };
        value.structural_hash(&mut state);
        self.memo = state.memo.take().unwrap_or_default();
        state.finish()
    }
}

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.hasher.finish()
    }

    fn write(&mut self, bytes: &[u8]) {
        self.hasher.write(bytes);
    }
}

/// A hash of the structure of a node. Equal values have equal hashes: a
/// [`Format`] compares with no case, and the two zero widths of a column are
/// equal.
pub trait StructuralHash {
    /// Adds the structure of `self` to `state`.
    fn structural_hash(&self, state: &mut KeyHasher);
}

/// The structural hash of `value`.
pub fn key<T: StructuralHash + ?Sized>(value: &T, notes: NoteBodies) -> u64 {
    let mut hasher = KeyHasher::new(notes);
    value.structural_hash(&mut hasher);
    hasher.finish()
}

impl StructuralHash for Format {
    fn structural_hash(&self, state: &mut KeyHasher) {
        weavon_ast_core::case_fold::hash_case_fold(self.as_str(), state);
    }
}

impl StructuralHash for ColWidth {
    fn structural_hash(&self, state: &mut KeyHasher) {
        match *self {
            ColWidth::ColWidth(w) => {
                0u8.hash(state);
                let bits = if w == 0.0 {
                    0.0f64.to_bits()
                } else {
                    w.to_bits()
                };
                bits.hash(state);
            }
            ColWidth::ColWidthDefault => 1u8.hash(state),
        }
    }
}

impl StructuralHash for ColSpec {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.align.hash(state);
        self.width.structural_hash(state);
    }
}

impl<T: StructuralHash> StructuralHash for [T] {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.len().hash(state);
        for item in self {
            item.structural_hash(state);
        }
    }
}

impl<T: StructuralHash> StructuralHash for Vec<T> {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.as_slice().structural_hash(state);
    }
}

impl<T: StructuralHash> StructuralHash for Option<T> {
    fn structural_hash(&self, state: &mut KeyHasher) {
        match self {
            None => 0u8.hash(state),
            Some(value) => {
                1u8.hash(state);
                value.structural_hash(state);
            }
        }
    }
}

impl StructuralHash for Citation {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.id.hash(state);
        self.prefix.structural_hash(state);
        self.suffix.structural_hash(state);
        self.mode.hash(state);
        self.note_num.hash(state);
        self.hash.hash(state);
    }
}

impl StructuralHash for Caption {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.short.structural_hash(state);
        self.long.structural_hash(state);
    }
}

impl StructuralHash for Cell {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.attr.hash(state);
        self.align.hash(state);
        self.row_span.hash(state);
        self.col_span.hash(state);
        self.content.structural_hash(state);
    }
}

impl StructuralHash for Row {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.attr.hash(state);
        self.cells.structural_hash(state);
    }
}

impl StructuralHash for TableHead {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.attr.hash(state);
        self.rows.structural_hash(state);
    }
}

impl StructuralHash for TableBody {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.attr.hash(state);
        self.row_head_columns.hash(state);
        self.head.structural_hash(state);
        self.body.structural_hash(state);
    }
}

impl StructuralHash for TableFoot {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.attr.hash(state);
        self.rows.structural_hash(state);
    }
}

impl StructuralHash for Table {
    fn structural_hash(&self, state: &mut KeyHasher) {
        self.attr.hash(state);
        self.caption.structural_hash(state);
        self.col_specs.structural_hash(state);
        self.head.structural_hash(state);
        self.bodies.structural_hash(state);
        self.foot.structural_hash(state);
    }
}

impl StructuralHash for Inline {
    fn structural_hash(&self, state: &mut KeyHasher) {
        discriminant(self).hash(state);
        match self {
            Inline::Str(text) => text.hash(state),
            Inline::Emph(inlines)
            | Inline::Underline(inlines)
            | Inline::Strong(inlines)
            | Inline::Strikeout(inlines)
            | Inline::Superscript(inlines)
            | Inline::Subscript(inlines)
            | Inline::SmallCaps(inlines) => inlines.structural_hash(state),
            Inline::Quoted(quote, inlines) => {
                quote.hash(state);
                inlines.structural_hash(state);
            }
            Inline::Cite(b) => {
                b.0.structural_hash(state);
                b.1.structural_hash(state);
            }
            Inline::Code(b) => {
                b.0.hash(state);
                b.1.hash(state);
            }
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => {}
            Inline::Math(math_type, text) => {
                math_type.hash(state);
                text.hash(state);
            }
            Inline::RawInline(b) => {
                b.0.structural_hash(state);
                b.1.hash(state);
            }
            Inline::Link(b) | Inline::Image(b) => {
                b.0.hash(state);
                b.1.structural_hash(state);
                b.2.hash(state);
            }
            Inline::Note(blocks) => {
                if state.notes == NoteBodies::Hash {
                    blocks.structural_hash(state);
                }
            }
            Inline::Span(b) => {
                b.0.hash(state);
                b.1.structural_hash(state);
            }
        }
    }
}

impl StructuralHash for Block {
    fn structural_hash(&self, state: &mut KeyHasher) {
        state.block(self, |state| {
            discriminant(self).hash(state);
            match self {
                Block::Plain(inlines) | Block::Para(inlines) => inlines.structural_hash(state),
                Block::LineBlock(lines) => lines.structural_hash(state),
                Block::CodeBlock(b) => {
                    b.0.hash(state);
                    b.1.hash(state);
                }
                Block::RawBlock(b) => {
                    b.0.structural_hash(state);
                    b.1.hash(state);
                }
                Block::BlockQuote(blocks) => blocks.structural_hash(state),
                Block::OrderedList(b) => {
                    b.0.hash(state);
                    b.1.structural_hash(state);
                }
                Block::BulletList(items) => items.structural_hash(state),
                Block::DefinitionList(items) => {
                    items.len().hash(state);
                    for (term, defs) in items {
                        term.structural_hash(state);
                        defs.structural_hash(state);
                    }
                }
                Block::Header(b) => {
                    b.0.hash(state);
                    b.1.hash(state);
                    b.2.structural_hash(state);
                }
                Block::HorizontalRule => {}
                Block::Table(table) => table.structural_hash(state),
                Block::Figure(b) => {
                    b.0.hash(state);
                    b.1.structural_hash(state);
                    b.2.structural_hash(state);
                }
                Block::Div(b) => {
                    b.0.hash(state);
                    b.1.structural_hash(state);
                }
            }
        });
    }
}

fn is_spaceless_script_char(ch: char) -> bool {
    let cp = ch as u32;
    if cp < 0x0E00 {
        return false;
    }
    matches!(
        cp,
        0x0E00..=0x0EFF
            | 0x1000..=0x109F
            | 0x1780..=0x17FF
            | 0x3000..=0x312F
            | 0x3190..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2FA1F
    )
}

fn is_spaceless_combining(ch: char) -> bool {
    let cp = ch as u32;
    if cp < 0x0300 {
        return false;
    }
    matches!(
        cp,
        0x0300..=0x036F
            | 0x0E31
            | 0x0E33..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x0EB1
            | 0x0EB3..=0x0EBC
            | 0x0EC8..=0x0ECE
            | 0x102B..=0x103E
            | 0x1056..=0x1059
            | 0x105E..=0x1060
            | 0x1062..=0x1064
            | 0x1067..=0x106D
            | 0x1071..=0x1074
            | 0x1082..=0x108D
            | 0x108F
            | 0x109A..=0x109D
            | 0x17B4..=0x17D3
            | 0x17DD
            | 0x200C..=0x200D
            | 0x302A..=0x302F
            | 0x3099..=0x309A
            | 0xFE00..=0xFE0F
            | 0xE0100..=0xE01EF
    )
}

fn is_spaceless_virama(ch: char) -> bool {
    matches!(ch, '\u{1039}' | '\u{17D2}')
}

fn is_spaceless_virama_consonant(ch: char) -> bool {
    matches!(ch as u32, 0x1000..=0x1021 | 0x1780..=0x17A2)
}

/// Returns `true` when `text` holds a character of a script that does not
/// separate words with spaces, for example Chinese, Japanese or Thai.
pub fn contains_spaceless_script(text: &str) -> bool {
    !text.is_ascii() && text.chars().any(is_spaceless_script_char)
}

/// Splits a text into units of a script with no spaces (one character with
/// its combining marks) and runs of the other characters.
pub struct SpacelessTokens<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> SpacelessTokens<'a> {
    /// Starts at the first character of `text`.
    pub fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }
}

impl<'a> Iterator for SpacelessTokens<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        let rest = self.text.get(self.pos..)?;
        let first = rest.chars().next()?;
        let start = self.pos;
        let mut end = start + first.len_utf8();
        if is_spaceless_script_char(first) {
            let mut after_virama = is_spaceless_virama(first);
            for next in self.text.get(end..).unwrap_or("").chars() {
                if is_spaceless_combining(next) {
                    end += next.len_utf8();
                    if is_spaceless_virama(next) {
                        after_virama = true;
                    }
                    continue;
                }
                if after_virama && is_spaceless_virama_consonant(next) {
                    end += next.len_utf8();
                    after_virama = false;
                    continue;
                }
                break;
            }
        } else {
            for next in self.text.get(end..).unwrap_or("").chars() {
                if is_spaceless_script_char(next) {
                    break;
                }
                end += next.len_utf8();
            }
        }
        self.pos = end;
        self.text.get(start..end)
    }
}

/// The minimum word similarity of a pair in [`crate::diff`], in percent.
pub const MIN_SIMILARITY_PERCENT: usize = 40;

fn hash_word(word: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(word.as_bytes());
    hasher.finish()
}

fn hash_bigram(first: &str, second: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(first.as_bytes());
    hasher.write_u8(0);
    hasher.write(second.as_bytes());
    hasher.finish()
}

/// Calls `token` with the hash of each similarity token of `text`, and
/// returns the number of words. A word of a script with spaces is one token.
/// A word of a script with no spaces gives each pair of adjacent units, and
/// each unit of another script in it. A word with one unit gives that unit.
pub fn add_words(text: &str, mut token: impl FnMut(u64)) -> usize {
    let mut count = 0;
    for word in text.split_whitespace() {
        if !contains_spaceless_script(word) {
            count += 1;
            token(hash_word(word));
            continue;
        }
        let mut prev: Option<&str> = None;
        let mut units = 0usize;
        for unit in SpacelessTokens::new(word) {
            count += 1;
            units += 1;
            if let Some(prev) = prev {
                token(hash_bigram(prev, unit));
            }
            if !contains_spaceless_script(unit) {
                token(hash_word(unit));
            }
            prev = Some(unit);
        }
        if units == 1
            && let Some(single) = prev
        {
            token(hash_word(single));
        }
    }
    count
}

struct Words<F: FnMut(u64)> {
    count: usize,
    token: F,
}

impl<F: FnMut(u64)> Words<F> {
    fn add(&mut self, text: &str) {
        self.count += add_words(text, &mut self.token);
    }
}

impl<F: FnMut(u64)> Visitor for Words<F> {
    fn inline(&mut self, inline: &Inline) {
        match inline {
            Inline::Str(text) | Inline::Math(_, text) => self.add(text),
            Inline::Code(b) => self.add(&b.1),
            Inline::RawInline(b) => self.add(&b.1),
            _ => {}
        }
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::CodeBlock(b) => self.add(&b.1),
            Block::RawBlock(b) => self.add(&b.1),
            _ => {}
        }
    }
}

/// The number of words in `nodes`, with each unit of a script with no spaces
/// counted as one word.
pub fn word_count<T: Walkable>(nodes: &[T]) -> usize {
    let mut words = Words {
        count: 0,
        token: |_| {},
    };
    nodes.iter().for_each(|node| node.query(&mut words));
    words.count
}

/// The set of the similarity tokens of `nodes`. See [`add_words`].
pub fn word_bag<T: Walkable>(nodes: &[T]) -> HashSet<u64> {
    let mut bag = HashSet::new();
    let mut words = Words {
        count: 0,
        token: |hash| {
            bag.insert(hash);
        },
    };
    nodes.iter().for_each(|node| node.query(&mut words));
    bag
}

/// The Dice coefficient of two token sets, in percent, rounded down. Two
/// empty sets give 100.
pub fn dice_percent(a: &HashSet<u64>, b: &HashSet<u64>) -> usize {
    let total = a.len() + b.len();
    if total == 0 {
        return 100;
    }
    let (small, large) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let common = small.iter().filter(|hash| large.contains(hash)).count();
    200 * common / total
}

#[cfg(test)]
mod tests;
