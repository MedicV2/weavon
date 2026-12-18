//! Rules 2 to 6 on one sequence: the pairs and the positional pairs.

use weavon_ast::SortCold as _;
use weavon_ast::align::Budget;
use weavon_ast::slicing::SliceExt as _;

use crate::chain::{Pair, chain};
use crate::similar::{Bag, How, Rarity, Side, Units, pair_gap};

#[derive(Debug, Default)]
pub(crate) struct Alignment {
    pub(crate) pairs: Vec<Option<(u32, How)>>,
    pub(crate) positional: Vec<Pair>,
}

struct Gap {
    src: Vec<u32>,
    tree: Vec<u32>,
}

pub(crate) fn align(
    src: &Units<'_>,
    tree: &Units<'_>,
    bags: &mut dyn FnMut(Side, u32, &mut Budget<'_>) -> Bag,
    rarity: &Rarity,
    budget: &mut Budget<'_>,
) -> Alignment {
    let mut pairs: Vec<Option<(u32, How)>> = vec![None; tree.keys.len()];
    let chained = chain(src.keys, tree.keys, budget);
    let mut candidates: Vec<(Pair, bool)> = chained.iter().map(|&p| (p, true)).collect();
    let mut crossed: Vec<u32> = Vec::new();
    for &(s, t) in &chained {
        *pairs.at_mut(t as usize) = Some((s, How::Chain));
    }
    let mut gaps: Vec<Gap> = Vec::new();
    let (mut ps, mut pt) = (0u32, 0u32);
    let ends = chained
        .iter()
        .copied()
        .chain([(src.keys.len() as u32, tree.keys.len() as u32)]);
    for (ns, nt) in ends {
        if ps < ns || pt < nt {
            gaps.push(Gap {
                src: (ps..ns).collect(),
                tree: (pt..nt).collect(),
            });
        }
        (ps, pt) = (ns + 1, nt + 1);
    }
    for gap in &mut gaps {
        let got = pair_gap(src, tree, &gap.src, &gap.tree, true, bags, rarity, budget);
        take(&got, &mut pairs, &mut candidates, gap);
    }
    for g in 1..gaps.len() {
        let (left, right) = gaps.split_at_mut(g);
        let (left, right) = (&mut left[g - 1], &mut right[0]);
        let mut cross = |from_src: &mut Vec<u32>, to_tree: &mut Vec<u32>| {
            if from_src.is_empty() || to_tree.is_empty() {
                return;
            }
            let got = pair_gap(src, tree, from_src, to_tree, false, bags, rarity, budget);
            let mut gap = Gap {
                src: std::mem::take(from_src),
                tree: std::mem::take(to_tree),
            };
            let before = candidates.len();
            take(&got, &mut pairs, &mut candidates, &mut gap);
            crossed.extend(candidates.at(before..).iter().map(|&((_, t), _)| t));
            *from_src = gap.src;
            *to_tree = gap.tree;
        };
        cross(&mut left.src, &mut right.tree);
        cross(&mut right.src, &mut left.tree);
    }
    candidates.sort_cold();
    let mut positional = heaviest(&candidates, budget);
    positional.sort_unstable_by_key(|&(_, t)| t);
    for t in crossed {
        if positional.binary_search_by_key(&t, |&(_, pt)| pt).is_err() {
            *pairs.at_mut(t as usize) = None;
        }
    }
    Alignment { pairs, positional }
}

fn take(
    got: &[(u32, u32, How)],
    pairs: &mut [Option<(u32, How)>],
    candidates: &mut Vec<(Pair, bool)>,
    gap: &mut Gap,
) {
    if got.is_empty() {
        return;
    }
    let mut used_src = Vec::with_capacity(got.len());
    let mut used_tree = Vec::with_capacity(got.len());
    for &(s, t, how) in got {
        if pairs.at(t as usize).is_some() {
            continue;
        }
        pairs[t as usize] = Some((s, how));
        candidates.push(((s, t), false));
        used_src.push(s);
        used_tree.push(t);
    }
    used_src.sort_cold();
    used_tree.sort_cold();
    gap.src.retain(|s| used_src.binary_search(s).is_err());
    gap.tree.retain(|t| used_tree.binary_search(t).is_err());
}

fn heaviest(pairs: &[(Pair, bool)], budget: &mut Budget<'_>) -> Vec<Pair> {
    let n = pairs.len() as u64 + 1;
    let size = pairs
        .iter()
        .map(|&((_, t), _)| t as usize + 1)
        .max()
        .unwrap_or(0);
    let mut tree: Vec<(u64, u32)> = vec![(0, u32::MAX); size + 1];
    let mut prev: Vec<u32> = Vec::with_capacity(pairs.len());
    let mut best = (0u64, u32::MAX);
    budget.spend(pairs.len() * (64 - (size as u64).leading_zeros() as usize + 1));
    for (i, &((_, t), chained)) in pairs.iter().enumerate() {
        let mut found = (0u64, u32::MAX);
        let mut at = t as usize;
        while at > 0 {
            if tree.at(at).0 > found.0 {
                found = tree.copy_at(at);
            }
            at &= at - 1;
        }
        let weight = found.0 + n + u64::from(chained);
        prev.push(found.1);
        let here = (weight, i as u32);
        if weight > best.0 {
            best = here;
        }
        let mut at = t as usize + 1;
        while at <= size {
            if tree.at(at).0 < weight {
                *tree.at_mut(at) = here;
            }
            at += at & at.wrapping_neg();
        }
    }
    let mut out = Vec::new();
    let mut at = best.1;
    while at != u32::MAX {
        out.push(pairs[at as usize].0);
        at = prev.copy_at(at as usize);
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heaviest_prefers_more_pairs_then_chain_pairs() {
        let mut check = || true;
        let mut budget = Budget::new(usize::MAX, &mut check);
        let pairs = [((0, 1), false), ((1, 2), false), ((3, 0), true)];
        assert_eq!(heaviest(&pairs, &mut budget), vec![(0, 1), (1, 2)]);
        let pairs = [((0, 1), false), ((3, 0), true)];
        assert_eq!(heaviest(&pairs, &mut budget), vec![(3, 0)]);
        let pairs = [((0, 0), false), ((0, 1), false), ((2, 2), true)];
        assert_eq!(heaviest(&pairs, &mut budget), vec![(0, 0), (0, 1), (2, 2)]);
    }
}
