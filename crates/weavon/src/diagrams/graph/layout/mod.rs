//! The layered layout engine that places the nodes, edges and groups of a diagram.

mod block;
mod coordinate;
mod cycle;
mod group;
mod order;
mod rank;
mod route;

use block::collapse;
use coordinate::{assign_coordinates, node_centers};
use cycle::mark_back_edges;
use group::{Nesting, group_boxes, merge, separate_groups};
use order::order_layers;
use rank::{rank_nodes, tighten_ranks};
use weavon_ast::SortCold as _;

use crate::diagrams::svg::{LINE_HEIGHT, label_lines, label_size};

use super::{Direction, Endpoint, Group, Limits, Node, Shape, VIRTUAL_POINTS_PER_EDGE};

/// The space between two ranks.
const RANK_GAP: f64 = 60.0;
/// The space between two nodes in one rank.
const NODE_GAP: f64 = 36.0;
/// The width of a virtual point.
const VIRTUAL_WIDTH: f64 = 12.0;
/// The space between a group border and its members.
const GROUP_PAD: f64 = 14.0;
/// The space between two sibling group borders.
const GROUP_GAP: f64 = 12.0;
/// The number of down and up sweeps of the ordering.
const SWEEPS: usize = 4;

/// One item of a rank: a node or a virtual point of an edge.
#[derive(Debug, Clone, Copy)]
struct Item {
    /// The node, or `None` for a virtual point.
    node: Option<usize>,
    /// The size along the rank and across the rank.
    along: f64,
    across: f64,
    /// The group key that keeps group members together.
    group: Option<usize>,
}

/// A size of a node: width and height.
pub(super) fn node_size(node: &Node) -> (f64, f64) {
    let lines = label_lines(&node.label);
    let (width, height) = label_size(&lines);
    let (width, height) = (width.max(24.0), height.max(LINE_HEIGHT));
    let (width, height) = match node.shape {
        Shape::Box | Shape::Rounded | Shape::Plain | Shape::Asymmetric => {
            (width + 28.0, height + 18.0)
        }
        Shape::Hexagon | Shape::Parallelogram | Shape::Subroutine => (width + 36.0, height + 18.0),
        Shape::Stadium => (width + 40.0, height + 18.0),
        Shape::Database => (width + 28.0, height + 30.0),
        Shape::Diamond => (width * 1.5 + 30.0, height * 1.5 + 28.0),
        Shape::Ellipse => (width * 1.3 + 24.0, height + 24.0),
        Shape::Circle => {
            let side = (width.max(height) + 24.0).max(48.0);
            (side, side)
        }
    };
    (node.width.unwrap_or(width), node.height.unwrap_or(height))
}

/// Output of the shared Sugiyama layered layout engine.
pub(crate) struct BoxLayout {
    /// Center `(x, y)` of each node.
    pub(crate) node_center: Vec<(f64, f64)>,
    /// Intermediate bend points for each edge (in edge direction from -> to).
    pub(crate) edge_middle: Vec<Vec<(f64, f64)>>,
    /// Bounding box `(x0, y0, x1, y1)` of each group, if non-empty.
    pub(crate) group_boxes: Vec<Option<(f64, f64, f64, f64)>>,
    /// Group indices sorted from outer (depth 0) to inner.
    pub(crate) group_order: Vec<usize>,
    /// Overall bounding box `(min_x, min_y, max_x, max_y)` of nodes and groups.
    pub(crate) bounds: (f64, f64, f64, f64),
}

/// Runs the 5-step layered layout over pre-measured node boxes, edges, and
/// groups. Shared by flowcharts, DOT, D2, ER, Class, and State diagrams.
pub(crate) fn compute_layout(
    direction: Direction,
    sizes: &[(f64, f64)],
    edges: &[(Endpoint, Endpoint)],
    groups: &[Group],
    has_labels: bool,
    limits: Limits,
) -> crate::StrResult<BoxLayout> {
    if sizes.is_empty() {
        return Ok(BoxLayout {
            node_center: Vec::new(),
            edge_middle: Vec::new(),
            group_boxes: Vec::new(),
            group_order: Vec::new(),
            bounds: (0.0, 0.0, 0.0, 0.0),
        });
    }
    let collapsed = collapse(direction, sizes, edges, groups, has_labels, limits)?;
    let outer_sizes = &collapsed.sizes;
    let count = outer_sizes.len();
    let edges = &collapsed.edges;
    let reversed = mark_back_edges(count, edges);
    let oriented: Vec<(usize, usize)> = edges
        .iter()
        .zip(&reversed)
        .map(|(&(from, to), &backward)| if backward { (to, from) } else { (from, to) })
        .collect();
    let rank = rank_nodes(count, &oriented);
    let rank = tighten_ranks(count, &oriented, &rank);
    let outer_groups = collapsed.outer_groups(groups);
    let ranks = insert_virtual_points(
        direction,
        outer_sizes,
        &oriented,
        &outer_groups,
        &rank,
        limits,
    )?;
    let place = order_layers(&ranks.layers, &ranks.chains);
    let mut grid = assign_coordinates(direction, has_labels, &ranks.layers, &place, &ranks.chains);
    let mut group_order: Vec<usize> = (0..groups.len()).collect();
    group_order.sort_cold_by_key(|&index| groups.get(index).map_or(0, |g| g.depth));
    let nesting = Nesting::new(&outer_groups, count);
    separate_groups(
        outer_sizes,
        &ranks,
        &outer_groups,
        &group_order,
        &nesting,
        &mut grid,
    );
    let item_centers = node_centers(&grid, &ranks.position);
    let node_center = collapsed.place_members(&item_centers);
    let nesting = Nesting::new(groups, sizes.len());
    let group_boxes = group_boxes(groups, &group_order, &nesting, &node_center, sizes);

    let mut edge_middle = route::edge_middle(&ranks.chains, &reversed, &grid);
    collapsed.place_edges(&item_centers, &mut edge_middle);

    let mut overall: Option<(f64, f64, f64, f64)> = None;
    for (&(x, y), &(w, h)) in node_center.iter().zip(sizes) {
        overall = Some(merge(
            overall,
            (x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0),
        ));
    }
    for gb in group_boxes.iter().flatten() {
        overall = Some(merge(overall, *gb));
    }

    Ok(BoxLayout {
        node_center,
        edge_middle,
        group_boxes,
        group_order,
        bounds: overall.unwrap_or((0.0, 0.0, 0.0, 0.0)),
    })
}

struct Ranks {
    layers: Vec<Vec<Item>>,
    position: Vec<(usize, usize)>,
    chains: Vec<Vec<(usize, usize)>>,
}

fn insert_virtual_points(
    direction: Direction,
    sizes: &[(f64, f64)],
    oriented: &[(usize, usize)],
    groups: &[Group],
    rank: &[usize],
    limits: Limits,
) -> crate::StrResult<Ranks> {
    let count = sizes.len();
    let rank_of = |node: usize| rank.get(node).copied().unwrap_or(0);
    let virtual_points: usize = oriented
        .iter()
        .map(|&(from, to)| rank_of(to).saturating_sub(rank_of(from) + 1))
        .sum();
    let max_virtual = limits.max_edges.saturating_mul(VIRTUAL_POINTS_PER_EDGE);
    if virtual_points > max_virtual {
        return Err(weavon_ast::join_text!(
            "the long edges need more than ",
            max_virtual,
            " bend points (the edge limit)"
        )
        .into());
    }
    let group_of: Vec<Option<usize>> = (0..count)
        .map(|node| {
            groups
                .iter()
                .enumerate()
                .filter(|(_, group)| group.members.contains(&node))
                .max_by_key(|(_, group)| group.depth)
                .map(|(index, _)| index)
        })
        .collect();
    let horizontal = direction.horizontal();
    let rank_count = rank.iter().copied().max().map_or(0, |max| max + 1);
    let mut layers: Vec<Vec<Item>> = vec![Vec::new(); rank_count];
    for (node, ((&(width, height), &rank), &group)) in
        sizes.iter().zip(rank).zip(&group_of).enumerate()
    {
        let (along, across) = if horizontal {
            (height, width)
        } else {
            (width, height)
        };
        if let Some(layer) = layers.get_mut(rank) {
            layer.push(Item {
                node: Some(node),
                along,
                across,
                group,
            });
        }
    }
    let mut chains: Vec<Vec<(usize, usize)>> = Vec::with_capacity(oriented.len());
    let mut position: Vec<(usize, usize)> = vec![(0, 0); count];
    for (layer_index, layer) in layers.iter().enumerate() {
        for (slot, item) in layer.iter().enumerate() {
            if let Some(node) = item.node
                && let Some(pos) = position.get_mut(node)
            {
                *pos = (layer_index, slot);
            }
        }
    }
    for &(from, to) in oriented {
        let mut chain = vec![position.get(from).copied().unwrap_or((0, 0))];
        let shared = match (
            group_of.get(from).copied().flatten(),
            group_of.get(to).copied().flatten(),
        ) {
            (Some(a), Some(b)) if a == b => Some(a),
            _ => None,
        };
        for (layer_index, layer) in layers
            .iter_mut()
            .enumerate()
            .take(rank_of(to))
            .skip(rank_of(from) + 1)
        {
            layer.push(Item {
                node: None,
                along: VIRTUAL_WIDTH,
                across: 0.0,
                group: shared,
            });
            chain.push((layer_index, layer.len() - 1));
        }
        chain.push(position.get(to).copied().unwrap_or((0, 0)));
        chains.push(chain);
    }
    Ok(Ranks {
        layers,
        position,
        chains,
    })
}
