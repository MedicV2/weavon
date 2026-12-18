use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;

use weavon_scene::Attach;
use weavon_scene::tree::{PandocCell, Slot};

use super::{Ctx, Groups, Job, Linker, UnitSet, combine};
use crate::Class;
use crate::similar::Side;

impl Linker<'_, '_, '_> {
    pub(super) fn table(
        &mut self,
        src: Option<u32>,
        t: u32,
        tree_rows: &[u32],
        tree_groups: &Groups,
        src_groups: &Groups,
        ctx: Ctx,
    ) {
        let cell_ctx = Ctx {
            class: Class::Cell,
            ..ctx
        };
        let src_rows: Vec<u32> = src
            .and_then(|s| self.scene.node_ix(s as usize))
            .map(|ix| self.scene.table_rows(ix).to_vec())
            .unwrap_or_default();
        let cells = |groups: &Groups| -> HashMap<(u32, u32), Vec<u32>> {
            groups
                .iter()
                .filter_map(|(slot, members)| match *slot {
                    Slot::Cell { row, col } => Some(((row, col), members.clone())),
                    _ => None,
                })
                .collect()
        };
        let tree_cells = cells(tree_groups);
        let src_cells = cells(src_groups);
        let row_sets = |rows: &[u32], cells: &HashMap<(u32, u32), Vec<u32>>, keys: &[u64]| {
            rows.iter()
                .enumerate()
                .map(|(r, &n)| {
                    let mut members = Vec::new();
                    let mut parts = Vec::new();
                    for c in 0..n {
                        let cell = cells.get(&(r as u32, c)).map(Vec::as_slice).unwrap_or(&[]);
                        parts.push(combine(cell.iter().map(|&m| keys.copy_at(m as usize))));
                        members.extend_from_slice(cell);
                    }
                    UnitSet {
                        key: combine(parts),
                        members,
                    }
                })
                .collect::<Vec<_>>()
        };
        let tree_row_sets = row_sets(tree_rows, &tree_cells, &self.tree_keys);
        let src_row_sets = row_sets(&src_rows, &src_cells, &self.src_keys);
        let row_pairs = self.align_sets(&src_row_sets, &tree_row_sets);
        let paired: Vec<(u32, u32)> = row_pairs
            .iter()
            .enumerate()
            .filter_map(|(r, p)| p.map(|s| (r as u32, s as u32)))
            .collect();
        let col_sets =
            |cols: u32, side: Side, cells: &HashMap<(u32, u32), Vec<u32>>, keys: &[u64]| {
                (0..cols)
                    .map(|c| {
                        let mut members = Vec::new();
                        let mut parts = Vec::new();
                        for &(tr, sr) in &paired {
                            let row = if side == Side::Tree { tr } else { sr };
                            let cell = cells.get(&(row, c)).map(Vec::as_slice).unwrap_or(&[]);
                            parts.push(combine(cell.iter().map(|&m| keys.copy_at(m as usize))));
                            members.extend_from_slice(cell);
                        }
                        UnitSet {
                            key: combine(parts),
                            members,
                        }
                    })
                    .collect::<Vec<_>>()
            };
        let tree_cols = tree_rows.iter().copied().max().unwrap_or(0);
        let src_cols = src_rows.iter().copied().max().unwrap_or(0);
        let tree_col_sets = col_sets(tree_cols, Side::Tree, &tree_cells, &self.tree_keys);
        let src_col_sets = col_sets(src_cols, Side::Source, &src_cells, &self.src_keys);
        let col_pairs = self.align_sets(&src_col_sets, &tree_col_sets);
        let word_table = src.and_then(|s| match &self.scene.mirror()[s as usize].attach {
            Some(Attach::Table { table }) => Some(*table),
            _ => None,
        });
        for (r, &n) in tree_rows.iter().enumerate() {
            for c in 0..n {
                let source_cell = row_pairs
                    .copy_at(r)
                    .zip(col_pairs.get(c as usize).copied().flatten())
                    .map(|(sr, sc)| (sr as u32, sc as u32))
                    .filter(|&(sr, sc)| src_rows.get(sr as usize).is_some_and(|&k| sc < k));
                let slot = Slot::Cell {
                    row: r as u32,
                    col: c,
                };
                if let (Some((sr, sc)), Some(s), Some(table)) = (source_cell, src, word_table)
                    && let Some(ix) = self.scene.node_ix(s as usize)
                    && let Some(word) = self.scene.cell_source(ix, PandocCell::new(sr, sc))
                {
                    self.cells.insert((table, word), (t, slot));
                }
                let tree_members = tree_cells.get(&(r as u32, c)).cloned().unwrap_or_default();
                if tree_members.is_empty() {
                    continue;
                }
                let src_members = source_cell
                    .and_then(|cell| src_cells.get(&cell).cloned())
                    .unwrap_or_default();
                self.jobs.push(Job::Blocks {
                    src: src_members,
                    tree: tree_members,
                    ctx: cell_ctx,
                });
            }
        }
    }

    pub(super) fn definitions(&mut self, tree_groups: &Groups, src_groups: &Groups, ctx: Ctx) {
        let items = |groups: &Groups| -> Vec<(Option<u32>, Groups)> {
            let mut out: Vec<(u32, Option<u32>, Groups)> = Vec::new();
            for (slot, members) in groups {
                match *slot {
                    Slot::Term { item } => out.push((item, members.first().copied(), Vec::new())),
                    Slot::Definition { item, .. } => match out.last_mut() {
                        Some((last, _, defs)) if *last == item => {
                            defs.push((*slot, members.clone()))
                        }
                        _ => out.push((item, None, vec![(*slot, members.clone())])),
                    },
                    _ => {}
                }
            }
            out.into_iter()
                .map(|(_, term, defs)| (term, defs))
                .collect()
        };
        let tree_items = items(tree_groups);
        let src_items = items(src_groups);
        let sets = |items: &[(Option<u32>, Groups)], keys: &[u64]| -> Vec<UnitSet> {
            items
                .iter()
                .map(|(term, defs)| {
                    let mut members: Vec<u32> = term.iter().copied().collect();
                    members.extend(defs.iter().flat_map(|(_, m)| m.iter().copied()));
                    UnitSet {
                        key: combine(members.iter().map(|&m| keys.copy_at(m as usize))),
                        members,
                    }
                })
                .collect()
        };
        let tree_sets = sets(&tree_items, &self.tree_keys);
        let src_sets = sets(&src_items, &self.src_keys);
        let pairs = self.align_sets(&src_sets, &tree_sets);
        for (k, (term, defs)) in tree_items.iter().enumerate() {
            let source = pairs.at(k).map(|j| src_items.at(j));
            if let Some(term) = *term {
                let src_term = source.and_then(|(st, _)| *st);
                let format = match src_term {
                    Some(s)
                        if self.src_keys.copy_at(s as usize)
                            == self.tree_keys.copy_at(term as usize) =>
                    {
                        self.unchanged(s)
                    }
                    Some(s) => self.edited(s),
                    None => self.new_format(self.nodes.at(term as usize).role),
                };
                let at = src_term.map_or(ctx.at, |s| self.resolve(s, ctx));
                self.set(term, format, at);
                self.descend(term, ctx);
            }
            let src_defs = source.map(|(_, d)| d.clone()).unwrap_or_default();
            self.unit_jobs(defs, &src_defs, ctx);
        }
    }
}
