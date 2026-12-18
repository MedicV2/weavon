//! Rules 3 (gap scope), 4 and 5: the pairs of one gap.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::SortCold as _;
use weavon_ast::align::{Budget, add_words};
use weavon_scene::Role;

pub(crate) const THRESHOLD_PERCENT: u64 = 40;
pub(crate) const SPLIT_IN_PERCENT: u64 = 80;
pub(crate) const SPLIT_COVER_PERCENT: u64 = 50;
pub(crate) const JOIN_OWN_PERCENT: u64 = 50;
pub(crate) const POSTING_CAP: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bag(Vec<u64>);

impl Bag {
    pub(crate) fn of_text(text: &str, budget: &mut Budget<'_>) -> Self {
        let mut tokens = Vec::new();
        Self::add_text(text, &mut tokens);
        budget.spend(text.len() / 8 + 1);
        Self::from_tokens(tokens)
    }

    pub(crate) fn add_text(text: &str, tokens: &mut Vec<u64>) {
        let mut folded = String::with_capacity(text.len());
        for word in text.split_whitespace() {
            if !folded.is_empty() {
                folded.push(' ');
            }
            folded.extend(
                word.chars()
                    .flat_map(char::to_lowercase)
                    .filter(|c| c.is_alphanumeric()),
            );
        }
        add_words(&folded, |token| tokens.push(token));
    }

    pub(crate) fn from_tokens(mut tokens: Vec<u64>) -> Self {
        tokens.sort_cold();
        tokens.dedup();
        Self(tokens)
    }

    pub(crate) fn union<'a>(bags: impl IntoIterator<Item = &'a Bag>) -> Self {
        Self::from_tokens(
            bags.into_iter()
                .flat_map(|bag| bag.0.iter().copied())
                .collect(),
        )
    }

    pub(crate) fn tokens(&self) -> &[u64] {
        &self.0
    }

    fn contains(&self, token: u64) -> bool {
        self.0.binary_search(&token).is_ok()
    }
}

const FUNCTION_WORDS: &str = "a about above after again against all am an and any are as at be \
    because been before being below between both but by can could did do does doing down during \
    each few for from further had has have having he her here hers him his how i if in into is it \
    its itself just me more most my no nor not now of off on once only or other our ours out over \
    own same she should so some such than that the their theirs them then there these they this \
    those through to too under until up very was we were what when where which while who whom why \
    will with would you your yours";

fn function_words() -> &'static HashSet<u64> {
    static WORDS: OnceLock<HashSet<u64>> = OnceLock::new();
    WORDS.get_or_init(|| {
        let mut out = HashSet::new();
        add_words(FUNCTION_WORDS, |token| {
            out.insert(token);
        });
        out
    })
}

#[derive(Debug, Default)]
pub(crate) struct Rarity {
    leaves: u64,
    df: HashMap<u64, u32>,
}

impl Rarity {
    pub(crate) fn new<'a>(bags: impl IntoIterator<Item = &'a Bag>) -> Self {
        let mut rarity = Self::default();
        for bag in bags {
            rarity.leaves += 1;
            for &token in bag.tokens() {
                *rarity.df.entry(token).or_default() += 1;
            }
        }
        rarity
    }

    pub(crate) fn weight(&self, token: u64) -> u64 {
        if function_words().contains(&token) {
            return 0;
        }
        let df = u64::from(self.df.get(&token).copied().unwrap_or(0).max(1));
        (log2_q16(self.leaves + df) - log2_q16(df)).max(1)
    }

    fn total(&self, bag: &Bag) -> u64 {
        bag.tokens().iter().map(|&t| self.weight(t)).sum()
    }
}

fn log2_q16(x: u64) -> u64 {
    let x = x.max(1);
    let int = u64::from(63 - x.leading_zeros());
    let mut mantissa: u128 = (u128::from(x) << 32) >> int;
    let mut frac = 0u64;
    for bit in (0..16).rev() {
        mantissa = (mantissa * mantissa) >> 32;
        if mantissa >= 2u128 << 32 {
            mantissa >>= 1;
            frac |= 1 << bit;
        }
    }
    (int << 16) | frac
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum How {
    /// A pair of the chain of rule 2.
    Chain,
    /// An equal key in the same gap (rule 3).
    Key,
    /// An edited block (rules 4 and 5).
    Edited,
}

pub(crate) struct Units<'a> {
    pub(crate) keys: &'a [u64],
    pub(crate) roles: &'a [Role],
}

#[allow(
    clippy::too_many_arguments,
    reason = "the two unit lists, the two gaps, the position flag, the bag source, the rarity and the budget are separate inputs"
)]
pub(crate) fn pair_gap(
    src: &Units<'_>,
    tree: &Units<'_>,
    gap_src: &[u32],
    gap_tree: &[u32],
    by_position: bool,
    bags: &mut dyn FnMut(Side, u32, &mut Budget<'_>) -> Bag,
    rarity: &Rarity,
    budget: &mut Budget<'_>,
) -> Vec<(u32, u32, How)> {
    let mut out = Vec::new();
    if gap_src.is_empty() || gap_tree.is_empty() {
        return out;
    }
    let mut by_key: HashMap<u64, VecDeque<u32>> = HashMap::new();
    for &s in gap_src {
        by_key
            .entry(src.keys.copy_at(s as usize))
            .or_default()
            .push_back(s);
    }
    let mut left_tree = Vec::new();
    for &t in gap_tree {
        match by_key
            .get_mut(tree.keys.at(t as usize))
            .and_then(VecDeque::pop_front)
        {
            Some(s) => out.push((s, t, How::Key)),
            None => left_tree.push(t),
        }
    }
    budget.spend(gap_src.len() + gap_tree.len());
    let used: HashSet<u32> = out.iter().map(|&(s, _, _)| s).collect();
    let left_src: Vec<u32> = gap_src
        .iter()
        .copied()
        .filter(|s| !used.contains(s))
        .collect();
    if left_tree.is_empty() || left_src.is_empty() {
        return out;
    }
    if by_position && left_tree.len() == left_src.len() {
        for (&s, &t) in left_src.iter().zip(&left_tree) {
            if src.roles.copy_at(s as usize) == tree.roles.copy_at(t as usize) {
                out.push((s, t, How::Edited));
            }
        }
        return out;
    }
    let src_bags: Vec<Bag> = left_src
        .iter()
        .map(|&s| bags(Side::Source, s, budget))
        .collect();
    let src_total: Vec<u64> = src_bags.iter().map(|bag| rarity.total(bag)).collect();
    let mut postings: HashMap<u64, Vec<u32>> = HashMap::new();
    for (i, bag) in src_bags.iter().enumerate() {
        for &token in bag.tokens() {
            postings.entry(token).or_default().push(i as u32);
        }
        budget.spend(bag.tokens().len());
    }
    let mut inter = vec![0u64; left_src.len()];
    let mut own = vec![0u64; left_src.len()];
    let mut seen = vec![false; left_src.len()];
    let mut touched: Vec<u32> = Vec::new();
    let mut scored: Vec<Scored> = Vec::with_capacity(left_tree.len());
    for &t in &left_tree {
        let bag = bags(Side::Tree, t, budget);
        let total = rarity.total(&bag);
        for &token in bag.tokens() {
            let Some(list) = postings.get(&token) else {
                budget.spend(1);
                continue;
            };
            budget.spend(1 + list.len().min(POSTING_CAP));
            if list.len() > POSTING_CAP {
                continue;
            }
            let weight = rarity.weight(token);
            for &i in list {
                if !seen.copy_at(i as usize) {
                    *seen.at_mut(i as usize) = true;
                    touched.push(i);
                }
                *inter.at_mut(i as usize) += weight;
                if list.len() == 1 {
                    *own.at_mut(i as usize) += weight;
                }
            }
        }
        let role = tree.roles.copy_at(t as usize);
        let mut item = Scored {
            tree: t,
            bag,
            join: None,
            split: None,
            dice: None,
        };
        let mut joined: Vec<u32> = Vec::new();
        let mut inside: Vec<u32> = Vec::new();
        touched.sort_cold();
        budget.spend(touched.len());
        for &i in &touched {
            let ix = i as usize;
            let s = left_src.copy_at(ix);
            if src.roles.copy_at(s as usize) != role {
                continue;
            }
            if own.copy_at(ix) > 0
                && own.copy_at(ix) * 100 >= JOIN_OWN_PERCENT * src_total.copy_at(ix)
            {
                joined.push(i);
            }
            if total > 0 && inter.copy_at(ix) * 100 >= SPLIT_IN_PERCENT * total {
                inside.push(i);
            }
            let (num, den) = (2 * inter.copy_at(ix), total + src_total.copy_at(ix));
            if den > 0 && num * 100 >= THRESHOLD_PERCENT * den {
                let better = item.dice.is_none_or(|(_, bn, bd)| {
                    u128::from(num) * u128::from(bd) >= u128::from(bn) * u128::from(den)
                });
                if better {
                    item.dice = Some((i, num, den));
                }
            }
        }
        if joined.len() >= 2 {
            item.join = joined.last().copied();
        } else if inside.len() == 1 {
            item.split = Some(inside.copy_at(0));
        }
        for &i in &touched {
            *inter.at_mut(i as usize) = 0;
            *own.at_mut(i as usize) = 0;
            *seen.at_mut(i as usize) = false;
        }
        touched.clear();
        scored.push(item);
    }
    let mut covered: Vec<HashSet<u64>> = vec![HashSet::new(); left_src.len()];
    let mut cover = vec![0u64; left_src.len()];
    for item in &scored {
        let Some(i) = item.split else { continue };
        let ix = i as usize;
        for &token in item.bag.tokens() {
            if src_bags.at(ix).contains(token) && covered.at_mut(ix).insert(token) {
                *cover.at_mut(ix) += rarity.weight(token);
            }
        }
        budget.spend(item.bag.tokens().len());
    }
    for item in &scored {
        let pick = item.join.or_else(|| {
            item.split.filter(|&i| {
                cover.copy_at(i as usize) * 100
                    >= SPLIT_COVER_PERCENT * src_total.copy_at(i as usize)
            })
        });
        let pick = pick.or(item.dice.map(|(i, _, _)| i));
        if let Some(i) = pick {
            out.push((left_src.copy_at(i as usize), item.tree, How::Edited));
        }
    }
    out
}

struct Scored {
    tree: u32,
    bag: Bag,
    join: Option<u32>,
    split: Option<u32>,
    dice: Option<(u32, u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Source,
    Tree,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log2_is_exact_on_powers_of_two_and_grows() {
        assert_eq!(log2_q16(1), 0);
        assert_eq!(log2_q16(2), 1 << 16);
        assert_eq!(log2_q16(1024), 10 << 16);
        let three = log2_q16(3);
        assert!((103_800..103_900).contains(&three), "{three}");
        assert!(log2_q16(5) > three);
    }

    #[test]
    fn words_fold_case_and_drop_punctuation() {
        let mut check = || true;
        let mut budget = Budget::new(usize::MAX, &mut check);
        let a = Bag::of_text("In Summary, the plan.", &mut budget);
        let b = Bag::of_text("in summary the PLAN", &mut budget);
        assert_eq!(a, b);
        assert_eq!(a.tokens().len(), 4);
    }
}
