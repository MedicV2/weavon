//! Layer ordering for the layered layout.

use super::{Item, SWEEPS};
use crate::diagrams::budget::Budget;
use weavon_ast::SortCold as _;

/// The neighbour slots of each slot, for each layer.
type Neighbours = Vec<Vec<Vec<usize>>>;

pub(super) fn order_layers(
    layers: &[Vec<Item>],
    chains: &[Vec<(usize, usize)>],
    budget: &Budget,
) -> Vec<Vec<f64>> {
    let (neighbours_up, neighbours_down) = neighbours(layers, chains);
    let mut place: Vec<Vec<f64>> = layers
        .iter()
        .map(|layer| (0..layer.len()).map(|slot| slot as f64).collect())
        .collect();
    for (layer, current) in layers.iter().zip(&mut place) {
        let order: Vec<usize> = (0..layer.len()).collect();
        for (new_place, slot) in group_together(order, layer).into_iter().enumerate() {
            if let Some(value) = current.get_mut(slot) {
                *value = new_place as f64;
            }
        }
    }
    let mut best = place.clone();
    let mut best_crossings = crossings(&best, &neighbours_down, budget);
    for _ in 0..SWEEPS {
        if budget.spent() {
            break;
        }
        for layer_index in 1..layers.len() {
            if budget.spent() {
                return best;
            }
            if let Some((left, right)) = place.split_at_mut_checked(layer_index)
                && let (Some(other), Some(current), Some(neigh)) = (
                    left.last(),
                    right.first_mut(),
                    neighbours_up.get(layer_index),
                )
            {
                reorder(layer_index, neigh, other, current, layers);
            }
        }
        remember(
            &place,
            &neighbours_down,
            &mut best,
            &mut best_crossings,
            budget,
        );
        for layer_index in (0..layers.len().saturating_sub(1)).rev() {
            if budget.spent() {
                return best;
            }
            if let Some((left, right)) = place.split_at_mut_checked(layer_index + 1)
                && let (Some(current), Some(other), Some(neigh)) = (
                    left.last_mut(),
                    right.first(),
                    neighbours_down.get(layer_index),
                )
            {
                reorder(layer_index, neigh, other, current, layers);
            }
        }
        remember(
            &place,
            &neighbours_down,
            &mut best,
            &mut best_crossings,
            budget,
        );
    }
    for pass in 0..TRANSPOSE_PASSES {
        if budget.spent() {
            break;
        }
        if !transpose_pass(
            layers,
            &neighbours_up,
            &neighbours_down,
            &mut place,
            pass % 2 == 1,
            budget,
        ) {
            break;
        }
        remember(
            &place,
            &neighbours_down,
            &mut best,
            &mut best_crossings,
            budget,
        );
    }
    best
}

/// The neighbours of each slot in the layer above and below.
fn neighbours(layers: &[Vec<Item>], chains: &[Vec<(usize, usize)>]) -> (Neighbours, Neighbours) {
    let mut up: Neighbours = layers
        .iter()
        .map(|layer| vec![Vec::new(); layer.len()])
        .collect();
    let mut down = up.clone();
    for chain in chains {
        for pair in chain.windows(2) {
            let &[(upper_layer, upper), (lower_layer, lower)] = pair else {
                continue;
            };
            if upper_layer + 1 != lower_layer {
                continue;
            }
            if let Some(list) = down
                .get_mut(upper_layer)
                .and_then(|layer| layer.get_mut(upper))
            {
                list.push(lower);
            }
            if let Some(list) = up
                .get_mut(lower_layer)
                .and_then(|layer| layer.get_mut(lower))
            {
                list.push(upper);
            }
        }
    }
    (up, down)
}

/// How many passes the adjacent swap does.
const TRANSPOSE_PASSES: usize = 4;

/// Swaps adjacent slots while the swap removes crossings. `reverse` visits
/// the layers from the bottom up. Returns whether anything changed.
fn transpose_pass(
    layers: &[Vec<Item>],
    up: &Neighbours,
    down: &Neighbours,
    place: &mut [Vec<f64>],
    reverse: bool,
    budget: &Budget,
) -> bool {
    let mut improved = false;
    for index in 0..layers.len() {
        let layer_index = if reverse {
            layers.len() - 1 - index
        } else {
            index
        };
        if budget.spent() {
            break;
        }
        let Some(layer) = layers.get(layer_index) else {
            continue;
        };
        let Some((above, rest)) = place.split_at_mut_checked(layer_index) else {
            continue;
        };
        let Some((layer_place, below)) = rest.split_first_mut() else {
            continue;
        };
        let sides = [
            (up.get(layer_index), above.last()),
            (down.get(layer_index), below.first()),
        ];
        let mut order: Vec<usize> = (0..layer.len()).collect();
        order.sort_cold_by(|&a, &b| {
            let at = |slot: usize| layer_place.get(slot).copied().unwrap_or(0.0);
            at(a).total_cmp(&at(b))
        });
        let mut index = 0;
        while let (Some(&a), Some(&b)) = (order.get(index), order.get(index + 1)) {
            if budget.spent() {
                break;
            }
            let same_group =
                layer.get(a).map(|item| item.group) == layer.get(b).map(|item| item.group);
            if !same_group {
                index += 1;
                continue;
            }
            let mut before = 0;
            let mut after = 0;
            for (neighbours, adjacent) in sides {
                let (Some(neighbours), Some(adjacent)) = (neighbours, adjacent) else {
                    continue;
                };
                let first = neighbours.get(a).map_or(&[][..], Vec::as_slice);
                let second = neighbours.get(b).map_or(&[][..], Vec::as_slice);
                before += inversions(first, second, adjacent, budget);
                after += inversions(second, first, adjacent, budget);
            }
            if after < before {
                layer_place.swap(a, b);
                order.swap(index, index + 1);
                improved = true;
                index = index.saturating_sub(1);
            } else {
                index += 1;
            }
        }
    }
    improved
}

/// The crossings of the current order, from the places of the edge ends.
fn crossings(place: &[Vec<f64>], down: &Neighbours, budget: &Budget) -> usize {
    let mut total = 0;
    for (layer, lists) in down.iter().enumerate() {
        if budget.spent() {
            return total;
        }
        let (Some(upper), Some(lower)) = (place.get(layer), place.get(layer + 1)) else {
            continue;
        };
        let edges: Vec<(f64, f64)> = lists
            .iter()
            .enumerate()
            .flat_map(|(slot, list)| {
                let at = upper.get(slot).copied().unwrap_or(0.0);
                list.iter()
                    .map(move |&child| (at, lower.get(child).copied().unwrap_or(0.0)))
            })
            .collect();
        for (index, &(upper_a, lower_a)) in edges.iter().enumerate() {
            if budget.spent() {
                return total;
            }
            for &(upper_b, lower_b) in &edges[index + 1..] {
                if budget.spent() {
                    return total;
                }
                if (upper_a < upper_b && lower_a > lower_b)
                    || (upper_a > upper_b && lower_a < lower_b)
                {
                    total += 1;
                }
            }
        }
    }
    total
}

/// Saves `place` when it has fewer crossings than the saved order.
fn remember(
    place: &[Vec<f64>],
    down: &Neighbours,
    best: &mut [Vec<f64>],
    best_crossings: &mut usize,
    budget: &Budget,
) {
    let count = crossings(place, down, budget);
    if count < *best_crossings {
        *best_crossings = count;
        best.clone_from_slice(place);
    }
}

/// The number of pairs where a neighbour `x` in `first` lies after a
/// neighbour `y` in `second`, by their places in the `adjacent` layer.
fn inversions(first: &[usize], second: &[usize], adjacent: &[f64], budget: &Budget) -> usize {
    let at = |slot: usize| adjacent.get(slot).copied().unwrap_or(0.0);
    let mut count = 0;
    for &x in first {
        for &y in second {
            if budget.spent() {
                return count;
            }
            count += usize::from(at(y).total_cmp(&at(x)).is_lt());
        }
    }
    count
}

fn reorder(
    layer_index: usize,
    neighbours: &[Vec<usize>],
    adjacent: &[f64],
    place: &mut [f64],
    layers: &[Vec<Item>],
) {
    let Some(layer) = layers.get(layer_index) else {
        return;
    };
    let mut keys: Vec<(f64, usize)> = neighbours
        .iter()
        .zip(place.iter())
        .enumerate()
        .map(|(slot, (list, &current))| {
            let key = if list.is_empty() {
                current
            } else {
                list.iter().filter_map(|&n| adjacent.get(n)).sum::<f64>() / list.len() as f64
            };
            (key, slot)
        })
        .collect();
    let p_of = |i: usize| place.get(i).copied().unwrap_or(0.0);
    keys.sort_cold_by(|a, b| a.0.total_cmp(&b.0).then(p_of(a.1).total_cmp(&p_of(b.1))));
    let sorted = group_together(keys.iter().map(|&(_, slot)| slot).collect(), layer);
    for (new_place, slot) in sorted.into_iter().enumerate() {
        if let Some(slot_val) = place.get_mut(slot) {
            *slot_val = new_place as f64;
        }
    }
}

/// Orders the slots so that the members of one group are next to each
/// other, at the place of the first member.
fn group_together(order: Vec<usize>, layer: &[Item]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(order.len());
    let mut done = vec![false; layer.len()];
    for (position, &slot) in order.iter().enumerate() {
        let Some(flag) = done.get_mut(slot) else {
            continue;
        };
        if *flag {
            continue;
        }
        *flag = true;
        out.push(slot);
        if let Some(group) = layer.get(slot).and_then(|item| item.group) {
            for &other in order.iter().skip(position + 1) {
                if let Some(other_flag) = done.get_mut(other)
                    && !*other_flag
                    && layer.get(other).and_then(|item| item.group) == Some(group)
                {
                    *other_flag = true;
                    out.push(other);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagrams::budget::{CHECK_EVERY, ending_at, past};
    use crate::diagrams::graph::layout::Item;

    fn item(node: usize) -> Item {
        Item {
            node: Some(node),
            along: 10.0,
            across: 10.0,
            group: None,
        }
    }

    fn unbounded() -> Budget {
        Budget::none()
    }

    #[test]
    fn transpose_removes_a_crossing() {
        let layers = vec![vec![item(0), item(1)], vec![item(2), item(3)]];
        let chains = vec![vec![(0, 0), (1, 1)], vec![(0, 1), (1, 0)]];
        let (up, down) = neighbours(&layers, &chains);
        let mut place = vec![vec![0.0, 1.0], vec![0.0, 1.0]];
        let before = crossings(&place, &down, &unbounded());
        transpose_pass(&layers, &up, &down, &mut place, false, &unbounded());
        let after = crossings(&place, &down, &unbounded());
        assert_eq!(before, 1, "the test needs a crossing");
        assert_eq!(after, 0);
    }

    #[test]
    fn transpose_keeps_an_order_without_crossings() {
        let layers = vec![vec![item(0), item(1)], vec![item(2), item(3)]];
        let chains = vec![vec![(0, 0), (1, 1)], vec![(0, 1), (1, 0)]];
        let (up, down) = neighbours(&layers, &chains);
        let mut place = vec![vec![0.0, 1.0], vec![1.0, 0.0]];
        assert_eq!(
            crossings(&place, &down, &unbounded()),
            0,
            "the test needs no crossing"
        );
        transpose_pass(&layers, &up, &down, &mut place, false, &unbounded());
        assert_eq!(place, vec![vec![0.0, 1.0], vec![1.0, 0.0]]);
    }

    #[test]
    fn transpose_reads_the_places_of_the_adjacent_layer() {
        let mut layers = vec![vec![item(0), item(1)], vec![item(2), item(3)]];
        layers[0][0].group = Some(0);
        layers[0][1].group = Some(1);
        let chains = vec![vec![(0, 0), (1, 0)], vec![(0, 1), (1, 1)]];
        let (up, down) = neighbours(&layers, &chains);
        let mut place = vec![vec![1.0, 0.0], vec![0.0, 1.0]];
        assert_eq!(
            crossings(&place, &down, &unbounded()),
            1,
            "the test needs a crossing"
        );
        transpose_pass(&layers, &up, &down, &mut place, false, &unbounded());
        assert_eq!(place, vec![vec![1.0, 0.0], vec![1.0, 0.0]]);
        assert_eq!(crossings(&place, &down, &unbounded()), 0);
    }

    #[test]
    fn transpose_keeps_groups_apart() {
        let mut layers = vec![vec![item(0), item(1)], vec![item(2), item(3)]];
        layers[0][0].group = Some(0);
        layers[0][1].group = Some(1);
        layers[1][0].group = Some(0);
        layers[1][1].group = Some(1);
        let chains = vec![vec![(0, 0), (1, 1)], vec![(0, 1), (1, 0)]];
        let (up, down) = neighbours(&layers, &chains);
        let mut place = vec![vec![0.0, 1.0], vec![0.0, 1.0]];
        transpose_pass(&layers, &up, &down, &mut place, false, &unbounded());
        assert_eq!(place, vec![vec![0.0, 1.0], vec![0.0, 1.0]]);
        assert_eq!(crossings(&place, &down, &unbounded()), 1);
    }

    #[test]
    fn ordering_never_increases_crossings() {
        let layers = vec![
            vec![item(0), item(1)],
            vec![item(2), item(3)],
            vec![item(4), item(5)],
        ];
        let chains = vec![
            vec![(0, 0), (1, 0), (2, 0)],
            vec![(0, 1), (1, 1), (2, 1)],
            vec![(0, 0), (1, 1), (2, 0)],
            vec![(0, 1), (1, 0), (2, 1)],
        ];
        let (_, down) = neighbours(&layers, &chains);
        let initial: Vec<Vec<f64>> = layers
            .iter()
            .map(|layer| (0..layer.len()).map(|slot| slot as f64).collect())
            .collect();
        let before = crossings(&initial, &down, &unbounded());
        assert!(before > 0, "the test needs a crossing");
        let after = crossings(
            &order_layers(&layers, &chains, &unbounded()),
            &down,
            &unbounded(),
        );
        assert!(after <= before, "{after} is more than {before}");
    }

    #[test]
    fn keeps_the_best_order_when_the_sweeps_oscillate() {
        let layers: Vec<Vec<Item>> = (0..3)
            .map(|layer| (0..3).map(|slot| item(layer * 3 + slot)).collect())
            .collect();
        let chains = vec![
            vec![(0, 0), (1, 1)],
            vec![(0, 0), (1, 2)],
            vec![(0, 1), (1, 0)],
            vec![(1, 0), (2, 0)],
            vec![(1, 1), (2, 1)],
        ];
        let (_, down) = neighbours(&layers, &chains);
        let ordered = order_layers(&layers, &chains, &unbounded());
        assert_eq!(crossings(&ordered, &down, &unbounded()), 0);
    }

    #[test]
    fn a_spent_budget_stops_the_ordering_of_a_dense_layer_pair() {
        let layers = vec![
            (0..64).map(item).collect::<Vec<_>>(),
            (64..128).map(item).collect(),
        ];
        let chains: Vec<Vec<(usize, usize)>> = (0..64)
            .flat_map(|top| {
                (0..CHECK_EVERY / 64).map(move |step| vec![(0, top), (1, (63 - top + step) % 64)])
            })
            .collect();
        let initial: Vec<Vec<f64>> = layers
            .iter()
            .map(|layer| (0..layer.len()).map(|slot| slot as f64).collect())
            .collect();
        assert_ne!(
            order_layers(&layers, &chains, &unbounded()),
            initial,
            "the test needs a reorder"
        );
        assert_eq!(order_layers(&layers, &chains, &ending_at(past())), initial);
    }
}
