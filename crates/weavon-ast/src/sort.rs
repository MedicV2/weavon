//! A stable sort that keeps one shared copy of the sort code in the binary.
//!
//! The standard `sort_by` makes one copy of the sort algorithm for each
//! element type and each closure. A binary with 100 call sites contains 100
//! copies of 1 KB to 3 KB each. The methods of [`SortCold`] sort a list of
//! indices with one non-generic function, and then move the elements to their
//! new positions. Only the small move step is generic.
//!
//! The result is the same as the result of the stable standard sort. Each
//! comparison is a dynamic call, so use these methods on cold paths only, not
//! in the hot loops of a reader or a writer.

use crate::slicing::SliceExt as _;
use std::cmp::Ordering;

/// Stable sort methods that share one copy of the sort code. See the
/// [module documentation](self).
pub trait SortCold<T> {
    /// Sorts the slice stably with a comparison function, as `sort_by` does.
    fn sort_cold_by<F: FnMut(&T, &T) -> Ordering>(&mut self, compare: F);

    /// Sorts the slice stably with a key function, as `sort_by_key` does.
    fn sort_cold_by_key<K: Ord, F: FnMut(&T) -> K>(&mut self, key: F);

    /// Sorts the slice stably, as `sort` does.
    fn sort_cold(&mut self)
    where
        T: Ord;
}

impl<T> SortCold<T> for [T] {
    #[inline]
    fn sort_cold_by<F: FnMut(&T, &T) -> Ordering>(&mut self, mut compare: F) {
        sort_dyn(self, &mut compare);
    }

    #[inline]
    fn sort_cold_by_key<K: Ord, F: FnMut(&T) -> K>(&mut self, mut key: F) {
        sort_dyn(self, &mut |a: &T, b: &T| key(a).cmp(&key(b)));
    }

    #[inline]
    fn sort_cold(&mut self)
    where
        T: Ord,
    {
        sort_dyn(self, &mut |a: &T, b: &T| a.cmp(b));
    }
}

fn sort_dyn<T>(items: &mut [T], compare: &mut dyn FnMut(&T, &T) -> Ordering) {
    if items.len() < 2 {
        return;
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    {
        let items: &[T] = items;
        sort_indices(&mut order, &mut |a, b| compare(items.at(a), items.at(b)));
    }
    permute(items, &mut order);
}

/// The one shared copy of the sort algorithm.
#[inline(never)]
fn sort_indices(order: &mut [usize], compare: &mut dyn FnMut(usize, usize) -> Ordering) {
    order.sort_by(|&a, &b| compare(a, b));
}

/// Moves `items[order[i]]` to position `i` for each `i`. Each cycle of the
/// permutation is followed one time, and `order` marks the visited positions.
fn permute<T>(items: &mut [T], order: &mut [usize]) {
    for start in 0..items.len() {
        let mut position = start;
        loop {
            let source = order.copy_at(position);
            order[position] = position;
            if source == start {
                break;
            }
            items.swap(position, source);
            position = source;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SortCold;

    #[test]
    fn matches_the_standard_stable_sort() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for len in 0..200 {
            let mut items: Vec<(u8, usize)> = (0..len)
                .map(|i| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    ((seed % 7) as u8, i)
                })
                .collect();
            let mut expected = items.clone();
            expected.sort_by_key(|item| item.0);
            items.sort_cold_by_key(|item| item.0);
            assert_eq!(items, expected);
        }
    }

    #[test]
    fn sorts_owned_values() {
        let mut words: Vec<String> = ["pear", "apple", "fig", "apple"]
            .iter()
            .map(|word| word.to_string())
            .collect();
        words.sort_cold();
        assert_eq!(words, ["apple", "apple", "fig", "pear"]);
        words.sort_cold_by(|a, b| b.len().cmp(&a.len()));
        assert_eq!(words, ["apple", "apple", "pear", "fig"]);
    }
}
