//! Rank assignment for the layered layout.

use crate::diagrams::budget::Budget;
use weavon_ast::SortCold as _;

/// Gives each node the length of the longest path to it.
pub(super) fn rank_nodes(count: usize, oriented: &[(usize, usize)]) -> Vec<usize> {
    let mut indegree = vec![0usize; count];
    let mut forward: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(from, to) in oriented {
        if from != to {
            if let Some(list) = forward.get_mut(from) {
                list.push(to);
            }
            if let Some(deg) = indegree.get_mut(to) {
                *deg += 1;
            }
        }
    }
    let mut rank = vec![0usize; count];
    let mut ready = Vec::new();
    for (node, &degree) in indegree.iter().enumerate() {
        if degree == 0 {
            ready.push(node);
        }
    }
    while let Some(node) = ready.pop() {
        let next_rank = rank.get(node).copied().unwrap_or(0) + 1;
        for &next in forward.get(node).map(Vec::as_slice).unwrap_or(&[]) {
            if let Some(r) = rank.get_mut(next) {
                *r = (*r).max(next_rank);
            }
            if let Some(deg) = indegree.get_mut(next) {
                *deg -= 1;
                if *deg == 0 {
                    ready.push(next);
                }
            }
        }
    }
    rank
}

/// How many passes the rank tightening does.
const TIGHTEN_PASSES: usize = 8;

/// Moves each node within its slack when that shortens its incident edges,
/// then removes the ranks that no node uses.
pub(super) fn tighten_ranks(
    count: usize,
    oriented: &[(usize, usize)],
    rank: &[usize],
    budget: &Budget,
) -> Vec<usize> {
    let mut rank: Vec<usize> = rank.to_vec();
    let mut incoming: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); count];
    for &(from, to) in oriented {
        if from == to {
            continue;
        }
        if let Some(list) = outgoing.get_mut(from) {
            list.push(to);
        }
        if let Some(list) = incoming.get_mut(to) {
            list.push(from);
        }
    }
    for _ in 0..TIGHTEN_PASSES {
        if budget.spent() {
            break;
        }
        let mut changed = false;
        for node in 0..count {
            let current = rank.get(node).copied().unwrap_or(0);
            let low = incoming
                .get(node)
                .into_iter()
                .flatten()
                .filter_map(|&other| rank.get(other))
                .map(|&value| value + 1)
                .max()
                .unwrap_or(0);
            let high = outgoing
                .get(node)
                .into_iter()
                .flatten()
                .filter_map(|&other| rank.get(other))
                .map(|&value| value.saturating_sub(1))
                .min()
                .unwrap_or(current);
            if low > high {
                continue;
            }
            let best = search(node, low, high, &incoming, &outgoing, &rank);
            if cost(node, best, &incoming, &outgoing, &rank)
                < cost(node, current, &incoming, &outgoing, &rank)
                && let Some(slot) = rank.get_mut(node)
            {
                *slot = best;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    compact(&rank)
}

/// The rank in `low..=high` with the lowest incident edge length. The cost is
/// convex, so a binary search on its slope finds the minimum.
fn search(
    node: usize,
    mut low: usize,
    mut high: usize,
    incoming: &[Vec<usize>],
    outgoing: &[Vec<usize>],
    rank: &[usize],
) -> usize {
    while low < high {
        let middle = low + (high - low) / 2;
        if cost(node, middle, incoming, outgoing, rank)
            <= cost(node, middle + 1, incoming, outgoing, rank)
        {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// The total length of the edges at `node` when it is at `candidate`.
fn cost(
    node: usize,
    candidate: usize,
    incoming: &[Vec<usize>],
    outgoing: &[Vec<usize>],
    rank: &[usize],
) -> usize {
    let before: usize = incoming
        .get(node)
        .into_iter()
        .flatten()
        .filter_map(|&other| rank.get(other))
        .map(|&value| candidate.saturating_sub(value))
        .sum();
    let after: usize = outgoing
        .get(node)
        .into_iter()
        .flatten()
        .filter_map(|&other| rank.get(other))
        .map(|&value| value.saturating_sub(candidate))
        .sum();
    before + after
}

/// Renumbers the used ranks to 0, 1, 2, ... in order.
fn compact(rank: &[usize]) -> Vec<usize> {
    let mut values: Vec<usize> = rank.to_vec();
    values.sort_cold();
    values.dedup();
    rank.iter()
        .map(|&value| values.binary_search(&value).unwrap_or(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(edges: &[(usize, usize)], rank: &[usize]) -> usize {
        edges
            .iter()
            .map(|&(from, to)| {
                rank.get(to)
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(rank.get(from).copied().unwrap_or(0))
            })
            .sum()
    }

    #[test]
    fn tightening_shortens_fan_out_edges() {
        let edges = [
            (0, 1),
            (1, 6),
            (1, 7),
            (0, 2),
            (2, 3),
            (3, 4),
            (4, 5),
            (5, 6),
            (5, 7),
        ];
        let rank = rank_nodes(8, &edges);
        let tightened = tighten_ranks(8, &edges, &rank, &Budget::none());
        assert!(total(&edges, &tightened) < total(&edges, &rank));
        assert_eq!(tightened[1], 4);
    }

    #[test]
    fn compaction_removes_empty_ranks() {
        assert_eq!(compact(&[0, 2, 5, 2]), vec![0, 1, 2, 1]);
    }
}
