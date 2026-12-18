//! The graph model and the layered layout that Mermaid flowcharts,
//! Graphviz DOT and D2 share.
//!
//! The layout has five steps:
//!
//! 1. A depth-first search in node order marks the back edges, so a cycle
//!    cannot cause an endless loop. The ranking reverses each back edge.
//! 2. Each node gets the length of the longest path to it as its rank.
//! 3. An edge that spans more than one rank gets one virtual point on each
//!    rank between its ends.
//! 4. Sweeps down and up order each rank by the barycenter (the mean
//!    position) of the neighbours. Members of one group stay together.
//! 5. The ranks become rows (`TB`, `BT`) or columns (`LR`, `RL`), and each
//!    edge becomes a straight line or a polyline through its virtual points.

mod layout;
pub(crate) use layout::{BoxLayout, compute_layout};

use std::collections::HashMap;

use super::budget::Budget;
use super::style::{Property, Style, StyleMap};
use super::svg::{
    Anchor, LINE_HEIGHT, Marker, Paint, Stroke, Svg, TextPaint, label_lines, label_size,
};
use super::theme::Theme;
use layout::node_size;

/// The direction of the ranks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Direction {
    /// Top to bottom.
    #[default]
    TopBottom,
    /// Bottom to top.
    BottomTop,
    /// Left to right.
    LeftRight,
    /// Right to left.
    RightLeft,
}

impl Direction {
    /// Reads `TD`, `TB`, `BT`, `LR` or `RL` (any case).
    pub(crate) fn parse(text: &str) -> Option<Direction> {
        Some(
            weavon_ast::match_name! { text.to_ascii_uppercase().as_str(),
                "TD" | "TB" => Direction::TopBottom,
                "BT" => Direction::BottomTop,
                "LR" => Direction::LeftRight,
                "RL" => Direction::RightLeft,
                _ => return None,
            },
        )
    }

    fn horizontal(self) -> bool {
        matches!(self, Direction::LeftRight | Direction::RightLeft)
    }
}

/// The outline of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Shape {
    #[default]
    Box,
    Rounded,
    Stadium,
    Diamond,
    Circle,
    Ellipse,
    Database,
    /// A hexagon.
    Hexagon,
    /// A parallelogram.
    Parallelogram,
    /// A box with two inner vertical lines.
    Subroutine,
    /// A flag with a point on its leading side.
    Asymmetric,
    /// Text with no outline.
    Plain,
}

#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) label: String,
    pub(crate) shape: Shape,
    /// The size along x in pixels, when the source sets it.
    pub(crate) width: Option<f64>,
    /// The size along y in pixels, when the source sets it.
    pub(crate) height: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Node(usize),
    Group(usize),
}

impl Endpoint {
    pub(crate) fn node(self) -> Option<usize> {
        match self {
            Endpoint::Node(index) => Some(index),
            Endpoint::Group(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Edge {
    pub(crate) from: Endpoint,
    pub(crate) to: Endpoint,
    pub(crate) label: Option<String>,
    pub(crate) stroke: Stroke,
    /// A marker at the target.
    pub(crate) head: Option<Marker>,
    /// A marker at the source.
    pub(crate) tail: Option<Marker>,
}

#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub(crate) title: String,
    pub(crate) members: Vec<usize>,
    /// The nesting depth: 0 for a group at the top level.
    pub(crate) depth: usize,
}

/// The largest number of groups (or sequence frames) of one diagram.
pub(crate) const MAX_GROUPS: usize = 64;
/// The largest nesting depth of groups (or sequence frames).
pub(crate) const MAX_GROUP_DEPTH: usize = 16;
/// The largest number of characters of one label.
const MAX_LABEL_CHARS: usize = 512;
/// The largest number of lines of one label.
const MAX_LABEL_LINES: usize = 16;
/// The largest number of virtual points for each permitted edge.
const VIRTUAL_POINTS_PER_EDGE: usize = 16;

/// The size limits of one diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The largest number of nodes (or participants).
    pub(crate) max_nodes: usize,
    /// The largest number of edges (or sequence events).
    pub(crate) max_edges: usize,
}

impl Limits {
    pub(crate) fn new(max_nodes: usize, max_edges: usize) -> Limits {
        Limits {
            max_nodes,
            max_edges,
        }
    }
}

/// Returns an error for a label with more than 512 characters or more
/// than 16 lines.
pub(crate) fn check_label(label: &str) -> crate::StrResult<()> {
    if label.chars().count() > MAX_LABEL_CHARS {
        return Err(weavon_ast::join_text!(
            "a label has more than ",
            MAX_LABEL_CHARS,
            " characters (the label limit)"
        )
        .into());
    }
    if label_lines(label).len() > MAX_LABEL_LINES {
        return Err(weavon_ast::join_text!(
            "a label has more than ",
            MAX_LABEL_LINES,
            " lines (the label limit)"
        )
        .into());
    }
    Ok(())
}

/// Returns a group or frame title on one line: each run of white space,
/// also a new line, becomes one space.
pub(crate) fn one_line(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A graph with limits on its size.
#[derive(Debug, Clone)]
pub(crate) struct Graph {
    pub(crate) direction: Direction,
    pub(crate) nodes: Vec<Node>,
    ids: HashMap<String, usize>,
    group_ids: HashMap<String, usize>,
    pub(crate) edges: Vec<Edge>,
    pub(crate) groups: Vec<Group>,
    limits: Limits,
    /// The default shape of a new node.
    pub(crate) default_shape: Shape,
    pub(crate) accessible_name: Option<String>,
    pub(crate) styles: StyleMap,
}

impl Graph {
    pub(crate) fn new(limits: Limits) -> Graph {
        Graph {
            direction: Direction::default(),
            nodes: Vec::new(),
            ids: HashMap::new(),
            group_ids: HashMap::new(),
            edges: Vec::new(),
            groups: Vec::new(),
            limits,
            default_shape: Shape::Box,
            accessible_name: None,
            styles: StyleMap::default(),
        }
    }

    /// Returns the node with the identifier, and makes it when it is new.
    /// A new node gets the identifier as its label.
    pub(crate) fn node(&mut self, id: &str) -> crate::StrResult<usize> {
        if let Some(&index) = self.ids.get(id) {
            return Ok(index);
        }
        if self.nodes.len() >= self.limits.max_nodes {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                self.limits.max_nodes,
                " nodes (the node limit)"
            )
            .into());
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            label: id.to_owned(),
            shape: self.default_shape,
            width: None,
            height: None,
        });
        self.ids.insert(id.to_owned(), index);
        Ok(index)
    }

    /// Returns the identifier of a node.
    pub(crate) fn id_of(&self, node: usize) -> Option<&str> {
        self.ids
            .iter()
            .find(|(_, index)| **index == node)
            .map(|(id, _)| id.as_str())
    }

    /// Returns the node with the identifier, if it exists.
    pub(crate) fn find(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// Adds an edge.
    pub(crate) fn edge(&mut self, edge: Edge) -> crate::StrResult<()> {
        if self.edges.len() >= self.limits.max_edges {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                self.limits.max_edges,
                " edges (the edge limit)"
            )
            .into());
        }
        self.edges.push(edge);
        Ok(())
    }

    /// Adds a group and returns its index. A diagram has at most 64
    /// groups, nested at most 16 deep.
    pub(crate) fn group(
        &mut self,
        id: Option<&str>,
        title: String,
        depth: usize,
    ) -> crate::StrResult<usize> {
        if self.groups.len() >= MAX_GROUPS {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                MAX_GROUPS,
                " groups (the group limit)"
            )
            .into());
        }
        if depth >= MAX_GROUP_DEPTH {
            return Err(weavon_ast::join_text!(
                "the groups are nested more than ",
                MAX_GROUP_DEPTH,
                " deep (the group limit)"
            )
            .into());
        }
        self.groups.push(Group {
            title,
            members: Vec::new(),
            depth,
        });
        let index = self.groups.len() - 1;
        if let Some(id) = id {
            self.group_ids.insert(id.to_owned(), index);
        }
        Ok(index)
    }

    pub(crate) fn group_named(&self, id: &str) -> Option<usize> {
        self.group_ids.get(id).copied()
    }

    /// Adds a node to each open group. When a group that is not open already
    /// holds the node, the node joins no new group, so the groups of a node
    /// nest.
    pub(crate) fn place_in_groups(&mut self, groups: &[usize], node: usize) {
        if self
            .groups
            .iter()
            .enumerate()
            .any(|(index, group)| group.members.contains(&node) && !groups.contains(&index))
        {
            return;
        }
        for &group in groups {
            self.add_member(group, node);
        }
    }

    /// Adds a node to a group, once.
    pub(crate) fn add_member(&mut self, group: usize, node: usize) {
        if let Some(group) = self.groups.get_mut(group)
            && !group.members.contains(&node)
        {
            group.members.push(node);
        }
    }
}

/// Lays out the graph and returns the SVG text. `ids` starts the marker
/// identifiers.
///
/// A label over the label limit, more than 16 virtual points for each
/// permitted edge and a drawing over the size limit of [`Svg::finish`]
/// give an error.
pub(crate) fn render(
    graph: &Graph,
    title: &str,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    for label in graph
        .nodes
        .iter()
        .map(|node| node.label.as_str())
        .chain(graph.edges.iter().filter_map(|edge| edge.label.as_deref()))
        .chain(graph.groups.iter().map(|group| group.title.as_str()))
        .chain(graph.accessible_name.as_deref())
    {
        budget.step()?;
        check_label(label)?;
    }
    let sizes: Vec<(f64, f64)> = graph.nodes.iter().map(node_size).collect();
    let edge_pairs: Vec<(Endpoint, Endpoint)> =
        graph.edges.iter().map(|e| (e.from, e.to)).collect();
    let has_labels = graph.edges.iter().any(|edge| edge.label.is_some());
    let layout = compute_layout(
        graph.direction,
        &sizes,
        &edge_pairs,
        &graph.groups,
        has_labels,
        graph.limits,
        budget,
    )?;

    let mut svg = Svg::new(ids, *theme);
    for &index in &layout.group_order {
        if let Some((x0, y0, x1, y1)) = layout.group_boxes.get(index).copied().flatten() {
            svg.rect_styled(
                x0,
                y0,
                x1 - x0,
                y1 - y0,
                6.0,
                theme.group_fill,
                theme.group_stroke,
                true,
            );
            if let Some(group) = graph.groups.get(index) {
                let title = one_line(&group.title);
                if !title.is_empty() {
                    svg.text(
                        x0 + 8.0,
                        y0 + 4.0 + LINE_HEIGHT / 2.0,
                        &[title],
                        Anchor::Start,
                        true,
                    );
                }
            }
        }
    }
    // Edges.
    let mut labels = Vec::new();
    for (index, (edge, middle)) in graph.edges.iter().zip(&layout.edge_middle).enumerate() {
        budget.step()?;
        let Some(from) = end_geometry(edge.from, graph, &layout, &sizes) else {
            continue;
        };
        let Some(to) = end_geometry(edge.to, graph, &layout, &sizes) else {
            continue;
        };
        let mut points: Vec<(f64, f64)> = if edge.from == edge.to {
            self_loop_points(from.center, from.size)
        } else {
            let first_toward = middle.first().copied().unwrap_or(to.center);
            let last_from = middle.last().copied().unwrap_or(from.center);
            let start = boundary(from.shape, from.size, from.center, first_toward);
            let end = boundary(to.shape, to.size, to.center, last_from);
            let mut points = vec![start];
            points.extend_from_slice(middle);
            points.push(end);
            points
        };
        points.dedup_by(|a, b| (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05);
        let head = edge.head;
        let tail = edge.tail;
        let style = graph.styles.edge(index);
        let paint = Paint {
            stroke: style.get(Property::Stroke),
            stroke_width: style.get(Property::StrokeWidth),
            dasharray: style.get(Property::Dasharray),
            opacity: style.get(Property::Opacity),
        };
        svg.polyline_painted(&points, paint, edge.stroke, tail, head);
        if let Some(label) = &edge.label {
            labels.push((points, label.clone()));
        }
    }
    // Nodes.
    let node_styles = graph.styles.resolve(&graph.ids, graph.nodes.len());
    for (((node, &(x, y)), &(width, height)), style) in graph
        .nodes
        .iter()
        .zip(&layout.node_center)
        .zip(&sizes)
        .zip(&node_styles)
    {
        budget.step()?;
        draw_node(&mut svg, node, style, x, y, width, height);
    }
    // Edge labels go last, so a line does not cross them.
    let boxes = node_boxes(&layout.node_center, &sizes);
    let placed = place_edge_labels(labels, &boxes, budget);
    budget.check()?;
    for ((x, y), label) in placed {
        draw_edge_label(&mut svg, x, y, &label);
    }
    match &graph.accessible_name {
        Some(name) => svg.finish(&one_line(name)),
        None => svg.finish(title),
    }
}

/// Returns a 4-point self-loop polyline on the right side of a node box.
pub(crate) fn self_loop_points(center: (f64, f64), (width, height): (f64, f64)) -> Vec<(f64, f64)> {
    let (x, y) = center;
    let right = x + width / 2.0;
    let top = y - height / 4.0;
    let bottom = y + height / 4.0;
    vec![
        (right, top),
        (right + 24.0, top),
        (right + 24.0, bottom),
        (right, bottom),
    ]
}

/// Draws an edge label centered at `(x, y)` inside a rounded white pill.
pub(crate) fn draw_edge_label(svg: &mut Svg, x: f64, y: f64, label: &str) {
    let theme = svg.theme();
    let lines = label_lines(label);
    let (width, height) = label_size(&lines);
    svg.rect(
        x - width / 2.0 - 6.0,
        y - height / 2.0 - 2.0,
        width + 12.0,
        height + 4.0,
        (height + 4.0) / 2.0,
        theme.background,
        false,
    );
    svg.text(x, y, &lines, Anchor::Middle, false);
}

/// Returns the point where the line from `center` toward `toward` leaves
/// a rectangular box of `(width, height)`.
pub(crate) fn rect_boundary(
    (width, height): (f64, f64),
    center: (f64, f64),
    toward: (f64, f64),
) -> (f64, f64) {
    let (dx, dy) = (toward.0 - center.0, toward.1 - center.1);
    if dx.abs() < 1e-9 && dy.abs() < 1e-9 {
        return center;
    }
    let (half_w, half_h) = (width / 2.0, height / 2.0);
    let sx = if dx.abs() < 1e-9 {
        f64::INFINITY
    } else {
        half_w / dx.abs()
    };
    let sy = if dy.abs() < 1e-9 {
        f64::INFINITY
    } else {
        half_h / dy.abs()
    };
    let scale = sx.min(sy);
    (center.0 + dx * scale, center.1 + dy * scale)
}

struct EndGeometry {
    center: (f64, f64),
    size: (f64, f64),
    shape: Shape,
}

fn end_geometry(
    end: Endpoint,
    graph: &Graph,
    layout: &BoxLayout,
    sizes: &[(f64, f64)],
) -> Option<EndGeometry> {
    match end {
        Endpoint::Node(index) => Some(EndGeometry {
            center: *layout.node_center.get(index)?,
            size: *sizes.get(index)?,
            shape: graph.nodes.get(index)?.shape,
        }),
        Endpoint::Group(group) => {
            let (x0, y0, x1, y1) = layout.group_boxes.get(group).copied().flatten()?;
            Some(EndGeometry {
                center: ((x0 + x1) / 2.0, (y0 + y1) / 2.0),
                size: (x1 - x0, y1 - y0),
                shape: Shape::Box,
            })
        }
    }
}

/// Returns the point where the line from `center` toward `toward` leaves
/// the outline of a node shape.
fn boundary(
    shape: Shape,
    (width, height): (f64, f64),
    center: (f64, f64),
    toward: (f64, f64),
) -> (f64, f64) {
    let (dx, dy) = (toward.0 - center.0, toward.1 - center.1);
    if dx.abs() < 1e-9 && dy.abs() < 1e-9 {
        return center;
    }
    let (half_w, half_h) = (width / 2.0, height / 2.0);
    let scale = match shape {
        Shape::Diamond => 1.0 / (dx.abs() / half_w + dy.abs() / half_h),
        Shape::Circle | Shape::Ellipse => {
            1.0 / ((dx / half_w).powi(2) + (dy / half_h).powi(2)).sqrt()
        }
        _ => {
            let sx = if dx.abs() < 1e-9 {
                f64::INFINITY
            } else {
                half_w / dx.abs()
            };
            let sy = if dy.abs() < 1e-9 {
                f64::INFINITY
            } else {
                half_h / dy.abs()
            };
            sx.min(sy)
        }
    };
    (center.0 + dx * scale, center.1 + dy * scale)
}

/// A label of an edge and the points of that edge.
pub(crate) type EdgeLabel = (Vec<(f64, f64)>, String);

/// The fractions of an edge that a label tries, nearest to the middle first.
const LABEL_FRACTIONS: [f64; 7] = [0.5, 0.38, 0.62, 0.26, 0.74, 0.16, 0.84];
/// The number of steps across an edge that a label tries.
const LABEL_ACROSS_STEPS: i32 = 4;

/// Places each edge label near the middle of its edge so that no two label
/// boxes overlap and no label box covers a box in `obstacles` (the nodes).
///
/// A label first slides along its edge, then moves across it, so it stays as
/// close to the middle of the edge as the other boxes allow. Labels are
/// placed in order, so the result is deterministic.
pub(crate) fn place_edge_labels(
    labels: Vec<EdgeLabel>,
    obstacles: &[(f64, f64, f64, f64)],
    budget: &Budget,
) -> Vec<((f64, f64), String)> {
    let mut taken: Vec<(f64, f64, f64, f64)> = Vec::new();
    let mut placed = Vec::with_capacity(labels.len());
    for (points, label) in labels {
        if budget.spent() {
            break;
        }
        let lines = label_lines(&label);
        let (width, height) = label_size(&lines);
        let size = (width + 12.0, height + 4.0);
        let anchor = free_anchor(&points, size, &taken, obstacles, budget);
        taken.push((
            anchor.0 - size.0 / 2.0,
            anchor.1 - size.1 / 2.0,
            anchor.0 + size.0 / 2.0,
            anchor.1 + size.1 / 2.0,
        ));
        placed.push((anchor, label));
    }
    placed
}

/// Whether two boxes overlap.
fn boxes_overlap(a: &(f64, f64, f64, f64), b: &(f64, f64, f64, f64)) -> bool {
    a.2.min(b.2) > a.0.max(b.0) && a.3.min(b.3) > a.1.max(b.1)
}

/// The boxes `(x0, y0, x1, y1)` of the nodes at `centers` with `sizes`.
pub(crate) fn node_boxes(
    centers: &[(f64, f64)],
    sizes: &[(f64, f64)],
) -> Vec<(f64, f64, f64, f64)> {
    centers
        .iter()
        .zip(sizes)
        .map(|(&(x, y), &(width, height))| {
            (
                x - width / 2.0,
                y - height / 2.0,
                x + width / 2.0,
                y + height / 2.0,
            )
        })
        .collect()
}

/// Returns a place for the center of a label box of `size` near the edge
/// `points` that overlaps no box in `taken` and no box in `obstacles`.
fn free_anchor(
    points: &[(f64, f64)],
    size: (f64, f64),
    taken: &[(f64, f64, f64, f64)],
    obstacles: &[(f64, f64, f64, f64)],
    budget: &Budget,
) -> (f64, f64) {
    let path = EdgePath::new(points);
    let free = |anchor: (f64, f64)| {
        let candidate = (
            anchor.0 - size.0 / 2.0,
            anchor.1 - size.1 / 2.0,
            anchor.0 + size.0 / 2.0,
            anchor.1 + size.1 / 2.0,
        );
        !taken.iter().any(|other| boxes_overlap(&candidate, other))
            && !obstacles
                .iter()
                .any(|other| boxes_overlap(&candidate, other))
    };
    let margin = ((size.1 + 8.0) / path.total).min(0.25);
    for ring in 0..=LABEL_ACROSS_STEPS {
        if budget.spent() {
            break;
        }
        for &fraction in &LABEL_FRACTIONS {
            let (point, direction) = path.at(fraction.clamp(margin, 1.0 - margin));
            let normal = (-direction.1, direction.0);
            let step = size.0 * normal.0.abs() + size.1 * normal.1.abs() + 8.0;
            let sides = [ring, -ring];
            let sides = if ring == 0 { &sides[..1] } else { &sides[..] };
            for &side in sides {
                let anchor = (
                    point.0 + normal.0 * step * f64::from(side),
                    point.1 + normal.1 * step * f64::from(side),
                );
                if free(anchor) {
                    return anchor;
                }
            }
        }
    }
    // Stack the label below every box, so it overlaps none.
    let bottom = taken
        .iter()
        .chain(obstacles)
        .map(|other| other.3)
        .fold(f64::NEG_INFINITY, f64::max);
    let ((x, _), _) = EdgePath::new(points).at(0.5);
    let y = if bottom.is_finite() {
        bottom + size.1 / 2.0 + 8.0
    } else {
        0.0
    };
    (x, y)
}

/// A polyline with the length of each segment, to find a place on it.
struct EdgePath<'a> {
    points: &'a [(f64, f64)],
    lengths: Vec<f64>,
    total: f64,
}

impl<'a> EdgePath<'a> {
    fn new(points: &'a [(f64, f64)]) -> EdgePath<'a> {
        let lengths: Vec<f64> = points
            .windows(2)
            .map(|pair| ((pair[1].0 - pair[0].0).powi(2) + (pair[1].1 - pair[0].1).powi(2)).sqrt())
            .collect();
        let total = lengths.iter().sum();
        EdgePath {
            points,
            lengths,
            total,
        }
    }

    /// Returns the point at `fraction` of the length and the unit direction
    /// of the segment there.
    fn at(&self, fraction: f64) -> ((f64, f64), (f64, f64)) {
        let first = self.points.first().copied().unwrap_or((0.0, 0.0));
        if self.total <= 0.0 {
            return (first, (0.0, 0.0));
        }
        let mut left = self.total * fraction.clamp(0.0, 1.0);
        for (pair, &length) in self.points.windows(2).zip(&self.lengths) {
            if left <= length && length > 0.0 {
                let t = left / length;
                let direction = (
                    (pair[1].0 - pair[0].0) / length,
                    (pair[1].1 - pair[0].1) / length,
                );
                return (
                    (
                        pair[0].0 + (pair[1].0 - pair[0].0) * t,
                        pair[0].1 + (pair[1].1 - pair[0].1) * t,
                    ),
                    direction,
                );
            }
            left -= length;
        }
        (self.points.last().copied().unwrap_or(first), (0.0, 0.0))
    }
}

fn draw_node(svg: &mut Svg, node: &Node, style: &Style, x: f64, y: f64, width: f64, height: f64) {
    let theme = svg.theme();
    let fill = style.get(Property::Fill).unwrap_or(theme.node_fill);
    let paint = Paint {
        stroke: style.get(Property::Stroke),
        stroke_width: style.get(Property::StrokeWidth),
        dasharray: style.get(Property::Dasharray),
        opacity: style.get(Property::Opacity),
    };
    let (left, top) = (x - width / 2.0, y - height / 2.0);
    match node.shape {
        Shape::Box => svg.rect_painted(left, top, width, height, 0.0, fill, paint, false),
        Shape::Rounded => svg.rect_painted(left, top, width, height, 8.0, fill, paint, false),
        Shape::Stadium => {
            svg.rect_painted(left, top, width, height, height / 2.0, fill, paint, false);
        }
        Shape::Plain => {}
        Shape::Diamond => svg.polygon_painted(
            &[(x, top), (left + width, y), (x, top + height), (left, y)],
            fill,
            paint,
        ),
        Shape::Circle | Shape::Ellipse => {
            svg.ellipse_painted(x, y, width / 2.0, height / 2.0, fill, paint);
        }
        Shape::Hexagon => {
            let slant = 12.0;
            svg.polygon_painted(
                &[
                    (left + slant, top),
                    (left + width - slant, top),
                    (left + width, y),
                    (left + width - slant, top + height),
                    (left + slant, top + height),
                    (left, y),
                ],
                fill,
                paint,
            );
        }
        Shape::Parallelogram => {
            let slant = 12.0;
            svg.polygon_painted(
                &[
                    (left + slant, top),
                    (left + width, top),
                    (left + width - slant, top + height),
                    (left, top + height),
                ],
                fill,
                paint,
            );
        }
        Shape::Subroutine => {
            svg.rect_painted(left, top, width, height, 0.0, fill, paint, false);
            svg.line((left + 6.0, top), (left + 6.0, top + height), false);
            svg.line(
                (left + width - 6.0, top),
                (left + width - 6.0, top + height),
                false,
            );
        }
        Shape::Asymmetric => {
            let notch = 10.0;
            svg.polygon_painted(
                &[
                    (left + notch, top),
                    (left + width, top),
                    (left + width, top + height),
                    (left + notch, top + height),
                    (left, y),
                ],
                fill,
                paint,
            );
        }
        Shape::Database => {
            let ry = 6.0;
            let right = left + width;
            let bottom = top + height;
            let mut data = String::with_capacity(96);
            let mut push_pt = |cmd: &str, px: f64, py: f64| {
                data.push_str(cmd);
                super::svg::push_num(&mut data, px);
                data.push(' ');
                super::svg::push_num(&mut data, py);
            };
            let t1 = top + ry;
            let b1 = bottom - ry;
            let rx = width / 2.0;
            push_pt("M", left, t1);
            push_pt(" A", rx, ry);
            push_pt(" 0 0 1 ", right, t1);
            push_pt(" L", right, b1);
            push_pt(" A", rx, ry);
            push_pt(" 0 0 1 ", left, b1);
            push_pt(" Z M", left, t1);
            push_pt(" A", rx, ry);
            push_pt(" 0 0 0 ", right, t1);
            svg.raw_path(&data, fill, paint, (left, top, width, height));
        }
    }
    let lines = label_lines(&node.label);
    let offset = if node.shape == Shape::Database {
        4.0
    } else {
        0.0
    };
    let bold = match style.get(Property::FontWeight) {
        Some("bold") => true,
        Some(weight) => weight.parse::<u32>().is_ok_and(|weight| weight >= 600),
        None => false,
    };
    let text = TextPaint {
        fill: style.get(Property::Color),
        font_size: style
            .get(Property::FontSize)
            .and_then(|size| size.parse().ok()),
        bold,
        italic: style.get(Property::FontStyle) == Some("italic"),
        opacity: style.get(Property::Opacity),
    };
    svg.text_painted(x, y + offset, &lines, Anchor::Middle, text);
}
