//! Group placement for the layered layout.

use super::super::one_line;
use super::coordinate::{Grid, node_centers};
use super::{GROUP_GAP, GROUP_PAD, Group, Item, Ranks};
use crate::diagrams::budget::Budget;
use crate::diagrams::svg::LINE_HEIGHT;
use weavon_ast::SortCold as _;

/// How the groups nest.
pub(super) struct Nesting {
    /// For each group, whether each node is a member.
    has_node: Vec<Vec<bool>>,
    /// For each group, the deeper groups whose members are all its members.
    inner: Vec<Vec<usize>>,
    /// For each group, the innermost group around it, or `None` at the top.
    parent: Vec<Option<usize>>,
    /// For each node, the innermost group that has it, or `None`.
    pub(super) node_parent: Vec<Option<usize>>,
}

impl Nesting {
    pub(super) fn new(
        groups: &[Group],
        count: usize,
        budget: &Budget,
    ) -> crate::StrResult<Nesting> {
        let mut has_node = Vec::with_capacity(groups.len());
        let mut inner = vec![Vec::new(); groups.len()];
        let mut parent = vec![None; groups.len()];
        let mut node_parent = vec![None; count];
        for (index, group) in groups.iter().enumerate() {
            budget.step()?;
            let record = |slot: &mut Option<usize>| {
                if slot.is_none_or(|old| groups[old].depth <= group.depth) {
                    *slot = Some(index);
                }
            };
            let mut has = vec![false; count];
            for &member in &group.members {
                budget.step()?;
                if let Some(flag) = has.get_mut(member) {
                    *flag = true;
                    record(&mut node_parent[member]);
                }
            }
            'child: for (child, other) in groups.iter().enumerate() {
                budget.step()?;
                if other.depth <= group.depth {
                    continue;
                }
                for &member in &other.members {
                    budget.step()?;
                    if !has.get(member).copied().unwrap_or(false) {
                        continue 'child;
                    }
                }
                inner[index].push(child);
                record(&mut parent[child]);
            }
            has_node.push(has);
        }
        Ok(Nesting {
            has_node,
            inner,
            parent,
            node_parent,
        })
    }
}

/// A child of a group, or of the diagram at the top level.
#[derive(Debug, Clone, Copy)]
enum Child {
    Group(usize),
    Node(usize),
}

/// The extent of a group box or a node box along the ranks and across them.
#[derive(Debug, Clone, Copy)]
struct Span {
    along: (f64, f64),
    across: (f64, f64),
}

impl Span {
    fn new((x0, y0, x1, y1): (f64, f64, f64, f64), horizontal: bool) -> Span {
        if horizontal {
            Span {
                along: (y0, y1),
                across: (x0, x1),
            }
        } else {
            Span {
                along: (x0, x1),
                across: (y0, y1),
            }
        }
    }
}

/// The spans of the group boxes and the node boxes at one moment.
struct Spans {
    groups: Vec<Option<Span>>,
    nodes: Vec<Span>,
}

impl Spans {
    fn of(&self, child: Child) -> Option<Span> {
        match child {
            Child::Group(index) => self.groups.get(index).copied().flatten(),
            Child::Node(node) => self.nodes.get(node).copied(),
        }
    }
}

/// Moves the children of each group, and of the diagram, apart along the
/// ranks until no child group box overlaps a sibling box that shares its
/// ranks. Two nodes in one rank never overlap, so a node moves only away
/// from a group. The innermost children move first, so that each group box
/// holds its separated children.
pub(super) fn separate_groups(
    sizes: &[(f64, f64)],
    ranks: &Ranks,
    groups: &[Group],
    group_order: &[usize],
    nesting: &Nesting,
    grid: &mut Grid,
    budget: &Budget,
) {
    let Some(deepest) = groups.iter().map(|group| group.depth).max() else {
        return;
    };
    let horizontal = grid.direction.horizontal();
    let spans = |grid: &Grid| {
        let centers = node_centers(grid, &ranks.position);
        let boxes = group_boxes(groups, group_order, nesting, &centers, sizes);
        let nodes = centers
            .iter()
            .zip(sizes)
            .map(|(&(x, y), &(width, height))| {
                let half = (width / 2.0, height / 2.0);
                Span::new((x - half.0, y - half.1, x + half.0, y + half.1), horizontal)
            })
            .collect();
        let groups = boxes
            .into_iter()
            .map(|bounds| bounds.map(|bounds| Span::new(bounds, horizontal)))
            .collect();
        Spans { groups, nodes }
    };
    let depth_of =
        |group: Option<usize>| group.and_then(|index| groups.get(index)).map(|g| g.depth);
    for depth in (0..=deepest).rev() {
        if budget.spent() {
            return;
        }
        let parent_depth = depth.checked_sub(1);
        let mut level: Vec<(Option<usize>, Child)> = (0..groups.len())
            .filter(|&index| groups.get(index).is_some_and(|group| group.depth == depth))
            .map(|index| {
                (
                    nesting.parent.get(index).copied().flatten(),
                    Child::Group(index),
                )
            })
            .chain(
                nesting
                    .node_parent
                    .iter()
                    .enumerate()
                    .filter(|&(_, &parent)| depth_of(parent) == parent_depth)
                    .map(|(node, &parent)| (parent, Child::Node(node))),
            )
            .collect();
        let mut current = spans(grid);
        level.sort_cold_by(|a, b| {
            let start = |child| current.of(child).map_or(0.0, |span| span.along.0);
            start(a.1).total_cmp(&start(b.1))
        });
        let mut placed: Vec<(Option<usize>, Child)> = Vec::new();
        for (parent, child) in level {
            if budget.spent() {
                return;
            }
            let Some(own) = current.of(child) else {
                continue;
            };
            let push = placed
                .iter()
                .filter(|(other_parent, other)| {
                    *other_parent == parent
                        && (matches!(child, Child::Group(_)) || matches!(other, Child::Group(_)))
                })
                .filter_map(|&(_, other)| current.of(other))
                .filter(|other| other.across.0 < own.across.1 && own.across.0 < other.across.1)
                .map(|other| other.along.1 + GROUP_GAP - own.along.0)
                .fold(0.0, f64::max);
            if push > 0.0 {
                shift(ranks, groups, nesting, child, own.along.0, push, grid);
                current = spans(grid);
            }
            placed.push((parent, child));
        }
    }
}

/// Moves `child` by `push` along its ranks, with each item that comes after
/// the start of the child in those ranks. The order in each rank stays, so
/// no item lands on another item.
fn shift(
    ranks: &Ranks,
    groups: &[Group],
    nesting: &Nesting,
    child: Child,
    start: f64,
    push: f64,
    grid: &mut Grid,
) {
    let members: &[usize] = match &child {
        Child::Group(index) => groups.get(*index).map_or(&[], |group| &group.members),
        Child::Node(node) => std::slice::from_ref(node),
    };
    let in_child = |item: &Item| match (child, item.node) {
        (Child::Node(node), found) => found == Some(node),
        (Child::Group(index), Some(node)) => nesting
            .has_node
            .get(index)
            .and_then(|has| has.get(node))
            .copied()
            .unwrap_or(false),
        (Child::Group(index), None) => item.group.is_some_and(|key| {
            key == index
                || nesting
                    .inner
                    .get(index)
                    .is_some_and(|inner| inner.contains(&key))
        }),
    };
    let layers = members
        .iter()
        .filter_map(|&member| ranks.position.get(member).map(|&(layer, _)| layer));
    let (Some(first), Some(last)) = (layers.clone().min(), layers.max()) else {
        return;
    };
    for layer in first..=last {
        let (Some(items), Some(points)) = (ranks.layers.get(layer), grid.centers.get_mut(layer))
        else {
            continue;
        };
        let from = items
            .iter()
            .zip(points.iter())
            .filter(|(item, _)| in_child(item))
            .map(|(_, point)| point.0)
            .reduce(f64::min)
            .unwrap_or(start);
        for point in points.iter_mut().filter(|point| point.0 >= from) {
            point.0 += push;
        }
    }
}

pub(super) fn group_boxes(
    groups: &[Group],
    group_order: &[usize],
    nesting: &Nesting,
    node_center: &[(f64, f64)],
    sizes: &[(f64, f64)],
) -> Vec<Option<(f64, f64, f64, f64)>> {
    let mut group_boxes: Vec<Option<(f64, f64, f64, f64)>> = vec![None; groups.len()];
    for &index in group_order.iter().rev() {
        let Some(group) = groups.get(index) else {
            continue;
        };
        let mut bounds: Option<(f64, f64, f64, f64)> = None;
        for &member in &group.members {
            let (x, y) = node_center.get(member).copied().unwrap_or((0.0, 0.0));
            let (width, height) = sizes.get(member).copied().unwrap_or((0.0, 0.0));
            bounds = Some(merge(
                bounds,
                (
                    x - width / 2.0,
                    y - height / 2.0,
                    x + width / 2.0,
                    y + height / 2.0,
                ),
            ));
        }
        for &inner in nesting.inner.get(index).into_iter().flatten() {
            if let Some(inner_box) = group_boxes.get(inner).copied().flatten() {
                bounds = Some(merge(bounds, inner_box));
            }
        }
        if let Some(slot) = group_boxes.get_mut(index) {
            *slot = bounds.map(|(x0, y0, x1, y1)| {
                let title_band = if one_line(&group.title).is_empty() {
                    0.0
                } else {
                    LINE_HEIGHT + 6.0
                };
                (
                    x0 - GROUP_PAD,
                    y0 - GROUP_PAD - title_band,
                    x1 + GROUP_PAD,
                    y1 + GROUP_PAD,
                )
            });
        }
    }
    group_boxes
}
pub(super) fn merge(
    bounds: Option<(f64, f64, f64, f64)>,
    other: (f64, f64, f64, f64),
) -> (f64, f64, f64, f64) {
    match bounds {
        None => other,
        Some(b) => (
            b.0.min(other.0),
            b.1.min(other.1),
            b.2.max(other.2),
            b.3.max(other.3),
        ),
    }
}
