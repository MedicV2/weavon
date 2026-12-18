//! Rule 2: the chain of blocks with equal keys that keep their order.

use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::SortCold as _;
use weavon_ast::align::{Budget, Edit, SearchLimits, myers};

pub(crate) const MYERS_CAP: usize = 64;

pub(crate) type Pair = (u32, u32);

pub(crate) fn lis(pairs: &[Pair], budget: &mut Budget<'_>) -> Vec<Pair> {
    let mut tails: Vec<u32> = Vec::new();
    let mut tail_ix: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    budget.spend(pairs.len());
    for (i, &(_, t)) in pairs.iter().enumerate() {
        let k = tails.partition_point(|&x| x < t);
        if k == tails.len() {
            tails.push(t);
            tail_ix.push(i);
        } else {
            *tails.at_mut(k) = t;
            *tail_ix.at_mut(k) = i;
        }
        prev.push(k.checked_sub(1).map(|k| tail_ix.copy_at(k)));
    }
    let mut out = Vec::with_capacity(tails.len());
    let mut at = tail_ix.last().copied();
    while let Some(i) = at {
        out.push(pairs.copy_at(i));
        at = prev.copy_at(i);
    }
    out.reverse();
    out
}

pub(crate) fn chain(a: &[u64], b: &[u64], budget: &mut Budget<'_>) -> Vec<Pair> {
    let mut out = Vec::new();
    let (a0, a1, b0, b1, tail) = trim(a, b, (0, a.len()), (0, b.len()), &mut out, budget);
    let mut counts: HashMap<u64, (u32, u32, u32)> = HashMap::new();
    for &key in a.at(a0..a1) {
        counts.entry(key).or_default().0 += 1;
    }
    for (j, &key) in b.iter().enumerate().take(b1).skip(b0) {
        let entry = counts.entry(key).or_default();
        entry.1 += 1;
        entry.2 = j as u32;
    }
    budget.spend(2 * ((a1 - a0) + (b1 - b0)));
    let unique: Vec<Pair> = (a0..a1)
        .filter_map(|i| match counts.get(a.at(i)) {
            Some(&(1, 1, j)) => Some((i as u32, j)),
            _ => None,
        })
        .collect();
    let anchors = lis(&unique, budget);
    let (mut pa, mut pb) = (a0, b0);
    for &(na, nb) in &anchors {
        gap(a, b, (pa, na as usize), (pb, nb as usize), &mut out, budget);
        out.push((na, nb));
        (pa, pb) = (na as usize + 1, nb as usize + 1);
    }
    gap(a, b, (pa, a1), (pb, b1), &mut out, budget);
    out.extend(tail);
    out
}

type Trimmed = (usize, usize, usize, usize, Vec<Pair>);

fn trim(
    a: &[u64],
    b: &[u64],
    (mut a0, mut a1): (usize, usize),
    (mut b0, mut b1): (usize, usize),
    out: &mut Vec<Pair>,
    budget: &mut Budget<'_>,
) -> Trimmed {
    let start = out.len();
    while a0 < a1 && b0 < b1 && a.copy_at(a0) == b.copy_at(b0) {
        out.push((a0 as u32, b0 as u32));
        a0 += 1;
        b0 += 1;
    }
    let mut tail = Vec::new();
    while a0 < a1 && b0 < b1 && a.copy_at(a1 - 1) == b.copy_at(b1 - 1) {
        a1 -= 1;
        b1 -= 1;
        tail.push((a1 as u32, b1 as u32));
    }
    budget.spend(out.len() - start + tail.len() + 1);
    tail.reverse();
    (a0, a1, b0, b1, tail)
}

fn gap(
    a: &[u64],
    b: &[u64],
    ra: (usize, usize),
    rb: (usize, usize),
    out: &mut Vec<Pair>,
    budget: &mut Budget<'_>,
) {
    let (a0, a1, b0, b1, tail) = trim(a, b, ra, rb, out, budget);
    if a0 < a1 && b0 < b1 {
        let (sa, sb) = (a.at(a0..a1), b.at(b0..b1));
        let limits = SearchLimits {
            max_edit_distance: MYERS_CAP,
            max_work: (MYERS_CAP + 1) * (sa.len() + sb.len() + MYERS_CAP + 1),
        };
        let mid = match myers(sa.len(), sb.len(), limits, budget, |i, j| sa[i] == sb[j]) {
            Some(edits) => same_pairs(&edits),
            None => {
                let forward = rank_pairs(sa, sb, false, budget);
                let backward = rank_pairs(sa, sb, true, budget);
                if forward.len() >= backward.len() {
                    forward
                } else {
                    backward
                }
            }
        };
        out.extend(mid.into_iter().map(|(i, j)| (i + a0 as u32, j + b0 as u32)));
    }
    out.extend(tail);
}

fn same_pairs(edits: &[Edit]) -> Vec<Pair> {
    let (mut i, mut j) = (0u32, 0u32);
    let mut out = Vec::new();
    for edit in edits {
        match edit {
            Edit::Same => {
                out.push((i, j));
                i += 1;
                j += 1;
            }
            Edit::Old => i += 1,
            Edit::New => j += 1,
        }
    }
    out
}

fn rank_pairs(a: &[u64], b: &[u64], from_end: bool, budget: &mut Budget<'_>) -> Vec<Pair> {
    let order = |n: usize| -> Box<dyn Iterator<Item = usize>> {
        if from_end {
            Box::new((0..n).rev())
        } else {
            Box::new(0..n)
        }
    };
    let mut copies: HashMap<u64, Vec<u32>> = HashMap::new();
    for j in order(b.len()) {
        copies.entry(b.copy_at(j)).or_default().push(j as u32);
    }
    let mut seen: HashMap<u64, usize> = HashMap::new();
    let mut pairs = Vec::new();
    for i in order(a.len()) {
        let rank = seen.entry(a.copy_at(i)).or_default();
        if let Some(&j) = copies.get(&a[i]).and_then(|list| list.get(*rank)) {
            pairs.push((i as u32, j));
        }
        *rank += 1;
    }
    budget.spend(2 * (a.len() + b.len()));
    pairs.sort_cold();
    lis(&pairs, budget)
}
