//! The parser of a basic subset of D2.
//!
//! It reads `direction`, node labels (`a: Label`), shapes (`a.shape:
//! circle` and `shape: circle` in a block), sizes (`a.width: 120`),
//! connections with labels and chains (`a -> b -> c: label`, `<-`, `<->`,
//! `--`), containers (`c: Title { ... }`) and dotted paths (`c.a -> c.b`).
//! Style and icon keys have no effect on the layout, so the parser skips
//! them.

use std::collections::HashMap;
use weavon_ast::SortCold as _;

use super::budget::Budget;
use super::graph::{Direction, Edge, Endpoint, Graph, Limits, Shape};
use super::svg::{Marker, Stroke};

/// The largest nesting depth of blocks.
const MAX_DEPTH: usize = 32;

/// The connection operators, the longest first: text, head, tail.
const ARROWS: &[(&str, bool, bool)] = &[
    ("<->", true, true),
    ("->", true, false),
    ("<-", false, true),
    ("--", false, false),
];

/// One open block: its path and whether it is a container.
struct Block {
    path: String,
    /// `true` when the block is the property block of a connection.
    edge: bool,
}

/// The properties of a node that are set before the node is made.
#[derive(Debug, Clone, Default)]
struct Pending {
    label: Option<String>,
    shape: Option<Shape>,
    width: Option<f64>,
    height: Option<f64>,
}

struct Parser {
    graph: Graph,
    /// The groups by container path.
    groups: HashMap<String, usize>,
    /// Labels of containers that a statement set.
    labels: HashMap<String, String>,
    /// Shapes, labels and sizes of nodes that are not made yet: a block
    /// owner becomes a node only when it has no children.
    pending: Vec<(String, Pending)>,
}

pub(crate) fn parse_d2(source: &str, limits: Limits, budget: &Budget) -> crate::StrResult<Graph> {
    let mut parser = Parser {
        graph: Graph::new(limits),
        groups: HashMap::new(),
        labels: HashMap::new(),
        pending: Vec::new(),
    };
    let mut stack: Vec<Block> = Vec::new();
    // The owner paths of the blocks with children.
    let mut containers: Vec<String> = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        budget.step()?;
        let line_number = index + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        let fail = |message: crate::StrErr| message.at_line(line_number);
        if line == "}" {
            let block = stack.pop().ok_or_else(|| fail("a '}' has no '{'".into()))?;
            if !block.edge && !containers.contains(&block.path) {
                parser.make_pending(&block.path)?;
            }
            continue;
        }
        if stack.last().is_some_and(|block| block.edge) {
            // The properties of a connection have no effect.
            if line.ends_with('{') {
                stack.push(Block {
                    path: String::new(),
                    edge: true,
                });
            }
            continue;
        }
        let prefix = stack
            .last()
            .map(|block| block.path.clone())
            .unwrap_or_default();
        let (statement, opens) = match line.strip_suffix('{') {
            Some(rest) => (rest.trim(), true),
            None => (line, false),
        };
        if opens && stack.len() >= MAX_DEPTH {
            return Err(fail("the blocks are nested too deeply".into()));
        }
        let (keys, value) = split_value(statement);
        if let Some(arrows) = find_arrows(keys) {
            parser
                .connection(&prefix, keys, &arrows, value)
                .map_err(fail)?;
            if !prefix.is_empty() && !containers.contains(&prefix) {
                containers.push(prefix.clone());
            }
            if opens {
                stack.push(Block {
                    path: String::new(),
                    edge: true,
                });
            }
            continue;
        }
        let key = unquote(keys.trim());
        if key == "direction" {
            let direction = match value.map(unquote).as_deref() {
                Some("right") => Direction::LeftRight,
                Some("left") => Direction::RightLeft,
                Some("up") => Direction::BottomTop,
                _ => Direction::TopBottom,
            };
            // D2 sets the direction of each container. The engine has one
            // direction for the whole drawing, so a direction inside a
            // container is read and dropped, and it never becomes a node.
            if prefix.is_empty() {
                parser.graph.direction = direction;
            }
            continue;
        }
        if key == "shape" && !prefix.is_empty() {
            parser.set_shape(&prefix, value.map(unquote).unwrap_or_default().as_str());
            continue;
        }
        if key == "label" && !prefix.is_empty() {
            parser.set_label(&prefix, value.map(unquote).unwrap_or_default());
            continue;
        }
        if key == "width" || key == "height" {
            if !prefix.is_empty() {
                let size = parse_size(value.map(unquote).unwrap_or_default().as_str());
                if key == "width" {
                    parser.set_size(&prefix, size, None);
                } else {
                    parser.set_size(&prefix, None, size);
                }
            }
            if opens {
                stack.push(Block {
                    path: String::new(),
                    edge: true,
                });
            }
            continue;
        }
        if is_property(&key) {
            if opens {
                stack.push(Block {
                    path: String::new(),
                    edge: true,
                });
            }
            continue;
        }
        if key.split('.').any(|segment| segment == "style") {
            if opens {
                stack.push(Block {
                    path: String::new(),
                    edge: true,
                });
            }
            continue;
        }
        let path = join(&prefix, &key);
        if let Some(last) = path.rsplit('.').next()
            && is_property(last)
            && let Some(owner) = path.rsplit_once('.').map(|(owner, _)| owner.to_owned())
        {
            weavon_ast::match_name! { last,
                "shape" => {
                    parser.set_shape(&owner, value.map(unquote).unwrap_or_default().as_str())
                },
                "label" => parser.set_label(&owner, value.map(unquote).unwrap_or_default()),
                "width" => parser.set_size(
                    &owner,
                    parse_size(value.map(unquote).unwrap_or_default().as_str()),
                    None,
                ),
                "height" => parser.set_size(
                    &owner,
                    None,
                    parse_size(value.map(unquote).unwrap_or_default().as_str()),
                ),
                _ => {}
            }
            continue;
        }
        if !prefix.is_empty() && !containers.contains(&prefix) {
            containers.push(prefix.clone());
        }
        if let Some(label) = value.filter(|text| !text.is_empty()) {
            parser.set_label(&path, unquote(label));
        }
        if opens {
            stack.push(Block { path, edge: false });
        } else {
            parser.make_pending(&path)?;
        }
    }
    if !stack.is_empty() {
        return Err("a '{' has no closing '}'".into());
    }
    // Containers become groups; their members are the nodes under the path.
    // A dotted path (`cloud.a`) also names a container.
    containers.extend(parser.groups.keys().cloned());
    containers.sort_cold();
    containers.dedup();
    for path in &containers {
        parser.container(path)?;
    }
    let paths: Vec<String> = parser.groups.keys().cloned().collect();
    for path in paths {
        let title = parser
            .labels
            .get(&path)
            .cloned()
            .unwrap_or_else(|| last_segment(&path).to_owned());
        if let Some(&group) = parser.groups.get(&path)
            && let Some(group) = parser.graph.groups.get_mut(group)
        {
            group.title = title;
        }
    }
    Ok(parser.graph)
}

impl Parser {
    /// Returns the pending properties of a path, adding an empty entry.
    fn pending(&mut self, path: &str) -> &mut Pending {
        let index = match self.pending.iter().position(|(key, _)| key == path) {
            Some(index) => index,
            None => {
                self.pending.push((path.to_owned(), Pending::default()));
                self.pending.len() - 1
            }
        };
        &mut self.pending[index].1
    }

    fn set_label(&mut self, path: &str, label: String) {
        self.labels.insert(path.to_owned(), label.clone());
        match self.graph.find(path) {
            Some(node) => {
                if let Some(node) = self.graph.nodes.get_mut(node) {
                    node.label = label;
                }
            }
            None => self.pending(path).label = Some(label),
        }
    }

    fn set_shape(&mut self, path: &str, name: &str) {
        let shape = shape(name);
        match self.graph.find(path) {
            Some(node) => {
                if let Some(node) = self.graph.nodes.get_mut(node) {
                    node.shape = shape;
                }
            }
            None => self.pending(path).shape = Some(shape),
        }
    }

    /// Sets the size of a node. A dimension that is not given is kept.
    fn set_size(&mut self, path: &str, width: Option<f64>, height: Option<f64>) {
        match self.graph.find(path) {
            Some(node) => {
                if let Some(node) = self.graph.nodes.get_mut(node) {
                    if width.is_some() {
                        node.width = width;
                    }
                    if height.is_some() {
                        node.height = height;
                    }
                }
            }
            None => {
                let pending = self.pending(path);
                if width.is_some() {
                    pending.width = width;
                }
                if height.is_some() {
                    pending.height = height;
                }
            }
        }
    }

    /// Makes the node for a path, with its pending label, shape and size.
    fn make_pending(&mut self, path: &str) -> crate::StrResult<usize> {
        let is_new = self.graph.find(path).is_none();
        let node = self.graph.node(path)?;
        if is_new {
            let pending = self
                .pending
                .iter()
                .position(|(k, _)| k == path)
                .map(|idx| self.pending.swap_remove(idx).1)
                .unwrap_or_default();
            if let Some(target) = self.graph.nodes.get_mut(node) {
                target.label = pending
                    .label
                    .or_else(|| self.labels.get(path).cloned())
                    .unwrap_or_else(|| last_segment(path).to_owned());
                if let Some(shape) = pending.shape {
                    target.shape = shape;
                }
                target.width = pending.width;
                target.height = pending.height;
            }
        }
        Ok(node)
    }

    fn container(&mut self, path: &str) -> crate::StrResult<()> {
        let depth = path.matches('.').count();
        let group = match self.groups.get(path) {
            Some(&group) => group,
            None => {
                let group = self.graph.group(None, String::new(), depth)?;
                self.groups.insert(path.to_owned(), group);
                group
            }
        };
        let prefix = weavon_ast::join_text!(path, ".");
        let members: Vec<usize> = (0..self.graph.nodes.len())
            .filter(|&node| {
                self.node_path(node)
                    .is_some_and(|node_path| node_path.starts_with(&prefix))
            })
            .collect();
        for node in members {
            self.graph.add_member(group, node);
        }
        Ok(())
    }

    fn node_path(&self, node: usize) -> Option<String> {
        self.graph.id_of(node).map(str::to_owned)
    }

    fn connection(
        &mut self,
        prefix: &str,
        keys: &str,
        arrows: &[(usize, usize, bool, bool)],
        value: Option<&str>,
    ) -> crate::StrResult<()> {
        let mut ends = Vec::new();
        let mut start = 0;
        for &(at, len, _, _) in arrows {
            ends.push(keys.get(start..at).unwrap_or(""));
            start = at + len;
        }
        ends.push(keys.get(start..).unwrap_or(""));
        let mut nodes = Vec::with_capacity(ends.len());
        for end in ends {
            let key = unquote(end.trim());
            if key.is_empty() {
                return Err("a connection has an empty end".into());
            }
            let path = join(prefix, &key);
            let node = self.make_pending(&path)?;
            nodes.push(node);
            // A dotted path names a node inside containers.
            let mut parent = path.as_str();
            while let Some((owner, _)) = parent.rsplit_once('.') {
                if !owner.is_empty() && !self.groups.contains_key(owner) {
                    let depth = owner.matches('.').count();
                    let group = self.graph.group(None, String::new(), depth)?;
                    self.groups.insert(owner.to_owned(), group);
                }
                parent = owner;
            }
        }
        let label = value.map(unquote).filter(|text| !text.is_empty());
        for (pair, &(_, _, head, tail)) in nodes.windows(2).zip(arrows) {
            let &[from, to] = pair else { continue };
            self.graph.edge(Edge {
                from: Endpoint::Node(from),
                to: Endpoint::Node(to),
                label: label.clone(),
                stroke: Stroke::Solid,
                head: head.then_some(Marker::Arrow),
                tail: tail.then_some(Marker::Arrow),
            })?;
        }
        Ok(())
    }
}

/// Returns the positions of the connection operators outside quotes:
/// (byte index, length, head, tail).
fn find_arrows(keys: &str) -> Option<Vec<(usize, usize, bool, bool)>> {
    let mut found = Vec::new();
    let mut quoted = false;
    let mut at = 0;
    while let Some(rest) = keys.get(at..)
        && let Some(c) = rest.chars().next()
    {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted
            && let Some(&(text, head, tail)) =
                ARROWS.iter().find(|(text, _, _)| rest.starts_with(text))
        {
            found.push((at, text.len(), head, tail));
            at += text.len();
            continue;
        }
        // A step of one character keeps `at` on a character boundary.
        at += c.len_utf8();
    }
    (!found.is_empty()).then_some(found)
}

/// Splits `keys: value` at the first `:` outside quotes.
fn split_value(statement: &str) -> (&str, Option<&str>) {
    let mut quoted = false;
    for (index, c) in statement.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                return (
                    statement.get(..index).unwrap_or(""),
                    Some(statement.get(index + 1..).unwrap_or("").trim()),
                );
            }
            _ => {}
        }
    }
    (statement, None)
}

fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (index, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return line.get(..index).unwrap_or(""),
            _ => {}
        }
    }
    line
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    text.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .or_else(|| {
            text.strip_prefix('\'')
                .and_then(|inner| inner.strip_suffix('\''))
        })
        .unwrap_or(text)
        .to_owned()
}

/// Reads a size in pixels. A percentage, a non-positive number and a unit
/// other than `px` are not sizes that the layered layout can use, so they
/// are ignored.
fn parse_size(text: &str) -> Option<f64> {
    let text = text.trim();
    let number = text.strip_suffix("px").unwrap_or(text).trim();
    let value: f64 = number.parse().ok()?;
    (value.is_finite() && value > 0.0).then_some(value.max(1.0))
}

fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        weavon_ast::join_text!(prefix, ".", key)
    }
}

fn last_segment(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}

/// Keys that set properties, not children.
fn is_property(key: &str) -> bool {
    weavon_ast::is_name!(
        key,
        "shape"
            | "label"
            | "style"
            | "near"
            | "icon"
            | "tooltip"
            | "link"
            | "width"
            | "height"
            | "class"
            | "classes"
            | "vars"
            | "constraint"
            | "source-arrowhead"
            | "target-arrowhead"
    ) || key.starts_with("style.")
}

fn shape(name: &str) -> Shape {
    weavon_ast::match_name! { name,
        "circle" => Shape::Circle,
        "oval" => Shape::Ellipse,
        "diamond" => Shape::Diamond,
        "cylinder" | "stored_data" => Shape::Database,
        "text" => Shape::Plain,
        _ => Shape::Box,
    }
}
