//! Mermaid class diagrams (`classDiagram` / `classDiagram-v2`): parser and SVG layout.
//!
//! Supports class blocks with field and method compartments, visibility symbols
//! (`+`, `-`, `#`, `~`), annotations (`<<interface>>`, `<<abstract>>`, etc.),
//! generic names (`List~T~`), `namespace` groupings, `note "text"` and
//! `note for CLASS "text"` notes, and UML relationships: inheritance (`<|--`),
//! realization (`<|..`), composition (`*--`), aggregation (`o--`),
//! association (`-->`), dependency (`..>`), and labels.

use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;

use super::budget::Budget;
use super::graph::{
    Direction, Endpoint, Group, Limits, MAX_GROUPS, check_label, compute_layout, draw_edge_label,
    node_boxes, one_line, place_edge_labels, rect_boundary, self_loop_points,
};
use super::source::strip_comment;
use super::svg::{
    Anchor, FONT_SIZE, LINE_HEIGHT, Marker, Stroke, Svg, label_lines, label_size, text_width,
};
use super::theme::Theme;

/// Maximum fields or methods allowed on a single class box.
const MAX_MEMBERS_PER_CLASS: usize = 64;

const MEMBER_FONT: f64 = 12.5;
const ANN_FONT: f64 = 11.5;
const ROW_H: f64 = 20.0;
const PAD_X: f64 = 14.0;
const PAD_Y: f64 = 8.0;
const NOTE_PAD: f64 = 10.0;

#[derive(Debug, Clone)]
struct ClassBox {
    label: String,
    annotation: Option<String>,
    fields: Vec<String>,
    methods: Vec<String>,
}

#[derive(Debug, Clone)]
struct ClassNote {
    text: String,
    class: Option<usize>,
}

#[derive(Debug, Clone)]
struct ClassEdge {
    from: usize,
    to: usize,
    stroke: Stroke,
    start_marker: Option<Marker>,
    end_marker: Option<Marker>,
    label: Option<String>,
}

struct ClassDiagram {
    direction: Direction,
    classes: Vec<ClassBox>,
    ids: HashMap<String, usize>,
    edges: Vec<ClassEdge>,
    notes: Vec<ClassNote>,
    groups: Vec<Group>,
    limits: Limits,
}

impl ClassDiagram {
    fn new(limits: Limits) -> Self {
        Self {
            direction: Direction::TopBottom,
            classes: Vec::new(),
            ids: HashMap::new(),
            edges: Vec::new(),
            notes: Vec::new(),
            groups: Vec::new(),
            limits,
        }
    }

    fn class_idx(&mut self, raw_id: &str, display: Option<&str>) -> crate::StrResult<usize> {
        let key = normalize_class_id(raw_id);
        if key.is_empty() {
            return Err("a class has no name".into());
        }
        if let Some(&idx) = self.ids.get(&key) {
            if let Some(label) = display {
                let clean = unquote(label);
                if !clean.is_empty()
                    && let Some(cls) = self.classes.get_mut(idx)
                {
                    cls.label = clean;
                }
            }
            return Ok(idx);
        }
        self.check_node_limit()?;
        let label = display
            .map(unquote)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format_generics(&key));
        let idx = self.classes.len();
        self.classes.push(ClassBox {
            label,
            annotation: None,
            fields: Vec::new(),
            methods: Vec::new(),
        });
        self.ids.insert(key, idx);
        Ok(idx)
    }

    fn add_member(&mut self, idx: usize, raw: &str) -> crate::StrResult<()> {
        let text = raw.trim();
        if text.is_empty() {
            return Ok(());
        }
        let Some(cls) = self.classes.get_mut(idx) else {
            return Ok(());
        };
        if let Some(ann) = parse_annotation(text) {
            cls.annotation = Some(ann.to_owned());
            return Ok(());
        }
        let total = cls.fields.len() + cls.methods.len();
        if total >= MAX_MEMBERS_PER_CLASS {
            return Err(format!(
                "class '{}' has more than {MAX_MEMBERS_PER_CLASS} members (the member limit)",
                cls.label
            )
            .into());
        }
        let formatted = format_generics(text);
        if formatted.contains('(') {
            cls.methods.push(formatted);
        } else {
            cls.fields.push(formatted);
        }
        Ok(())
    }

    fn add_to_ns(&mut self, ns: Option<usize>, idx: usize) {
        if let Some(ns) = ns
            && let Some(g) = self.groups.get_mut(ns)
            && !g.members.contains(&idx)
        {
            g.members.push(idx);
        }
    }

    fn add_note(&mut self, line: &str) -> crate::StrResult<()> {
        let rest = line.strip_prefix("note").unwrap_or("");
        let (target, text) = rest.split_once('"').ok_or("a note has no quoted text")?;
        let text = text.strip_suffix('"').ok_or("a note has no closing '\"'")?;
        let target = target.trim();
        let class = if target.is_empty() {
            None
        } else {
            let name = target
                .strip_prefix("for")
                .filter(|name| name.starts_with(char::is_whitespace))
                .ok_or("a note needs 'note \"text\"' or 'note for CLASS \"text\"'")?;
            Some(self.class_idx(name.trim(), None)?)
        };
        self.check_node_limit()?;
        self.notes.push(ClassNote {
            text: text.to_owned(),
            class,
        });
        Ok(())
    }

    fn check_node_limit(&self) -> crate::StrResult<()> {
        if self.classes.len() + self.notes.len() >= self.limits.max_nodes {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                self.limits.max_nodes,
                " classes and notes (the node limit)"
            )
            .into());
        }
        Ok(())
    }
}

/// Parses a Mermaid `classDiagram` and renders it to SVG.
pub(crate) fn render_class(
    body: &[(usize, &str)],
    limits: Limits,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let mut diagram = ClassDiagram::new(limits);
    let mut open_class: Option<usize> = None;
    let mut open_namespace: Option<usize> = None;

    for &(line_number, raw_line) in body {
        budget.step()?;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let fail = |msg: crate::StrErr| msg.at_line(line_number);

        if let Some(cls_idx) = open_class {
            if line == "}" {
                open_class = None;
                continue;
            }
            if let Some(before) = line.strip_suffix('}') {
                let inner = before.trim();
                if !inner.is_empty() {
                    diagram.add_member(cls_idx, inner).map_err(fail)?;
                }
                open_class = None;
                continue;
            }
            diagram.add_member(cls_idx, line).map_err(fail)?;
            continue;
        }

        if line == "}" {
            if open_namespace.take().is_some() {
                continue;
            }
            return Err(fail("unexpected '}'".into()));
        }

        let first_word = line.split_whitespace().next().unwrap_or_default();
        weavon_ast::match_name! { first_word,
            "direction" => {
                let token = line
                    .split_whitespace()
                    .nth(1)
                    .ok_or_else(|| fail("missing direction after 'direction'".into()))?;
                diagram.direction = Direction::parse(token)
                    .ok_or_else(|| fail(weavon_ast::join_text!("unknown direction '", token, "'").into()))?;
                continue;
            },
            "title" | "accTitle" | "accDescr" | "classDef" | "cssClass" | "style" | "link"
            | "click" | "callback" => continue,
            "note" => {
                diagram.add_note(line).map_err(fail)?;
                continue;
            },
            "namespace" => {
                if open_namespace.is_some() {
                    return Err(fail("a namespace block has no closing '}'".into()));
                }
                if diagram.groups.len() >= MAX_GROUPS {
                    return Err(fail(
                        format!(
                            "the diagram has more than {MAX_GROUPS} namespaces (the group limit)"
                        )
                        .into(),
                    ));
                }
                let rest = line.strip_prefix("namespace").unwrap_or("").trim();
                let name = rest.trim_end_matches('{').trim();
                diagram.groups.push(Group {
                    title: unquote(name),
                    members: Vec::new(),
                    depth: 0,
                });
                if line.ends_with('{') {
                    open_namespace = Some(diagram.groups.len() - 1);
                }
                continue;
            },
            "class" => {
                let rest = line.strip_prefix("class").unwrap_or("").trim();
                let (head, tail_opt) = match rest.split_once('{') {
                    Some((h, t)) => (h.trim(), Some(t.trim())),
                    None => (rest, None),
                };
                let (id, alias) = split_class_alias(head);
                let idx = diagram.class_idx(id, alias).map_err(fail)?;
                diagram.add_to_ns(open_namespace, idx);
                if let Some(tail) = tail_opt {
                    if let Some(inner) = tail.strip_suffix('}') {
                        let inner = inner.trim();
                        if !inner.is_empty() {
                            diagram.add_member(idx, inner).map_err(fail)?;
                        }
                    } else {
                        if !tail.is_empty() {
                            diagram.add_member(idx, tail).map_err(fail)?;
                        }
                        open_class = Some(idx);
                    }
                }
                continue;
            },
            _ => {}
        }

        // Standalone annotation: `<<interface>> Serializable`
        if let Some(rest) = line.strip_prefix("<<")
            && let Some((ann, after)) = rest.split_once(">>")
        {
            let target = after.trim();
            if !target.is_empty() {
                let idx = diagram.class_idx(target, None).map_err(fail)?;
                if let Some(cls) = diagram.classes.get_mut(idx) {
                    cls.annotation = Some(ann.trim().to_owned());
                }
                diagram.add_to_ns(open_namespace, idx);
                continue;
            }
        }

        // Relationship: `Animal <|-- Dog : extends`
        if let Some(edge) = parse_relationship(&mut diagram, line, open_namespace).map_err(fail)? {
            if diagram.edges.len() >= limits.max_edges {
                return Err(weavon_ast::join_text!(
                    "the diagram has more than ",
                    limits.max_edges,
                    " relationships (the edge limit)"
                )
                .into());
            }
            diagram.edges.push(edge);
            continue;
        }

        // Inline member: `Animal : +String name`
        if let Some((lhs, rhs)) = line.split_once(':') {
            let lhs = lhs.trim();
            if !lhs.is_empty() && !lhs.contains(char::is_whitespace) {
                let idx = diagram.class_idx(lhs, None).map_err(fail)?;
                diagram.add_to_ns(open_namespace, idx);
                diagram.add_member(idx, rhs).map_err(fail)?;
                continue;
            }
        }

        let shown = super::prefix(line, 28);
        return Err(fail(
            weavon_ast::join_text!("cannot read class statement '", shown, "'").into(),
        ));
    }

    if open_class.is_some() {
        return Err("a class block has no closing '}'".into());
    }
    if open_namespace.is_some() {
        return Err("a namespace block has no closing '}'".into());
    }
    if diagram.classes.is_empty() {
        return Err("the class diagram has no classes".into());
    }

    for cls in &diagram.classes {
        check_label(&cls.label)?;
        if let Some(ann) = &cls.annotation {
            check_label(ann)?;
        }
        for m in cls.fields.iter().chain(&cls.methods) {
            check_label(m)?;
        }
    }
    for edge in &diagram.edges {
        if let Some(label) = &edge.label {
            check_label(label)?;
        }
    }
    for note in &diagram.notes {
        check_label(&note.text)?;
    }

    layout_and_draw(&diagram, ids, theme, budget)
}

fn unquote(text: &str) -> String {
    let trimmed = text.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| trimmed.strip_prefix('`').and_then(|s| s.strip_suffix('`')))
        .unwrap_or(trimmed)
        .to_owned()
}

fn normalize_class_id(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('`');
    if let Some((base, _)) = trimmed.split_once(":::") {
        base.trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn split_class_alias(head: &str) -> (&str, Option<&str>) {
    if let Some((before, after)) = head.split_once('[')
        && let Some((inner, _)) = after.rsplit_once(']')
    {
        return (before.trim(), Some(inner.trim()));
    }
    (head.trim(), None)
}

fn parse_annotation(text: &str) -> Option<&str> {
    let inner = text.strip_prefix("<<")?.strip_suffix(">>")?;
    let trimmed = inner.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Converts Mermaid generic syntax `List~T~` to `List<T>`.
fn format_generics(text: &str) -> String {
    if !text.contains('~') {
        return text.to_owned();
    }
    // Preserve leading visibility `~` (package-private).
    let (prefix, rest) = if let Some(after) = text.strip_prefix('~') {
        ("~", after)
    } else {
        ("", text)
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(prefix);
    let mut open = false;
    for ch in rest.chars() {
        if ch == '~' {
            out.push(if open { '>' } else { '<' });
            open = !open;
        } else {
            out.push(ch);
        }
    }
    out
}

type RelOp = ([u8; 4], u8, Stroke, Option<Marker>, Option<Marker>);

/// Class relationship operators, longest first:
/// `(token_bytes, token_len, stroke, start_marker, end_marker)`.
const REL_OPS: &[RelOp] = &[
    (
        *b"<|--",
        4,
        Stroke::Solid,
        Some(Marker::HollowTriangle),
        None,
    ),
    (
        *b"--|>",
        4,
        Stroke::Solid,
        None,
        Some(Marker::HollowTriangle),
    ),
    (
        *b"<|..",
        4,
        Stroke::Dashed,
        Some(Marker::HollowTriangle),
        None,
    ),
    (
        *b"..|>",
        4,
        Stroke::Dashed,
        None,
        Some(Marker::HollowTriangle),
    ),
    (
        *b"<-->",
        4,
        Stroke::Solid,
        Some(Marker::Open),
        Some(Marker::Open),
    ),
    (
        *b"<..>",
        4,
        Stroke::Dashed,
        Some(Marker::Open),
        Some(Marker::Open),
    ),
    (
        *b"*-- ",
        3,
        Stroke::Solid,
        Some(Marker::FilledDiamond),
        None,
    ),
    (
        *b"--* ",
        3,
        Stroke::Solid,
        None,
        Some(Marker::FilledDiamond),
    ),
    (
        *b"o-- ",
        3,
        Stroke::Solid,
        Some(Marker::HollowDiamond),
        None,
    ),
    (
        *b"--o ",
        3,
        Stroke::Solid,
        None,
        Some(Marker::HollowDiamond),
    ),
    (*b"--> ", 3, Stroke::Solid, None, Some(Marker::Open)),
    (*b"<-- ", 3, Stroke::Solid, Some(Marker::Open), None),
    (*b"..> ", 3, Stroke::Dashed, None, Some(Marker::Open)),
    (*b"<.. ", 3, Stroke::Dashed, Some(Marker::Open), None),
    (*b"--  ", 2, Stroke::Solid, None, None),
    (*b"..  ", 2, Stroke::Dashed, None, None),
];

fn split_colon_outside_quotes(line: &str) -> (&str, Option<&str>) {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == ':' && !in_quotes {
            return (
                crate::shared::str_to(line, idx).trim(),
                Some(crate::shared::str_from(line, idx + 1).trim()),
            );
        }
    }
    (line.trim(), None)
}

struct RelMatch {
    start: usize,
    end: usize,
    stroke: Stroke,
    start_marker: Option<Marker>,
    end_marker: Option<Marker>,
}

fn find_rel_op(expr: &str) -> Option<RelMatch> {
    let mut in_quotes = false;
    for (idx, ch) in expr.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes || idx == 0 {
            continue;
        }
        let rest = crate::shared::str_from(expr, idx);
        for &(ref op, len, stroke, start_marker, end_marker) in REL_OPS {
            let len = usize::from(len);
            if rest.as_bytes().starts_with(op.at(..len)) {
                return Some(RelMatch {
                    start: idx,
                    end: idx + len,
                    stroke,
                    start_marker,
                    end_marker,
                });
            }
        }
    }
    None
}

fn parse_relationship(
    diagram: &mut ClassDiagram,
    line: &str,
    open_namespace: Option<usize>,
) -> crate::StrResult<Option<ClassEdge>> {
    let (expr, label_opt) = split_colon_outside_quotes(line);
    let Some(m) = find_rel_op(expr) else {
        return Ok(None);
    };
    let lhs_raw = crate::shared::str_to(expr, m.start).trim();
    let rhs_raw = crate::shared::str_from(expr, m.end).trim();
    let (lhs_name, lhs_card) = strip_trailing_cardinality(lhs_raw);
    let (rhs_card, rhs_name) = strip_leading_cardinality(rhs_raw);
    if lhs_name.is_empty() || rhs_name.is_empty() {
        return Err("relationship is missing a class name".into());
    }
    let from = diagram.class_idx(lhs_name, None)?;
    let to = diagram.class_idx(rhs_name, None)?;
    diagram.add_to_ns(open_namespace, from);
    diagram.add_to_ns(open_namespace, to);
    let mut parts = Vec::new();
    if let Some(c) = lhs_card {
        parts.push(c);
    }
    if let Some(lbl) = label_opt.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(lbl.to_owned());
    }
    if let Some(c) = rhs_card {
        parts.push(c);
    }
    let label = (!parts.is_empty()).then(|| parts.join(" "));
    Ok(Some(ClassEdge {
        from,
        to,
        stroke: m.stroke,
        start_marker: m.start_marker,
        end_marker: m.end_marker,
        label,
    }))
}

fn strip_trailing_cardinality(text: &str) -> (&str, Option<String>) {
    let trimmed = text.trim();
    if let Some(stripped) = trimmed.strip_suffix('"')
        && let Some((name, card)) = stripped.rsplit_once('"')
    {
        let (name, card) = (name.trim(), card.trim());
        if !name.is_empty() {
            return (name, (!card.is_empty()).then(|| card.to_owned()));
        }
    }
    (trimmed, None)
}

fn strip_leading_cardinality(text: &str) -> (Option<String>, &str) {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix('"')
        && let Some((card, name)) = rest.split_once('"')
    {
        let (card, name) = (card.trim(), name.trim());
        if !name.is_empty() {
            return ((!card.is_empty()).then(|| card.to_owned()), name);
        }
    }
    (None, trimmed)
}

struct ClassMetrics {
    width: f64,
    height: f64,
    header_h: f64,
    fields_h: f64,
}

fn measure_class(cls: &ClassBox) -> ClassMetrics {
    let mem_scale = MEMBER_FONT / FONT_SIZE;
    let ann_scale = ANN_FONT / FONT_SIZE;
    let mut max_w = text_width(&cls.label);
    if let Some(ann) = &cls.annotation {
        let ann_text = weavon_ast::join_text!("«", ann, "»");
        max_w = max_w.max(text_width(&ann_text) * ann_scale);
    }
    for m in cls.fields.iter().chain(&cls.methods) {
        max_w = max_w.max(text_width(m) * mem_scale);
    }
    let width = (max_w + PAD_X * 2.0).max(110.0);
    let header_h = if cls.annotation.is_some() {
        LINE_HEIGHT * 2.0 + PAD_Y
    } else {
        LINE_HEIGHT + PAD_Y * 1.5
    };
    let fields_h = if cls.fields.is_empty() {
        0.0
    } else {
        cls.fields.len() as f64 * ROW_H + PAD_Y
    };
    let methods_h = if cls.methods.is_empty() {
        0.0
    } else {
        cls.methods.len() as f64 * ROW_H + PAD_Y
    };
    let height = header_h + fields_h + methods_h;
    ClassMetrics {
        width,
        height,
        header_h,
        fields_h,
    }
}

fn measure_note(text: &str) -> ClassMetrics {
    let lines = label_lines(text);
    let (width, height) = label_size(&lines);
    ClassMetrics {
        width: (width + NOTE_PAD * 2.0).max(90.0),
        height: height + NOTE_PAD,
        header_h: 0.0,
        fields_h: 0.0,
    }
}

fn draw_underline(svg: &mut Svg, x: f64, y: f64, text: &str) {
    let scale = MEMBER_FONT / FONT_SIZE;
    let width = text_width(text) * scale;
    svg.line(
        (x, y + MEMBER_FONT * 0.6),
        (x + width, y + MEMBER_FONT * 0.6),
        false,
    );
}

fn layout_and_draw(
    diagram: &ClassDiagram,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let class_count = diagram.classes.len();
    let metrics: Vec<ClassMetrics> = diagram.classes.iter().map(measure_class).collect();
    let note_metrics: Vec<ClassMetrics> = diagram
        .notes
        .iter()
        .map(|note| measure_note(&note.text))
        .collect();
    let sizes: Vec<(f64, f64)> = metrics
        .iter()
        .chain(&note_metrics)
        .map(|m| (m.width, m.height))
        .collect();
    let note_places = diagram
        .notes
        .iter()
        .enumerate()
        .filter_map(|(index, note)| Some((class_count + index, note.class?)));
    let layout_pairs: Vec<(Endpoint, Endpoint)> = diagram
        .edges
        .iter()
        .map(|e| (Endpoint::Node(e.from), Endpoint::Node(e.to)))
        .chain(note_places.map(|(from, to)| (Endpoint::Node(from), Endpoint::Node(to))))
        .collect();
    let has_labels = diagram.edges.iter().any(|e| e.label.is_some());

    let layout = compute_layout(
        diagram.direction,
        &sizes,
        &layout_pairs,
        &diagram.groups,
        has_labels,
        diagram.limits,
        budget,
    )?;

    let mut svg = Svg::new(ids, *theme);

    // Namespace boxes behind classes.
    for &idx in &layout.group_order {
        if let Some((x0, y0, x1, y1)) = layout.group_boxes.get(idx).copied().flatten() {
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
            if let Some(g) = diagram.groups.get(idx) {
                let title = one_line(&g.title);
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

    // Relationships.
    let mut labels = Vec::new();
    for (edge, middle) in diagram.edges.iter().zip(&layout.edge_middle) {
        budget.step()?;
        let (Some(&from_center), Some(&to_center), Some(&from_size), Some(&to_size)) = (
            layout.node_center.get(edge.from),
            layout.node_center.get(edge.to),
            sizes.get(edge.from),
            sizes.get(edge.to),
        ) else {
            continue;
        };
        let mut points = if edge.from == edge.to {
            self_loop_points(from_center, from_size)
        } else {
            let first_toward = middle.first().copied().unwrap_or(to_center);
            let last_from = middle.last().copied().unwrap_or(from_center);
            let start = rect_boundary(from_size, from_center, first_toward);
            let end = rect_boundary(to_size, to_center, last_from);
            let mut pts = vec![start];
            pts.extend_from_slice(middle);
            pts.push(end);
            pts
        };
        points.dedup_by(|a, b| (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05);
        svg.polyline(&points, edge.stroke, edge.start_marker, edge.end_marker);
        if let Some(label) = &edge.label {
            labels.push((points, label.clone()));
        }
    }

    // Class boxes with compartments.
    draw_classes(
        &mut svg,
        &diagram.classes,
        &layout.node_center,
        &metrics,
        theme,
        budget,
    )?;

    draw_notes(
        &mut svg,
        &diagram.notes,
        &note_metrics,
        layout.node_center.get(class_count..).unwrap_or_default(),
        theme,
        budget,
    )?;

    let boxes = node_boxes(&layout.node_center, &sizes);
    let placed = place_edge_labels(labels, &boxes, budget);
    budget.check()?;
    for ((x, y), label) in placed {
        draw_edge_label(&mut svg, x, y, &label);
    }

    svg.finish("Class diagram")
}

fn draw_classes(
    svg: &mut Svg,
    classes: &[ClassBox],
    centers: &[(f64, f64)],
    metrics: &[ClassMetrics],
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<()> {
    for ((cls, &(cx, cy)), m) in classes.iter().zip(centers).zip(metrics) {
        budget.step()?;
        let left = cx - m.width / 2.0;
        let top = cy - m.height / 2.0;

        svg.rect(left, top, m.width, m.height, 4.0, theme.background, false);
        svg.rect(left, top, m.width, m.header_h, 4.0, theme.node_fill, false);
        if !cls.fields.is_empty() || !cls.methods.is_empty() {
            svg.line(
                (left, top + m.header_h),
                (left + m.width, top + m.header_h),
                false,
            );
        }

        if let Some(ann) = &cls.annotation {
            let ann_text = weavon_ast::join_text!("«", ann, "»");
            svg.text_styled(
                cx,
                top + PAD_Y / 2.0 + LINE_HEIGHT * 0.45,
                &ann_text,
                Anchor::Middle,
                ANN_FONT,
                theme.muted,
                false,
                true,
            );
            svg.text(
                cx,
                top + PAD_Y / 2.0 + LINE_HEIGHT * 1.4,
                std::slice::from_ref(&cls.label),
                Anchor::Middle,
                true,
            );
        } else {
            svg.text(
                cx,
                top + m.header_h / 2.0,
                std::slice::from_ref(&cls.label),
                Anchor::Middle,
                true,
            );
        }

        let mut cursor_y = top + m.header_h;
        if !cls.fields.is_empty() {
            for (i, field) in cls.fields.iter().enumerate() {
                let y = cursor_y + PAD_Y / 2.0 + (i as f64 + 0.5) * ROW_H;
                let italic = field.ends_with('*');
                let underline = field.ends_with('$');
                let display = field.trim_end_matches(['*', '$']);
                svg.text_styled(
                    left + PAD_X,
                    y,
                    display,
                    Anchor::Start,
                    MEMBER_FONT,
                    theme.ink,
                    false,
                    italic,
                );
                if underline {
                    draw_underline(svg, left + PAD_X, y, display);
                }
            }
            cursor_y += m.fields_h;
            if !cls.methods.is_empty() {
                svg.line((left, cursor_y), (left + m.width, cursor_y), false);
            }
        }
        if !cls.methods.is_empty() {
            for (i, method) in cls.methods.iter().enumerate() {
                let y = cursor_y + PAD_Y / 2.0 + (i as f64 + 0.5) * ROW_H;
                let italic = method.ends_with('*');
                let underline = method.ends_with('$');
                let display = method.trim_end_matches(['*', '$']);
                svg.text_styled(
                    left + PAD_X,
                    y,
                    display,
                    Anchor::Start,
                    MEMBER_FONT,
                    theme.ink,
                    false,
                    italic,
                );
                if underline {
                    draw_underline(svg, left + PAD_X, y, display);
                }
            }
        }
    }
    Ok(())
}

fn draw_notes(
    svg: &mut Svg,
    notes: &[ClassNote],
    metrics: &[ClassMetrics],
    centers: &[(f64, f64)],
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<()> {
    for ((note, m), &(cx, cy)) in notes.iter().zip(metrics).zip(centers) {
        budget.step()?;
        let left = cx - m.width / 2.0;
        let top = cy - m.height / 2.0;
        svg.rect_styled(
            left,
            top,
            m.width,
            m.height,
            4.0,
            theme.note_fill,
            theme.note_stroke,
            false,
        );
        svg.text(cx, cy, &label_lines(&note.text), Anchor::Middle, false);
    }
    Ok(())
}
