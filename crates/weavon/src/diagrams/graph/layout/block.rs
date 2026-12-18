use crate::diagrams::svg::LINE_HEIGHT;

use super::super::{Direction, Endpoint, Group, Limits, one_line};
use super::{BoxLayout, GROUP_PAD, compute_layout};

struct Laid {
    group: usize,
    size: (f64, f64),
    members_from_center: Vec<(usize, (f64, f64))>,
    bends_from_center: Vec<(usize, Vec<(f64, f64)>)>,
}

struct Block {
    item: usize,
    laid: Laid,
}

pub(super) struct Collapsed {
    pub(super) sizes: Vec<(f64, f64)>,
    pub(super) edges: Vec<(usize, usize)>,
    item_of: Vec<usize>,
    blocks: Vec<Block>,
}

impl Collapsed {
    pub(super) fn place_members(&self, items: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let mut centers: Vec<(f64, f64)> = self
            .item_of
            .iter()
            .map(|&item| items.get(item).copied().unwrap_or((0.0, 0.0)))
            .collect();
        for block in &self.blocks {
            let center = items.get(block.item).copied().unwrap_or((0.0, 0.0));
            for &(member, offset) in &block.laid.members_from_center {
                if let Some(slot) = centers.get_mut(member) {
                    *slot = (center.0 + offset.0, center.1 + offset.1);
                }
            }
        }
        centers
    }

    pub(super) fn place_edges(&self, items: &[(f64, f64)], edge_middle: &mut [Vec<(f64, f64)>]) {
        for block in &self.blocks {
            let center = items.get(block.item).copied().unwrap_or((0.0, 0.0));
            for (edge, offsets) in &block.laid.bends_from_center {
                if let Some(middle) = edge_middle.get_mut(*edge) {
                    *middle = offsets
                        .iter()
                        .map(|offset| (center.0 + offset.0, center.1 + offset.1))
                        .collect();
                }
            }
        }
    }

    pub(super) fn outer_groups(&self, groups: &[Group]) -> Vec<Group> {
        groups
            .iter()
            .map(|group| {
                let mut members: Vec<usize> = group
                    .members
                    .iter()
                    .filter_map(|&member| self.item_of.get(member).copied())
                    .collect();
                members.sort_unstable();
                members.dedup();
                let inside_one_block = matches!(
                    members[..],
                    [item] if self.blocks.iter().any(|block| block.item == item)
                );
                if inside_one_block {
                    members.clear();
                }
                Group {
                    title: group.title.clone(),
                    members,
                    depth: group.depth,
                }
            })
            .collect()
    }
}

pub(super) fn collapse(
    direction: Direction,
    sizes: &[(f64, f64)],
    edges: &[(Endpoint, Endpoint)],
    groups: &[Group],
    has_labels: bool,
    limits: Limits,
) -> crate::StrResult<Collapsed> {
    let mut targets: Vec<usize> = Vec::new();
    for &(from, to) in edges {
        for end in [from, to] {
            if let Endpoint::Group(group) = end
                && !targets.contains(&group)
            {
                targets.push(group);
            }
        }
    }
    let roots = outermost(&targets, groups);
    let mut laid_out: Vec<Laid> = Vec::new();
    for &group in &roots {
        laid_out.push(layout_members(
            direction, sizes, edges, groups, group, has_labels, limits,
        )?);
    }
    let mut block_of: Vec<Option<usize>> = vec![None; sizes.len()];
    for (block, laid) in laid_out.iter().enumerate() {
        for &(member, _) in &laid.members_from_center {
            if let Some(slot) = block_of.get_mut(member) {
                *slot = Some(block);
            }
        }
    }
    let mut outer_sizes: Vec<(f64, f64)> = Vec::new();
    let mut item_of: Vec<usize> = vec![usize::MAX; sizes.len()];
    for (node, size) in sizes.iter().enumerate() {
        if block_of.get(node).copied().flatten().is_none() {
            item_of[node] = outer_sizes.len();
            outer_sizes.push(*size);
        }
    }
    let mut blocks: Vec<Block> = Vec::new();
    for laid in laid_out {
        let item = outer_sizes.len();
        outer_sizes.push(laid.size);
        for &(member, _) in &laid.members_from_center {
            if let Some(slot) = item_of.get_mut(member) {
                *slot = item;
            }
        }
        blocks.push(Block { item, laid });
    }
    let block_item = |group: usize| -> Option<usize> {
        if let Some(block) = blocks.iter().find(|block| block.laid.group == group) {
            return Some(block.item);
        }
        blocks
            .iter()
            .find(|block| {
                groups
                    .get(block.laid.group)
                    .zip(groups.get(group))
                    .is_some_and(|(outer, inner)| contains(outer, inner))
            })
            .map(|block| block.item)
    };
    let map = |end: Endpoint| -> usize {
        match end {
            Endpoint::Node(node) => item_of
                .get(node)
                .copied()
                .filter(|&item| item != usize::MAX)
                .unwrap_or(0),
            Endpoint::Group(group) => block_item(group)
                .or_else(|| {
                    groups
                        .get(group)
                        .and_then(|group| group.members.first())
                        .and_then(|&member| item_of.get(member))
                        .copied()
                })
                .unwrap_or(0),
        }
    };
    let outer_edges = edges
        .iter()
        .map(|&(from, to)| (map(from), map(to)))
        .collect();
    Ok(Collapsed {
        sizes: outer_sizes,
        edges: outer_edges,
        item_of,
        blocks,
    })
}

fn contains(outer: &Group, inner: &Group) -> bool {
    inner
        .members
        .iter()
        .all(|member| outer.members.contains(member))
}

fn outermost(targets: &[usize], groups: &[Group]) -> Vec<usize> {
    let mut sorted: Vec<usize> = targets.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted
        .iter()
        .copied()
        .filter(|&group| {
            !sorted.iter().copied().any(|other| {
                if other == group {
                    return false;
                }
                let Some((outer, inner)) = groups.get(other).zip(groups.get(group)) else {
                    return false;
                };
                if inner.members.is_empty() {
                    return false;
                }
                let shared = inner
                    .members
                    .iter()
                    .all(|member| outer.members.contains(member));
                let inside = shared && inner.members.len() < outer.members.len();
                let twin = shared && inner.members.len() == outer.members.len() && other < group;
                inside || twin
            })
        })
        .collect()
}

fn layout_members(
    direction: Direction,
    sizes: &[(f64, f64)],
    edges: &[(Endpoint, Endpoint)],
    groups: &[Group],
    group: usize,
    has_labels: bool,
    limits: Limits,
) -> crate::StrResult<Laid> {
    let members = groups
        .get(group)
        .map(|group| group.members.as_slice())
        .unwrap_or(&[]);
    let local_sizes: Vec<(f64, f64)> = members
        .iter()
        .map(|&member| sizes.get(member).copied().unwrap_or((0.0, 0.0)))
        .collect();
    let mut local_of: Vec<Option<usize>> = vec![None; sizes.len()];
    for (local, &member) in members.iter().enumerate() {
        if let Some(slot) = local_of.get_mut(member) {
            *slot = Some(local);
        }
    }
    let mut local_groups: Vec<Group> = Vec::new();
    let mut group_of: Vec<Option<usize>> = vec![None; groups.len()];
    for (index, inner) in groups.iter().enumerate() {
        if index == group || inner.members.is_empty() {
            continue;
        }
        let mapped: Option<Vec<usize>> = inner
            .members
            .iter()
            .map(|&member| local_of.get(member).copied().flatten())
            .collect();
        if let Some(mapped) = mapped {
            group_of[index] = Some(local_groups.len());
            local_groups.push(Group {
                title: inner.title.clone(),
                members: mapped,
                depth: inner.depth,
            });
        }
    }
    let mut local_edges: Vec<(Endpoint, Endpoint)> = Vec::new();
    let mut local_edge_of: Vec<usize> = Vec::new();
    for (index, &(from, to)) in edges.iter().enumerate() {
        let map = |end: Endpoint| -> Option<Endpoint> {
            match end {
                Endpoint::Node(node) => local_of.get(node).copied().flatten().map(Endpoint::Node),
                Endpoint::Group(inner) => {
                    group_of.get(inner).copied().flatten().map(Endpoint::Group)
                }
            }
        };
        if let (Some(from), Some(to)) = (map(from), map(to)) {
            local_edges.push((from, to));
            local_edge_of.push(index);
        }
    }
    let inner: BoxLayout = compute_layout(
        direction,
        &local_sizes,
        &local_edges,
        &local_groups,
        has_labels,
        limits,
    )?;

    let (min_x, min_y, max_x, max_y) = inner.bounds;
    let (inner_w, inner_h) = ((max_x - min_x).max(0.0), (max_y - min_y).max(0.0));
    let title_band = groups.get(group).map_or(0.0, |group| {
        if one_line(&group.title).is_empty() {
            0.0
        } else {
            LINE_HEIGHT + 6.0
        }
    });
    let size = (
        inner_w + 2.0 * GROUP_PAD,
        inner_h + 2.0 * GROUP_PAD + title_band,
    );
    let left = -size.0 / 2.0 + GROUP_PAD;
    let top = -size.1 / 2.0 + GROUP_PAD + title_band;
    let offset = |(x, y): (f64, f64)| (left + (x - min_x), top + (y - min_y));
    let members_from_center = members
        .iter()
        .zip(&inner.node_center)
        .map(|(&member, &center)| (member, offset(center)))
        .collect();
    let bends_from_center = local_edge_of
        .into_iter()
        .zip(inner.edge_middle)
        .map(|(edge, middle)| (edge, middle.into_iter().map(offset).collect()))
        .collect();
    Ok(Laid {
        group,
        size,
        members_from_center,
        bends_from_center,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(members: &[usize], depth: usize) -> Group {
        Group {
            title: String::new(),
            members: members.to_vec(),
            depth,
        }
    }

    #[test]
    fn a_named_group_becomes_one_item() {
        let sizes = [(40.0, 20.0); 3];
        let groups = [group(&[1, 2], 0)];
        let edges = [
            (Endpoint::Node(0), Endpoint::Group(0)),
            (Endpoint::Node(1), Endpoint::Node(2)),
        ];
        let collapsed = collapse(
            Direction::TopBottom,
            &sizes,
            &edges,
            &groups,
            false,
            Limits::new(10, 10),
        )
        .unwrap();
        assert_eq!(collapsed.sizes.len(), 2);
        assert_eq!(collapsed.edges, [(0, 1), (1, 1)]);
        assert_eq!(collapsed.blocks.len(), 1);
        let block = &collapsed.blocks[0];
        assert_eq!(block.item, 1);
        assert_eq!(block.laid.members_from_center.len(), 2);
        assert!(collapsed.sizes[1].0 >= sizes[1].0);
    }

    #[test]
    fn a_nested_target_stays_in_the_outer_block() {
        let sizes = [(40.0, 20.0); 3];
        let groups = [group(&[0, 1, 2], 0), group(&[1, 2], 1)];
        let edges = [
            (Endpoint::Node(0), Endpoint::Group(0)),
            (Endpoint::Node(0), Endpoint::Group(1)),
        ];
        let collapsed = collapse(
            Direction::TopBottom,
            &sizes,
            &edges,
            &groups,
            false,
            Limits::new(10, 10),
        )
        .unwrap();
        assert_eq!(collapsed.blocks.len(), 1);
        assert_eq!(collapsed.blocks[0].laid.group, 0);
        assert_eq!(collapsed.sizes.len(), 1);
        assert_eq!(collapsed.edges, [(0, 0), (0, 0)]);
    }

    #[test]
    fn a_group_target_comes_after_the_node_that_names_it() {
        let sizes = [(80.0, 40.0); 3];
        let groups = [group(&[1, 2], 0)];
        let edges = [(Endpoint::Node(0), Endpoint::Group(0))];
        let layout = compute_layout(
            Direction::TopBottom,
            &sizes,
            &edges,
            &groups,
            false,
            Limits::new(10, 10),
        )
        .unwrap();
        let hub = layout.node_center[0];
        let (x0, y0, x1, y1) = layout.group_boxes[0].unwrap();
        for member in [1, 2] {
            let center = layout.node_center[member];
            assert!(center.1 > hub.1, "{:?}", layout.node_center);
            assert!(
                x0 <= center.0 && center.0 <= x1 && y0 <= center.1 && center.1 <= y1,
                "{center:?} is outside {x0}..{x1}, {y0}..{y1}"
            );
        }
    }

    #[test]
    fn an_edge_without_a_group_is_unchanged() {
        let sizes = [(40.0, 20.0); 2];
        let edges = [(Endpoint::Node(0), Endpoint::Node(1))];
        let collapsed = collapse(
            Direction::TopBottom,
            &sizes,
            &edges,
            &[],
            false,
            Limits::new(10, 10),
        )
        .unwrap();
        assert!(collapsed.blocks.is_empty());
        assert_eq!(collapsed.sizes, sizes);
        assert_eq!(collapsed.edges, [(0, 1)]);
    }
}
