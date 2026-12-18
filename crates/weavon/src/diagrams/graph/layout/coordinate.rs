//! Coordinate assignment for the layered layout.

use crate::diagrams::budget::Budget;
use crate::diagrams::graph::Direction;

use super::{GROUP_PAD, Item, NODE_GAP, RANK_GAP};
use weavon_ast::SortCold as _;

pub(super) struct Grid {
    pub(super) direction: Direction,
    pub(super) centers: Vec<Vec<(f64, f64)>>,
    total_across: f64,
}

impl Grid {
    pub(super) fn to_xy(&self, (along, across): (f64, f64)) -> (f64, f64) {
        let total_across = self.total_across;
        match self.direction {
            Direction::TopBottom => (along, across),
            Direction::BottomTop => (along, total_across - across),
            Direction::LeftRight => (across, along),
            Direction::RightLeft => (total_across - across, along),
        }
    }
}

pub(super) fn assign_coordinates(
    direction: Direction,
    has_labels: bool,
    layers: &[Vec<Item>],
    place: &[Vec<f64>],
    chains: &[Vec<(usize, usize)>],
    budget: &Budget,
) -> Grid {
    let rank_gap = if has_labels {
        RANK_GAP + 24.0
    } else {
        RANK_GAP
    };
    let mut centers = Vec::with_capacity(layers.len());
    let mut start = 0.0;
    let mut widest = 0.0_f64;
    for (layer, layer_place) in layers.iter().zip(place) {
        if budget.spent() {
            break;
        }
        let thickness = layer.iter().map(|item| item.across).fold(0.0, f64::max);
        let middle = start + thickness / 2.0;
        start += thickness + rank_gap;
        let mut slots: Vec<usize> = (0..layer.len()).collect();
        let p_of = |i: usize| layer_place.get(i).copied().unwrap_or(0.0);
        slots.sort_cold_by(|a, b| p_of(*a).total_cmp(&p_of(*b)));
        let mut points = vec![(0.0, middle); layer.len()];
        let mut cursor = 0.0;
        let mut previous_group: Option<Option<usize>> = None;
        for slot in slots {
            if budget.spent() {
                break;
            }
            let Some(&item) = layer.get(slot) else {
                continue;
            };
            if let Some(previous) = previous_group {
                cursor += NODE_GAP;
                if previous != item.group {
                    cursor += GROUP_PAD * 2.0;
                }
            }
            if let Some(point) = points.get_mut(slot) {
                point.0 = cursor + item.along / 2.0;
            }
            cursor += item.along;
            previous_group = Some(item.group);
        }
        widest = widest.max(cursor);
        centers.push(points);
    }
    align_layers(chains, widest, &mut centers, budget);
    normalize(&mut centers);
    Grid {
        direction,
        centers,
        total_across: start - rank_gap,
    }
}

/// How many sweeps the rank alignment does.
const ALIGN_SWEEPS: usize = 4;

/// Shifts each rank to the median position that its neighbours prefer, without
/// making the drawing wider than the widest rank.
fn align_layers(
    chains: &[Vec<(usize, usize)>],
    widest: f64,
    centers: &mut [Vec<(f64, f64)>],
    budget: &Budget,
) {
    let mut neighbours: Vec<Vec<(usize, usize, usize)>> = vec![Vec::new(); centers.len()];
    for chain in chains {
        for pair in chain.windows(2) {
            if budget.spent() {
                return;
            }
            let &[(upper_layer, upper), (lower_layer, lower)] = pair else {
                continue;
            };
            if upper_layer + 1 != lower_layer {
                continue;
            }
            if let Some(list) = neighbours.get_mut(upper_layer) {
                list.push((lower_layer, upper, lower));
            }
            if let Some(list) = neighbours.get_mut(lower_layer) {
                list.push((upper_layer, lower, upper));
            }
        }
    }
    let mut offset = vec![0.0; centers.len()];
    for _ in 0..ALIGN_SWEEPS {
        if budget.spent() {
            break;
        }
        for layer in 1..centers.len() {
            relax(layer, &neighbours, centers, &mut offset);
        }
        for layer in (0..centers.len().saturating_sub(1)).rev() {
            relax(layer, &neighbours, centers, &mut offset);
        }
    }
    let (min, max) = centers
        .iter()
        .zip(&offset)
        .flat_map(|(points, &shift)| points.iter().map(move |point| point.0 + shift))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), value| {
            (min.min(value), max.max(value))
        });
    if max - min > widest && max > min {
        let scale = widest / (max - min);
        for shift in &mut offset {
            *shift *= scale;
        }
    }
    for (points, &shift) in centers.iter_mut().zip(&offset) {
        for point in points {
            point.0 += shift;
        }
    }
}

/// Moves one rank to the median of the positions its neighbours prefer.
fn relax(
    layer: usize,
    neighbours: &[Vec<(usize, usize, usize)>],
    centers: &[Vec<(f64, f64)>],
    offset: &mut [f64],
) {
    let (Some(list), Some(points)) = (neighbours.get(layer), centers.get(layer)) else {
        return;
    };
    let targets: Vec<f64> = list
        .iter()
        .filter_map(|&(other, own_slot, other_slot)| {
            let own = points.get(own_slot)?.0;
            let theirs =
                centers.get(other)?.get(other_slot)?.0 + offset.get(other).copied().unwrap_or(0.0);
            Some(theirs - own)
        })
        .collect();
    if !targets.is_empty()
        && let Some(slot) = offset.get_mut(layer)
    {
        *slot = targets.iter().sum::<f64>() / targets.len() as f64;
    }
}

/// Moves the drawing so that its leftmost point is at 0.
fn normalize(centers: &mut [Vec<(f64, f64)>]) {
    let min = centers
        .iter()
        .flatten()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min);
    if !min.is_finite() {
        return;
    }
    for points in centers {
        for point in points {
            point.0 -= min;
        }
    }
}

pub(super) fn node_centers(grid: &Grid, position: &[(usize, usize)]) -> Vec<(f64, f64)> {
    position
        .iter()
        .map(|&(layer, slot)| {
            grid.to_xy(
                grid.centers
                    .get(layer)
                    .and_then(|points| points.get(slot))
                    .copied()
                    .unwrap_or((0.0, 0.0)),
            )
        })
        .collect()
}
