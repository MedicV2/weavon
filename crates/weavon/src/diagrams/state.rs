//! Mermaid state diagrams (`stateDiagram` / `stateDiagram-v2`): parser and SVG layout.
//!
//! Supports start/end pseudo-states (`[*]`), state labels (`state "Desc" as s1`),
//! multi-line state descriptions (`s1 : detail`), transitions with event labels
//! (`A --> B : event`), self-transitions, `direction TB|BT|LR|RL`, nested
//! composite states (`state Composite { ... }`), `<<choice>>`, `<<fork>>` and
//! `<<join>>` pseudo-states, notes beside a state, and concurrent regions (`--`).

mod layout;
use layout::{ScopeLayout, compute_scope_layout, draw_scope};

use std::collections::HashMap;
use std::ops::Range;

use super::budget::Budget;
use super::graph::{
    Direction, Limits, MAX_GROUP_DEPTH, MAX_GROUPS, check_label, draw_edge_label, place_edge_labels,
};
use super::source::strip_comment;
use super::svg::Svg;
use super::theme::Theme;

const MAX_DESCS_PER_STATE: usize = 16;

#[derive(Debug, Clone)]
enum NodeKind {
    Start,
    End,
    Simple {
        label: String,
        descriptions: Vec<String>,
    },
    Composite {
        label: String,
        scope: usize,
    },
    Choice,
    ForkJoin,
}

#[derive(Debug, Clone)]
struct StateEdge {
    from: usize,
    to: usize,
    label: Option<String>,
}

#[derive(Debug, Clone)]
struct StateNote {
    target: usize,
    side: NoteSide,
    text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteSide {
    Left,
    Right,
}

enum NoteBlock {
    Beside { scope: usize, note: StateNote },
    Skipped,
}

#[derive(Debug, Clone)]
struct StateScope {
    direction: Direction,
    nodes: Vec<NodeKind>,
    ids: HashMap<String, usize>,
    edges: Vec<StateEdge>,
    start_node: Option<usize>,
    end_node: Option<usize>,
    notes: Vec<StateNote>,
    region_starts: Vec<usize>,
}

impl StateScope {
    fn new(direction: Direction) -> Self {
        Self {
            direction,
            nodes: Vec::new(),
            ids: HashMap::new(),
            edges: Vec::new(),
            start_node: None,
            end_node: None,
            notes: Vec::new(),
            region_starts: Vec::new(),
        }
    }

    fn regions(&self) -> Vec<Range<usize>> {
        let mut start = 0;
        let ends = self.region_starts.iter().copied().chain([self.nodes.len()]);
        ends.filter_map(|end| {
            let region = start..end;
            start = end;
            (!region.is_empty()).then_some(region)
        })
        .collect()
    }
}

struct StateDiagram {
    title: Option<String>,
    scopes: Vec<StateScope>,
    total_nodes: usize,
    edge_limit_used: usize,
    total_dividers: usize,
    limits: Limits,
}

impl StateDiagram {
    fn new(limits: Limits) -> Self {
        Self {
            title: None,
            scopes: vec![StateScope::new(Direction::TopBottom)],
            total_nodes: 0,
            edge_limit_used: 0,
            total_dividers: 0,
            limits,
        }
    }

    fn alloc_node(&mut self, scope_idx: usize, kind: NodeKind) -> crate::StrResult<usize> {
        if self.total_nodes >= self.limits.max_nodes {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                self.limits.max_nodes,
                " states (the node limit)"
            )
            .into());
        }
        self.total_nodes += 1;
        let Some(scope) = self.scopes.get_mut(scope_idx) else {
            return Ok(0);
        };
        let idx = scope.nodes.len();
        scope.nodes.push(kind);
        Ok(idx)
    }

    fn ensure_state(
        &mut self,
        scope_idx: usize,
        id: &str,
        label: Option<&str>,
    ) -> crate::StrResult<usize> {
        let key = id.trim();
        if key.is_empty() {
            return Err("a state has no name".into());
        }
        if let Some(scope) = self.scopes.get_mut(scope_idx)
            && let Some(&idx) = scope.ids.get(key)
        {
            if let Some(lbl) = label {
                let clean = unquote(lbl);
                if !clean.is_empty()
                    && let Some(node) = scope.nodes.get_mut(idx)
                {
                    match node {
                        NodeKind::Simple { label: cur, .. }
                        | NodeKind::Composite { label: cur, .. } => *cur = clean,
                        NodeKind::Start | NodeKind::End | NodeKind::Choice | NodeKind::ForkJoin => {
                        }
                    }
                }
            }
            return Ok(idx);
        }
        let display = label
            .map(unquote)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| key.to_owned());
        let idx = self.alloc_node(
            scope_idx,
            NodeKind::Simple {
                label: display,
                descriptions: Vec::new(),
            },
        )?;
        if let Some(scope) = self.scopes.get_mut(scope_idx) {
            scope.ids.insert(key.to_owned(), idx);
        }
        Ok(idx)
    }

    /// A composite state keeps its kind, so its child states stay drawn.
    fn ensure_pseudo(
        &mut self,
        scope_idx: usize,
        id: &str,
        kind: NodeKind,
    ) -> crate::StrResult<usize> {
        let key = id.trim();
        if key.is_empty() {
            return Err("a state has no name".into());
        }
        if let Some(scope) = self.scopes.get_mut(scope_idx)
            && let Some(&idx) = scope.ids.get(key)
        {
            if let Some(node) = scope.nodes.get_mut(idx)
                && !matches!(node, NodeKind::Composite { .. })
            {
                *node = kind;
            }
            return Ok(idx);
        }
        let idx = self.alloc_node(scope_idx, kind)?;
        if let Some(scope) = self.scopes.get_mut(scope_idx) {
            scope.ids.insert(key.to_owned(), idx);
        }
        Ok(idx)
    }

    fn ensure_start(&mut self, scope_idx: usize) -> crate::StrResult<usize> {
        if let Some(idx) = self.scopes.get(scope_idx).and_then(|s| s.start_node) {
            return Ok(idx);
        }
        let idx = self.alloc_node(scope_idx, NodeKind::Start)?;
        if let Some(scope) = self.scopes.get_mut(scope_idx) {
            scope.start_node = Some(idx);
        }
        Ok(idx)
    }

    fn ensure_end(&mut self, scope_idx: usize) -> crate::StrResult<usize> {
        if let Some(idx) = self.scopes.get(scope_idx).and_then(|s| s.end_node) {
            return Ok(idx);
        }
        let idx = self.alloc_node(scope_idx, NodeKind::End)?;
        if let Some(scope) = self.scopes.get_mut(scope_idx) {
            scope.end_node = Some(idx);
        }
        Ok(idx)
    }

    fn ensure_composite(
        &mut self,
        parent_scope: usize,
        id: &str,
        label: Option<&str>,
    ) -> crate::StrResult<usize> {
        if self.scopes.len() > MAX_GROUPS {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                MAX_GROUPS,
                " composite states (the group limit)"
            )
            .into());
        }
        let key = id.trim();
        if key.is_empty() {
            return Err("a composite state has no name".into());
        }
        if let Some(&existing) = self.scopes.get(parent_scope).and_then(|s| s.ids.get(key)) {
            if let Some(NodeKind::Composite { scope, label: cur }) = self
                .scopes
                .get_mut(parent_scope)
                .and_then(|s| s.nodes.get_mut(existing))
            {
                if let Some(lbl) = label {
                    let clean = unquote(lbl);
                    if !clean.is_empty() {
                        *cur = clean;
                    }
                }
                return Ok(*scope);
            }
            // Upgrade an existing simple state to composite.
            let new_scope_idx = self.scopes.len();
            let dir = self
                .scopes
                .get(parent_scope)
                .map_or(Direction::default(), |s| s.direction);
            self.scopes.push(StateScope::new(dir));
            let prev_label = match self
                .scopes
                .get(parent_scope)
                .and_then(|s| s.nodes.get(existing))
            {
                Some(NodeKind::Simple { label: cur, .. }) => cur.clone(),
                _ => key.to_owned(),
            };
            let display = label
                .map(unquote)
                .filter(|s| !s.is_empty())
                .unwrap_or(prev_label);
            if let Some(slot) = self
                .scopes
                .get_mut(parent_scope)
                .and_then(|s| s.nodes.get_mut(existing))
            {
                *slot = NodeKind::Composite {
                    label: display,
                    scope: new_scope_idx,
                };
            }
            return Ok(new_scope_idx);
        }
        let new_scope_idx = self.scopes.len();
        let dir = self
            .scopes
            .get(parent_scope)
            .map_or(Direction::default(), |s| s.direction);
        self.scopes.push(StateScope::new(dir));
        let display = label
            .map(unquote)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| key.to_owned());
        let node_idx = self.alloc_node(
            parent_scope,
            NodeKind::Composite {
                label: display,
                scope: new_scope_idx,
            },
        )?;
        if let Some(scope) = self.scopes.get_mut(parent_scope) {
            scope.ids.insert(key.to_owned(), node_idx);
        }
        Ok(new_scope_idx)
    }

    fn charge_edge_limit(&mut self) -> crate::StrResult<()> {
        if self.edge_limit_used >= self.limits.max_edges {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                self.limits.max_edges,
                " transitions and notes (the edge limit)"
            )
            .into());
        }
        self.edge_limit_used += 1;
        Ok(())
    }

    fn push_edge(&mut self, scope_idx: usize, edge: StateEdge) -> crate::StrResult<()> {
        self.charge_edge_limit()?;
        if let Some(scope) = self.scopes.get_mut(scope_idx) {
            scope.edges.push(edge);
        }
        Ok(())
    }

    fn push_note(&mut self, scope_idx: usize, note: StateNote) -> crate::StrResult<()> {
        check_label(&note.text)?;
        self.charge_edge_limit()?;
        if let Some(scope) = self.scopes.get_mut(scope_idx) {
            scope.notes.push(note);
        }
        Ok(())
    }

    fn divide(&mut self, scope_idx: usize) -> crate::StrResult<()> {
        let Some(scope) = self.scopes.get_mut(scope_idx) else {
            return Ok(());
        };
        let at = scope.nodes.len();
        if at == scope.region_starts.last().copied().unwrap_or(0) {
            return Ok(());
        }
        if self.total_dividers >= MAX_GROUPS {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                MAX_GROUPS,
                " concurrent region dividers (the group limit)"
            )
            .into());
        }
        self.total_dividers += 1;
        scope.region_starts.push(at);
        // Each region has its own `[*]` start and end states.
        scope.start_node = None;
        scope.end_node = None;
        Ok(())
    }

    /// Reads `"Description" as s1` or `s1 <<choice>>` after `state`.
    fn declare_state(&mut self, scope_idx: usize, rest: &str) -> crate::StrResult<()> {
        let (head, stereotype) = match rest.split_once("<<") {
            Some((head, tail)) => (
                head.trim(),
                tail.split_once(">>").map(|(name, _)| name.trim()),
            ),
            None => (rest.trim(), None),
        };
        let (id, label) = parse_state_header(head);
        let kind = match stereotype {
            Some("choice") => NodeKind::Choice,
            Some("fork" | "join") => NodeKind::ForkJoin,
            Some("end") => NodeKind::End,
            _ => {
                self.ensure_state(scope_idx, id, label)?;
                return Ok(());
            }
        };
        self.ensure_pseudo(scope_idx, id, kind)?;
        Ok(())
    }

    /// Reads the text after `note`, and returns the block that a note
    /// without `:` text opens.
    fn read_note(&mut self, scope_idx: usize, rest: &str) -> crate::StrResult<Option<NoteBlock>> {
        let (place, text) = match rest.split_once(':') {
            Some((place, text)) => (place.trim(), Some(text.trim())),
            None => (rest, None),
        };
        let Some((side, name)) = parse_note_place(place) else {
            return Ok(text.is_none().then_some(NoteBlock::Skipped));
        };
        let target = self.ensure_state(scope_idx, name, None)?;
        let note = StateNote {
            target,
            side,
            text: text.unwrap_or("").to_owned(),
        };
        if text.is_some() {
            self.push_note(scope_idx, note)?;
            return Ok(None);
        }
        Ok(Some(NoteBlock::Beside {
            scope: scope_idx,
            note,
        }))
    }
}

/// Parses a Mermaid `stateDiagram` / `stateDiagram-v2` and renders it to SVG.
pub(crate) fn render_state(
    body: &[(usize, &str)],
    limits: Limits,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let diagram = parse_state_body(body, limits, budget)?;

    // Validate all labels against label limits.
    for scope in &diagram.scopes {
        for node in &scope.nodes {
            match node {
                NodeKind::Simple {
                    label,
                    descriptions,
                } => {
                    check_label(label)?;
                    for d in descriptions {
                        check_label(d)?;
                    }
                }
                NodeKind::Composite { label, .. } => check_label(label)?,
                NodeKind::Start | NodeKind::End | NodeKind::Choice | NodeKind::ForkJoin => {}
            }
        }
        for edge in &scope.edges {
            if let Some(label) = &edge.label {
                check_label(label)?;
            }
        }
    }

    let mut scope_layouts: Vec<Option<ScopeLayout>> =
        (0..diagram.scopes.len()).map(|_| None).collect();
    // Compute bottom-up: higher scope indices are always children of lower indices.
    for scope_idx in (0..diagram.scopes.len()).rev() {
        let computed = compute_scope_layout(&diagram, scope_idx, &scope_layouts, budget)?;
        if let Some(slot) = scope_layouts.get_mut(scope_idx) {
            *slot = Some(computed);
        }
    }

    let mut svg = Svg::new(ids, *theme);
    let mut edge_labels = Vec::new();
    let mut node_boxes = Vec::new();
    draw_scope(
        &diagram,
        0,
        &scope_layouts,
        (0.0, 0.0),
        &mut svg,
        &mut edge_labels,
        &mut node_boxes,
        budget,
    )?;
    let placed = place_edge_labels(edge_labels, &node_boxes, budget);
    budget.check()?;
    for ((x, y), label) in placed {
        draw_edge_label(&mut svg, x, y, &label);
    }
    svg.finish_titled("State diagram", diagram.title.as_deref())
}

fn parse_state_body(
    body: &[(usize, &str)],
    limits: Limits,
    budget: &Budget,
) -> crate::StrResult<StateDiagram> {
    let mut diagram = StateDiagram::new(limits);
    let mut stack: Vec<usize> = vec![0];
    let mut note_block: Option<NoteBlock> = None;

    for &(line_number, raw_line) in body {
        budget.step()?;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let fail = |msg: crate::StrErr| msg.at_line(line_number);

        if let Some(block) = note_block.as_mut() {
            if is_end_note(line) {
                if let Some(NoteBlock::Beside { scope, note }) = note_block.take() {
                    diagram.push_note(scope, note).map_err(fail)?;
                }
            } else if let NoteBlock::Beside { note, .. } = block {
                if !note.text.is_empty() {
                    note.text.push(' ');
                }
                note.text.push_str(line);
            }
            continue;
        }

        if line == "}" {
            if stack.len() <= 1 {
                return Err(fail("unexpected '}'".into()));
            }
            stack.pop();
            continue;
        }
        let current_scope = *stack.last().unwrap_or(&0);
        if line == "--" {
            // A divider goes across a composite box, and the root has no box.
            if stack.len() > 1 {
                diagram.divide(current_scope).map_err(fail)?;
            }
            continue;
        }
        let first_word = line.split_whitespace().next().unwrap_or_default();

        match first_word {
            "direction" => {
                let token = line
                    .split_whitespace()
                    .nth(1)
                    .ok_or_else(|| fail("missing direction after 'direction'".into()))?;
                let dir = Direction::parse(token).ok_or_else(|| {
                    fail(weavon_ast::join_text!("unknown direction '", token, "'").into())
                })?;
                if let Some(scope) = diagram.scopes.get_mut(current_scope) {
                    scope.direction = dir;
                }
                continue;
            }
            "title" => {
                let title = line.strip_prefix("title").unwrap_or("").trim();
                if !title.is_empty() {
                    check_label(title).map_err(fail)?;
                    diagram.title = Some(title.to_owned());
                }
                continue;
            }
            "accTitle" | "accDescr" | "classDef" | "class" | "style" => continue,
            word if word.eq_ignore_ascii_case("note") => {
                let rest = line.get(word.len()..).unwrap_or("").trim();
                note_block = diagram.read_note(current_scope, rest).map_err(fail)?;
                continue;
            }
            "state" => {
                let rest = line.strip_prefix("state").unwrap_or("").trim();
                if let Some(before_brace) = rest.strip_suffix('{') {
                    if stack.len() >= MAX_GROUP_DEPTH {
                        return Err(fail(
                            weavon_ast::join_text!(
                                "composite states are nested more than ",
                                MAX_GROUP_DEPTH,
                                " deep (the group limit)"
                            )
                            .into(),
                        ));
                    }
                    let (id, label) = parse_state_header(before_brace.trim());
                    let child_scope = diagram
                        .ensure_composite(current_scope, id, label)
                        .map_err(fail)?;
                    stack.push(child_scope);
                    continue;
                }
                diagram.declare_state(current_scope, rest).map_err(fail)?;
                continue;
            }
            _ => {}
        }

        // Transition: `A --> B : label` or `A -> B`
        if let Some((from_raw, to_raw, label)) = split_transition(line) {
            let from = if from_raw == "[*]" {
                diagram.ensure_start(current_scope).map_err(fail)?
            } else {
                diagram
                    .ensure_state(current_scope, from_raw, None)
                    .map_err(fail)?
            };
            let to = if to_raw == "[*]" {
                diagram.ensure_end(current_scope).map_err(fail)?
            } else {
                diagram
                    .ensure_state(current_scope, to_raw, None)
                    .map_err(fail)?
            };
            diagram
                .push_edge(current_scope, StateEdge { from, to, label })
                .map_err(fail)?;
            continue;
        }

        // State description: `s1 : Some detail`
        if let Some((lhs, rhs)) = line.split_once(':') {
            let id = lhs.trim();
            let desc = rhs.trim();
            if !id.is_empty() && !id.contains(char::is_whitespace) {
                let idx = diagram
                    .ensure_state(current_scope, id, None)
                    .map_err(fail)?;
                if !desc.is_empty() {
                    match diagram
                        .scopes
                        .get_mut(current_scope)
                        .and_then(|s| s.nodes.get_mut(idx))
                    {
                        Some(NodeKind::Simple { descriptions, .. }) => {
                            if descriptions.len() >= MAX_DESCS_PER_STATE {
                                return Err(fail(
                                    weavon_ast::join_text!(
                                        "state '",
                                        id,
                                        "' has more than ",
                                        MAX_DESCS_PER_STATE,
                                        " descriptions"
                                    )
                                    .into(),
                                ));
                            }
                            descriptions.push(desc.to_owned());
                        }
                        // A composite has no description row, so its text
                        // joins the header label.
                        Some(NodeKind::Composite { label, .. }) => {
                            label.push_str(": ");
                            label.push_str(desc);
                        }
                        _ => {}
                    }
                }
                continue;
            }
        }

        // Bare state name.
        if !line.contains(char::is_whitespace) {
            diagram
                .ensure_state(current_scope, line, None)
                .map_err(fail)?;
            continue;
        }

        let shown = super::prefix(line, 28);
        return Err(fail(
            weavon_ast::join_text!("cannot read state statement '", shown, "'").into(),
        ));
    }

    if note_block.is_some() {
        return Err("a note block has no closing 'end note'".into());
    }
    if stack.len() > 1 {
        return Err("a composite state has no closing '}'".into());
    }
    if diagram.total_nodes == 0 {
        return Err("the state diagram has no states".into());
    }
    Ok(diagram)
}

fn parse_note_place(place: &str) -> Option<(NoteSide, &str)> {
    let lower = place.to_ascii_lowercase();
    if lower.starts_with("right of ") {
        Some((NoteSide::Right, place.get(9..)?.trim()))
    } else if lower.starts_with("left of ") {
        Some((NoteSide::Left, place.get(8..)?.trim()))
    } else {
        None
    }
}

fn is_end_note(line: &str) -> bool {
    let mut words = line.split_whitespace();
    words.next().is_some_and(|w| w.eq_ignore_ascii_case("end"))
        && words.next().is_some_and(|w| w.eq_ignore_ascii_case("note"))
        && words.next().is_none()
}

fn unquote(text: &str) -> String {
    let trimmed = text.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .unwrap_or(trimmed)
        .to_owned()
}

/// Parses `"Long label" as s1` or `s1`.
fn parse_state_header(head: &str) -> (&str, Option<&str>) {
    if let Some((desc, id)) = head.rsplit_once(" as ") {
        return (id.trim(), Some(desc.trim()));
    }
    (head.trim(), None)
}

fn split_transition(line: &str) -> Option<(&str, &str, Option<String>)> {
    let (expr, label) = match line.split_once(':') {
        Some((e, l)) => (
            e.trim(),
            Some(l.trim().to_owned()).filter(|s| !s.is_empty()),
        ),
        None => (line.trim(), None),
    };
    let (from, to) = expr.split_once("-->").or_else(|| expr.split_once("->"))?;
    let from = from.trim();
    let to = to.trim();
    if from.is_empty() || to.is_empty() {
        return None;
    }
    Some((from, to, label))
}
