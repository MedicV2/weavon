//! Moves the entries of a [`SourceMap`] to a changed tree.

use crate::slicing::SliceExt as _;
use std::collections::BTreeMap;
use std::hash::Hasher;

use super::{NodePath, NodeRef, Poll, SourceMap, SpanEntry};
use crate::Block;
use crate::align::{Edit, KeyHasher, NoteBodies, SearchLimits, StructuralHash, myers};

const SEARCH: SearchLimits = SearchLimits {
    max_edit_distance: 1024,
    max_work: 20_000_000,
};
const TOTAL_WORK: usize = 50_000_000;

impl SourceMap {
    /// Moves each entry from the blocks `old` to the blocks `new`, a changed
    /// copy of `old`. Call it after a step that changes the tree, for example
    /// a filter or a transclusion. When a filter adds a block before block 0,
    /// the entries of block 0 move to block 1.
    ///
    /// In each list of children, the function finds the nodes that are equal
    /// in the old list and in the new list. An equal node keeps its entries
    /// at its new path. Between two equal nodes, a run of old nodes and a run
    /// of new nodes of the same length make pairs in order. A pair of the
    /// same kind keeps the entry of the old node, and the function compares
    /// the children of the pair in the same way. The function removes each
    /// other entry. It also removes the entries of a list when the search in
    /// that list stops at its limits.
    pub fn follow(&mut self, old: &[Block], new: &[Block]) {
        self.follow_with_check(old, new, &mut || true);
    }

    /// Moves the entries like [`SourceMap::follow`] and calls `check` while
    /// it works. When `check` returns `false`, the function stops, removes
    /// each entry and returns `false`.
    pub fn follow_with_check(
        &mut self,
        old: &[Block],
        new: &[Block],
        check: &mut dyn FnMut() -> bool,
    ) -> bool {
        let mut mover = Mover {
            old: std::mem::take(&mut self.entries),
            new: BTreeMap::new(),
            poll: Poll::new(TOTAL_WORK, check),
        };
        let root = NodePath::root();
        let old: Vec<_> = old.iter().map(NodeRef::Block).collect();
        let new: Vec<_> = new.iter().map(NodeRef::Block).collect();
        mover.children(&root, &old, &root, &new);
        if mover.poll.budget.stopped() {
            return false;
        }
        self.entries = mover.new;
        true
    }
}

struct Mover<'c> {
    old: BTreeMap<NodePath, SpanEntry>,
    new: BTreeMap<NodePath, SpanEntry>,
    poll: Poll<'c>,
}

impl Mover<'_> {
    /// Moves the entries under the children `old` of `old_parent` to the
    /// children `new` of `new_parent`.
    fn children(
        &mut self,
        old_parent: &NodePath,
        old: &[NodeRef<'_>],
        new_parent: &NodePath,
        new: &[NodeRef<'_>],
    ) {
        let below = self.old.range(old_parent.child(0)..).next();
        if !below.is_some_and(|(path, _)| old_parent.is_prefix_of(path)) {
            return;
        }
        let (Some(old_keys), Some(new_keys)) =
            (keys(old, &mut self.poll), keys(new, &mut self.poll))
        else {
            return;
        };
        let same =
            |i: usize, j: usize| old_keys.copy_at(i) == new_keys.copy_at(j) && old[i] == new[j];
        let Some(edits) = myers(old.len(), new.len(), SEARCH, &mut self.poll.budget, same) else {
            return;
        };
        let (mut i, mut j) = (0, 0);
        let mut edits = edits.into_iter().peekable();
        while let Some(edit) = edits.next() {
            if !self.poll.keep_going() {
                return;
            }
            if edit == Edit::Same {
                self.subtree(&old_parent.child(index(i)), &new_parent.child(index(j)));
                i += 1;
                j += 1;
                continue;
            }
            let (start_i, start_j) = (i, j);
            let mut gap = Some(edit);
            while let Some(edit) = gap {
                if edit == Edit::Old {
                    i += 1;
                } else {
                    j += 1;
                }
                gap = edits.next_if(|edit| *edit != Edit::Same);
            }
            if i - start_i != j - start_j {
                continue;
            }
            for (oi, nj) in (start_i..i).zip(start_j..j) {
                if old.at(oi).kind() != new.at(nj).kind() {
                    continue;
                }
                let (old_path, new_path) =
                    (old_parent.child(index(oi)), new_parent.child(index(nj)));
                if let Some(entry) = self.old.get(&old_path) {
                    self.new.insert(new_path.clone(), *entry);
                }
                self.children(
                    &old_path,
                    &old[oi].children(),
                    &new_path,
                    &new[nj].children(),
                );
            }
        }
    }

    /// Copies the entries of the node at `from` and of its descendants to
    /// the node at `to`.
    fn subtree(&mut self, from: &NodePath, to: &NodePath) {
        let depth = from.depth();
        let entries = self
            .old
            .range(from.clone()..)
            .take_while(|(path, _)| from.is_prefix_of(path));
        for (path, entry) in entries {
            if !self.poll.keep_going() {
                return;
            }
            let tail = path.indices().at(depth..);
            let path = NodePath::from_indices(to.indices().iter().chain(tail).copied());
            self.new.insert(path, *entry);
        }
    }
}

fn index(position: usize) -> u32 {
    u32::try_from(position).unwrap_or(u32::MAX)
}

fn keys(nodes: &[NodeRef<'_>], poll: &mut Poll<'_>) -> Option<Vec<u64>> {
    nodes
        .iter()
        .map(|&node| {
            if !poll.keep_going() {
                return None;
            }
            let mut hasher = KeyHasher::new(NoteBodies::Hash);
            match node {
                NodeRef::Block(block) => block.structural_hash(&mut hasher),
                NodeRef::Inline(inline) => inline.structural_hash(&mut hasher),
                NodeRef::Item(blocks) => blocks.structural_hash(&mut hasher),
                NodeRef::DefItem((term, defs)) => {
                    term.structural_hash(&mut hasher);
                    defs.structural_hash(&mut hasher);
                }
                NodeRef::Term(inlines) | NodeRef::Line(inlines) => {
                    inlines.structural_hash(&mut hasher);
                }
                NodeRef::Cell(cell) => cell.structural_hash(&mut hasher),
                NodeRef::Caption(caption) => caption.structural_hash(&mut hasher),
            }
            Some(hasher.finish())
        })
        .collect()
}
