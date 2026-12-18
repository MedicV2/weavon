use crate::StrResult;
use crate::diagrams::budget::Budget;
use crate::diagrams::svg::LINE_HEIGHT;
use weavon_ast::SortCold as _;

use super::super::{Direction, Endpoint, Group, Limits, one_line};
use super::{BoxLayout, GROUP_PAD, compute_layout};

struct Laid {
    group: usize,
    size: (f64, f64),
    members_from_center: Vec<(usize, (f64, f64))>,
    bends_from_center: Vec<(usize, Vec<(f64, f64)>)>,
}

pub(super) struct Collapsed {
    pub(super) sizes: Vec<(f64, f64)>,
    pub(super) edges: Vec<(usize, usize)>,
    item_of: Vec<usize>,
    blocks: Vec<Laid>,
}

impl Collapsed {
    pub(super) fn place_members(
        &self,
        items: &[(f64, f64)],
        budget: &Budget,
    ) -> StrResult<Vec<(f64, f64)>> {
        let mut centers = Vec::with_capacity(self.item_of.len());
        for &item in &self.item_of {
            budget.step()?;
            centers.push(items.get(item).copied().unwrap_or((0.0, 0.0)));
        }
        for (index, block) in self.blocks.iter().enumerate() {
            budget.step()?;
            let center = items
                .get(self.sizes.len() - self.blocks.len() + index)
                .copied()
                .unwrap_or((0.0, 0.0));
            for &(member, offset) in &block.members_from_center {
                budget.step()?;
                if let Some(slot) = centers.get_mut(member) {
                    *slot = (center.0 + offset.0, center.1 + offset.1);
                }
            }
        }
        Ok(centers)
    }

    pub(super) fn place_edges(
        &self,
        items: &[(f64, f64)],
        edge_middle: &mut [Vec<(f64, f64)>],
        budget: &Budget,
    ) -> StrResult<()> {
        for (index, block) in self.blocks.iter().enumerate() {
            budget.step()?;
            let center = items
                .get(self.sizes.len() - self.blocks.len() + index)
                .copied()
                .unwrap_or((0.0, 0.0));
            for (edge, offsets) in &block.bends_from_center {
                budget.step()?;
                if let Some(middle) = edge_middle.get_mut(*edge) {
                    middle.clear();
                    for offset in offsets {
                        budget.step()?;
                        middle.push((center.0 + offset.0, center.1 + offset.1));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn outer_groups(&self, groups: &[Group], budget: &Budget) -> StrResult<Vec<Group>> {
        let mut result = Vec::with_capacity(groups.len());
        for group in groups {
            budget.step()?;
            let mut members = Vec::with_capacity(group.members.len());
            for &member in &group.members {
                budget.step()?;
                if let Some(&item) = self.item_of.get(member) {
                    members.push(item);
                }
            }
            members.sort_cold();
            members.dedup();
            if let [item] = members[..]
                && item >= self.sizes.len() - self.blocks.len()
            {
                members.clear();
            }
            result.push(Group {
                title: group.title.clone(),
                members,
                depth: group.depth,
            });
        }
        Ok(result)
    }
}

pub(super) fn collapse(
    direction: Direction,
    sizes: &[(f64, f64)],
    edges: &[(Endpoint, Endpoint)],
    groups: &[Group],
    has_labels: bool,
    limits: Limits,
    budget: &Budget,
) -> StrResult<Collapsed> {
    let mut targeted = vec![false; groups.len()];
    for &(from, to) in edges {
        budget.step()?;
        for end in [from, to] {
            budget.step()?;
            if let Endpoint::Group(group) = end
                && let Some(slot) = targeted.get_mut(group)
            {
                *slot = true;
            }
        }
    }
    let mut targets = Vec::new();
    for (index, named) in targeted.into_iter().enumerate() {
        budget.step()?;
        if named {
            targets.push(index);
        }
    }
    let roots = outermost(&targets, groups, budget)?;
    let mut blocks = Vec::with_capacity(roots.len());
    for &group in &roots {
        budget.step()?;
        blocks.push(layout_members(
            direction, sizes, edges, groups, group, has_labels, limits, budget,
        )?);
    }
    let mut item_of = vec![usize::MAX; sizes.len()];
    for laid in &blocks {
        budget.step()?;
        for &(member, _) in &laid.members_from_center {
            budget.step()?;
            if let Some(slot) = item_of.get_mut(member) {
                *slot = 0;
            }
        }
    }
    let mut outer_sizes: Vec<(f64, f64)> = Vec::new();
    for (node, size) in sizes.iter().enumerate() {
        budget.step()?;
        if item_of[node] == usize::MAX {
            item_of[node] = outer_sizes.len();
            outer_sizes.push(*size);
        }
    }
    let mut group_items = vec![None; groups.len()];
    for laid in &blocks {
        budget.step()?;
        let item = outer_sizes.len();
        outer_sizes.push(laid.size);
        for &(member, _) in &laid.members_from_center {
            budget.step()?;
            if let Some(slot) = item_of.get_mut(member) {
                *slot = item;
            }
        }
        group_items[laid.group] = Some(item);
    }
    for group in targets {
        budget.step()?;
        if group_items[group].is_some() {
            continue;
        }
        for block in &blocks {
            budget.step()?;
            if contains(&groups[block.group], &groups[group], budget)? {
                group_items[group] = group_items[block.group];
                break;
            }
        }
    }
    let map = |end: Endpoint| -> usize {
        match end {
            Endpoint::Node(node) => item_of
                .get(node)
                .copied()
                .filter(|&item| item != usize::MAX)
                .unwrap_or(0),
            Endpoint::Group(group) => group_items
                .get(group)
                .copied()
                .flatten()
                .or_else(|| {
                    groups
                        .get(group)?
                        .members
                        .first()
                        .and_then(|&member| item_of.get(member))
                        .copied()
                })
                .unwrap_or(0),
        }
    };
    let mut outer_edges = Vec::with_capacity(edges.len());
    for &(from, to) in edges {
        budget.step()?;
        outer_edges.push((map(from), map(to)));
    }
    Ok(Collapsed {
        sizes: outer_sizes,
        edges: outer_edges,
        item_of,
        blocks,
    })
}

fn contains(outer: &Group, inner: &Group, budget: &Budget) -> StrResult<bool> {
    'member: for member in &inner.members {
        budget.step()?;
        for candidate in &outer.members {
            budget.step()?;
            if candidate == member {
                continue 'member;
            }
        }
        return Ok(false);
    }
    Ok(true)
}

fn outermost(targets: &[usize], groups: &[Group], budget: &Budget) -> StrResult<Vec<usize>> {
    let mut roots = Vec::new();
    'target: for &group in targets {
        budget.step()?;
        let inner = &groups[group];
        if !inner.members.is_empty() {
            for &other in targets {
                budget.step()?;
                let outer = &groups[other];
                if (inner.members.len() < outer.members.len()
                    || (inner.members.len() == outer.members.len() && other < group))
                    && contains(outer, inner, budget)?
                {
                    continue 'target;
                }
            }
        }
        roots.push(group);
    }
    Ok(roots)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the nested layout takes the arguments of compute_layout and the group"
)]
fn layout_members(
    direction: Direction,
    sizes: &[(f64, f64)],
    edges: &[(Endpoint, Endpoint)],
    groups: &[Group],
    group: usize,
    has_labels: bool,
    limits: Limits,
    budget: &Budget,
) -> StrResult<Laid> {
    let members = groups
        .get(group)
        .map(|group| group.members.as_slice())
        .unwrap_or(&[]);
    let mut local_sizes = Vec::with_capacity(members.len());
    let mut local_of: Vec<Option<usize>> = vec![None; sizes.len()];
    for (local, &member) in members.iter().enumerate() {
        budget.step()?;
        local_sizes.push(sizes.get(member).copied().unwrap_or((0.0, 0.0)));
        if let Some(slot) = local_of.get_mut(member) {
            *slot = Some(local);
        }
    }
    let mut local_groups: Vec<Group> = Vec::new();
    let mut group_of: Vec<Option<usize>> = vec![None; groups.len()];
    'group: for (index, inner) in groups.iter().enumerate() {
        budget.step()?;
        if index == group || inner.members.is_empty() {
            continue;
        }
        let mut mapped = Vec::new();
        for &member in &inner.members {
            budget.step()?;
            let Some(local) = local_of.get(member).copied().flatten() else {
                continue 'group;
            };
            mapped.push(local);
        }
        group_of[index] = Some(local_groups.len());
        local_groups.push(Group {
            title: inner.title.clone(),
            members: mapped,
            depth: inner.depth,
        });
    }
    let mut local_edges: Vec<(Endpoint, Endpoint)> = Vec::new();
    let mut local_edge_of: Vec<usize> = Vec::new();
    for (index, &(from, to)) in edges.iter().enumerate() {
        budget.step()?;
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
        budget,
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
    let mut members_from_center = Vec::with_capacity(members.len());
    for (&member, &center) in members.iter().zip(&inner.node_center) {
        budget.step()?;
        members_from_center.push((member, offset(center)));
    }
    let mut bends_from_center = Vec::with_capacity(local_edge_of.len());
    for (edge, mut middle) in local_edge_of.into_iter().zip(inner.edge_middle) {
        budget.step()?;
        for point in &mut middle {
            budget.step()?;
            *point = offset(*point);
        }
        bends_from_center.push((edge, middle));
    }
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
    fn collapse_stops_while_mapping_ungrouped_nodes() {
        use crate::diagrams::budget::{CHECK_EVERY, ending_at, past};

        let sizes = vec![(40.0, 20.0); CHECK_EVERY];
        let result = collapse(
            Direction::TopBottom,
            &sizes,
            &[],
            &[],
            false,
            Limits::new(CHECK_EVERY, 10),
            &ending_at(past()),
        );
        assert_eq!(
            result.err().map(|error| error.to_string()),
            Some(weavon_core::Error::Timeout.to_string())
        );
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
            &Budget::none(),
        )
        .unwrap();
        assert_eq!(collapsed.sizes.len(), 2);
        assert_eq!(collapsed.edges, [(0, 1), (1, 1)]);
        assert_eq!(collapsed.blocks.len(), 1);
        let block = &collapsed.blocks[0];
        assert_eq!(collapsed.item_of, [0, 1, 1]);
        assert_eq!(block.members_from_center.len(), 2);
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
            &Budget::none(),
        )
        .unwrap();
        assert_eq!(collapsed.blocks.len(), 1);
        assert_eq!(collapsed.blocks[0].group, 0);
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
            &Budget::none(),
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
            &Budget::none(),
        )
        .unwrap();
        assert!(collapsed.blocks.is_empty());
        assert_eq!(collapsed.sizes, sizes);
        assert_eq!(collapsed.edges, [(0, 1)]);
    }
}
