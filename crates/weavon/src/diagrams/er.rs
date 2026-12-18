//! Mermaid entity-relationship diagrams (`erDiagram`): parser and SVG layout.
//!
//! Supports entities with attribute blocks (`type name [PK|FK|UK] ["comment"]`),
//! crow's-foot cardinality relationships (`||--o{`, `}o--||`, `||--||`,
//! `}o..o{`, etc.) with solid (`--`) or dashed (`..`) lines, relationship
//! labels, and `direction TB|BT|LR|RL`.

use std::collections::HashMap;

use super::budget::Budget;
use super::graph::{
    Direction, Endpoint, Limits, check_label, compute_layout, draw_edge_label, node_boxes,
    place_edge_labels, rect_boundary, self_loop_points,
};
use super::source::strip_comment as strip_inline_comment;
use super::svg::{Anchor, Marker, Stroke, Svg, text_width};
use super::theme::Theme;

/// Maximum attributes allowed on a single entity box.
const MAX_ATTRS_PER_ENTITY: usize = 64;

const HEADER_H: f64 = 30.0;
const ROW_H: f64 = 22.0;
const ATTR_FONT: f64 = 12.0;
const PAD_X: f64 = 12.0;
const COL_GAP: f64 = 12.0;

#[derive(Debug, Clone)]
struct Attribute {
    ty: String,
    name: String,
    keys: String,
    comment: String,
}

#[derive(Debug, Clone)]
struct Entity {
    label: String,
    attrs: Vec<Attribute>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cardinality {
    OnlyOne,
    ZeroOrOne,
    OneOrMany,
    ZeroOrMany,
}

impl Cardinality {
    fn marker(self) -> Marker {
        match self {
            Cardinality::OnlyOne => Marker::ErOnlyOne,
            Cardinality::ZeroOrOne => Marker::ErZeroOrOne,
            Cardinality::OneOrMany => Marker::ErOneOrMany,
            Cardinality::ZeroOrMany => Marker::ErZeroOrMany,
        }
    }
}

#[derive(Debug, Clone)]
struct Relation {
    from: usize,
    to: usize,
    left: Cardinality,
    right: Cardinality,
    stroke: Stroke,
    label: Option<String>,
}

struct ErDiagram {
    title: Option<String>,
    direction: Direction,
    entities: Vec<Entity>,
    ids: HashMap<String, usize>,
    relations: Vec<Relation>,
    limits: Limits,
}

impl ErDiagram {
    fn new(limits: Limits) -> Self {
        Self {
            title: None,
            direction: Direction::TopBottom,
            entities: Vec::new(),
            ids: HashMap::new(),
            relations: Vec::new(),
            limits,
        }
    }

    fn entity(&mut self, id: &str, alias: Option<&str>) -> crate::StrResult<usize> {
        let key = unquote(id.trim());
        if key.is_empty() {
            return Err("an entity has no name".into());
        }
        if let Some(&idx) = self.ids.get(&key) {
            if let Some(display) = alias {
                let display = unquote(display.trim());
                if !display.is_empty()
                    && let Some(entity) = self.entities.get_mut(idx)
                {
                    entity.label = display;
                }
            }
            return Ok(idx);
        }
        if self.entities.len() >= self.limits.max_nodes {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                self.limits.max_nodes,
                " entities (the node limit)"
            )
            .into());
        }
        let label = alias
            .map(|a| unquote(a.trim()))
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| key.clone());
        let idx = self.entities.len();
        self.entities.push(Entity {
            label,
            attrs: Vec::new(),
        });
        self.ids.insert(key, idx);
        Ok(idx)
    }
}

/// Parses a Mermaid `erDiagram` and renders it to SVG.
pub(crate) fn render_er(
    body: &[(usize, &str)],
    limits: Limits,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let mut diagram = ErDiagram::new(limits);
    let mut open_entity: Option<usize> = None;

    for &(line_number, raw_line) in body {
        budget.step()?;
        let line = strip_inline_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let fail = |msg: crate::StrErr| msg.at_line(line_number);

        if let Some(entity_idx) = open_entity {
            if line == "}" {
                open_entity = None;
                continue;
            }
            if let Some(before) = line.strip_suffix('}') {
                let inner = before.trim();
                if !inner.is_empty()
                    && let Some(entity) = diagram.entities.get_mut(entity_idx)
                {
                    push_attribute(entity, inner).map_err(fail)?;
                }
                open_entity = None;
                continue;
            }
            if let Some(entity) = diagram.entities.get_mut(entity_idx) {
                push_attribute(entity, line).map_err(fail)?;
            }
            continue;
        }

        let first_word = line.split_whitespace().next().unwrap_or_default();
        weavon_ast::match_name! { first_word,
            "direction" => {
                let dir_token = line
                    .split_whitespace()
                    .nth(1)
                    .ok_or_else(|| fail("missing direction after 'direction'".into()))?;
                diagram.direction = Direction::parse(dir_token)
                    .ok_or_else(|| fail(weavon_ast::join_text!("unknown direction '", dir_token, "'").into()))?;
                continue;
            },
            "title" => {
                let title = line.strip_prefix("title").unwrap_or("").trim();
                if !title.is_empty() {
                    check_label(title).map_err(fail)?;
                    diagram.title = Some(title.to_owned());
                }
                continue;
            },
            "accTitle" | "accDescr" | "classDef" | "class" | "style" => continue,
            _ => {}
        }

        // Relationship line: `A ||--o{ B : label` (checked before `{` because crow's-foot
        // cardinality tokens `o{` and `|{` contain `{`).
        if let Some(rel) = parse_relation(&mut diagram, line).map_err(fail)? {
            if diagram.relations.len() >= limits.max_edges {
                return Err(weavon_ast::join_text!(
                    "the diagram has more than ",
                    limits.max_edges,
                    " relationships (the edge limit)"
                )
                .into());
            }
            diagram.relations.push(rel);
            continue;
        }

        // Entity block header: `ENTITY {`, `ENTITY["Alias"] {`, or single-line `ENTITY { ... }`.
        if let Some((head, tail)) = line.split_once('{') {
            let (id, alias) = split_entity_alias(head.trim());
            let idx = diagram.entity(id, alias).map_err(fail)?;
            let tail = tail.trim();
            if let Some(inner) = tail.strip_suffix('}') {
                let inner = inner.trim();
                if !inner.is_empty()
                    && let Some(entity) = diagram.entities.get_mut(idx)
                {
                    push_attribute(entity, inner).map_err(fail)?;
                }
            } else {
                if !tail.is_empty()
                    && let Some(entity) = diagram.entities.get_mut(idx)
                {
                    push_attribute(entity, tail).map_err(fail)?;
                }
                open_entity = Some(idx);
            }
            continue;
        }

        // Bare entity declaration.
        let (id, alias) = split_entity_alias(line);
        if is_valid_entity_name(id) {
            diagram.entity(id, alias).map_err(fail)?;
        } else {
            let shown = super::prefix(line, 28);
            return Err(fail(
                weavon_ast::join_text!("cannot read ER statement '", shown, "'").into(),
            ));
        }
    }

    if open_entity.is_some() {
        return Err("an entity block has no closing '}'".into());
    }
    if diagram.entities.is_empty() {
        return Err("the ER diagram has no entities".into());
    }

    for entity in &diagram.entities {
        check_label(&entity.label)?;
        for attr in &entity.attrs {
            check_label(&attr.ty)?;
            check_label(&attr.name)?;
            check_label(&attr.keys)?;
            check_label(&attr.comment)?;
        }
    }
    for rel in &diagram.relations {
        if let Some(label) = &rel.label {
            check_label(label)?;
        }
    }

    layout_and_draw(&diagram, ids, theme, budget)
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

fn split_entity_alias(head: &str) -> (&str, Option<&str>) {
    if let Some((before, rest)) = head.split_once('[')
        && let Some((alias, _)) = rest.rsplit_once(']')
    {
        return (before.trim(), Some(alias.trim()));
    }
    (head.trim(), None)
}

fn is_valid_entity_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        return true;
    }
    !trimmed.contains(char::is_whitespace)
}

fn push_attribute(entity: &mut Entity, line: &str) -> crate::StrResult<()> {
    if entity.attrs.len() >= MAX_ATTRS_PER_ENTITY {
        return Err(format!(
            "entity '{}' has more than {MAX_ATTRS_PER_ENTITY} attributes (the attribute limit)",
            entity.label
        )
        .into());
    }
    let (line, comment) = match line.split_once('"') {
        Some((before, rest)) => (
            before,
            rest.split_once('"')
                .map_or(rest, |(comment, _)| comment)
                .trim(),
        ),
        None => (line, ""),
    };
    let mut parts = line.split_whitespace();
    let Some(ty) = parts.next() else {
        return Ok(());
    };
    let Some(name) = parts.next() else {
        entity.attrs.push(Attribute {
            ty: String::new(),
            name: ty.to_owned(),
            keys: String::new(),
            comment: comment.to_owned(),
        });
        return Ok(());
    };
    let mut key_tokens = Vec::new();
    for tok in parts {
        for piece in tok.split(',') {
            let p = piece.trim();
            if !p.is_empty() {
                key_tokens.push(p.to_ascii_uppercase());
            }
        }
    }
    entity.attrs.push(Attribute {
        ty: ty.to_owned(),
        name: name.to_owned(),
        keys: key_tokens.join(","),
        comment: comment.to_owned(),
    });
    Ok(())
}

fn parse_card(tok: &[u8]) -> Option<Cardinality> {
    match tok {
        b"||" => Some(Cardinality::OnlyOne),
        b"|o" | b"o|" => Some(Cardinality::ZeroOrOne),
        b"}|" | b"|{" => Some(Cardinality::OneOrMany),
        b"}o" | b"o{" => Some(Cardinality::ZeroOrMany),
        _ => None,
    }
}

fn parse_relation(diagram: &mut ErDiagram, line: &str) -> crate::StrResult<Option<Relation>> {
    // Split optional `: label` outside quotes.
    let (expr, label) = split_colon_outside_quotes(line);
    let Some((left_end, connector_end, left_card, stroke, right_card)) = find_er_connector(expr)
    else {
        return Ok(None);
    };
    let left_raw = expr.get(..left_end).unwrap_or("").trim();
    let right_raw = expr.get(connector_end..).unwrap_or("").trim();
    if left_raw.is_empty() || right_raw.is_empty() {
        return Err("relationship is missing an entity name".into());
    }
    let (l_id, l_alias) = split_entity_alias(left_raw);
    let (r_id, r_alias) = split_entity_alias(right_raw);
    let from = diagram.entity(l_id, l_alias)?;
    let to = diagram.entity(r_id, r_alias)?;
    let label = label
        .map(unquote)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok(Some(Relation {
        from,
        to,
        left: left_card,
        right: right_card,
        stroke,
        label,
    }))
}

fn split_colon_outside_quotes(line: &str) -> (&str, Option<&str>) {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == ':' && !in_quotes {
            return (
                line.get(..idx).unwrap_or("").trim(),
                Some(line.get(idx + 1..).unwrap_or("").trim()),
            );
        }
    }
    (line.trim(), None)
}

fn find_er_connector(expr: &str) -> Option<(usize, usize, Cardinality, Stroke, Cardinality)> {
    let mut in_quotes = false;
    for (idx, ch) in expr.char_indices() {
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if in_quotes || idx == 0 {
            continue;
        }
        let Some(rest) = expr.get(idx..) else {
            continue;
        };
        let bytes = rest.as_bytes();
        if bytes.len() >= 6
            && let Some(lcard) = parse_card(&bytes[..2])
            && let Some(rcard) = parse_card(&bytes[4..6])
        {
            let stroke = match &bytes[2..4] {
                b"--" => Stroke::Solid,
                b".." => Stroke::Dashed,
                _ => continue,
            };
            return Some((idx, idx + 6, lcard, stroke, rcard));
        }
    }
    None
}

struct EntityMetrics {
    width: f64,
    height: f64,
    type_w: f64,
    name_w: f64,
    key_w: f64,
}

fn measure_entity(entity: &Entity) -> EntityMetrics {
    let scale = ATTR_FONT / super::svg::FONT_SIZE;
    let title_w = text_width(&entity.label) + PAD_X * 2.0;
    let mut type_w = 0.0_f64;
    let mut name_w = 0.0_f64;
    let mut key_w = 0.0_f64;
    let mut comment_w = 0.0_f64;
    for attr in &entity.attrs {
        type_w = type_w.max(text_width(&attr.ty) * scale);
        name_w = name_w.max(text_width(&attr.name) * scale);
        key_w = key_w.max(text_width(&attr.keys) * scale);
        comment_w = comment_w.max(text_width(&attr.comment) * scale);
    }
    let mut row_w = PAD_X * 2.0 + name_w;
    if type_w > 0.0 {
        row_w += type_w + COL_GAP;
    }
    if key_w > 0.0 {
        row_w += key_w + COL_GAP;
    }
    if comment_w > 0.0 {
        row_w += comment_w + COL_GAP;
    }
    let width = title_w.max(row_w).max(110.0);
    let height = if entity.attrs.is_empty() {
        HEADER_H + 8.0
    } else {
        HEADER_H + entity.attrs.len() as f64 * ROW_H + 6.0
    };
    EntityMetrics {
        width,
        height,
        type_w,
        name_w,
        key_w,
    }
}

fn layout_and_draw(
    diagram: &ErDiagram,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let metrics: Vec<EntityMetrics> = diagram.entities.iter().map(measure_entity).collect();
    let sizes: Vec<(f64, f64)> = metrics.iter().map(|m| (m.width, m.height)).collect();
    let edge_pairs: Vec<(Endpoint, Endpoint)> = diagram
        .relations
        .iter()
        .map(|r| (Endpoint::Node(r.from), Endpoint::Node(r.to)))
        .collect();
    let has_labels = diagram.relations.iter().any(|r| r.label.is_some());

    let layout = compute_layout(
        diagram.direction,
        &sizes,
        &edge_pairs,
        &[],
        has_labels,
        diagram.limits,
        budget,
    )?;

    let mut svg = Svg::new(ids, *theme);
    let mut labels = Vec::new();

    // Draw relationship lines first (behind entity boxes).
    for (idx, rel) in diagram.relations.iter().enumerate() {
        budget.step()?;
        let from_center = layout
            .node_center
            .get(rel.from)
            .copied()
            .unwrap_or_default();
        let to_center = layout.node_center.get(rel.to).copied().unwrap_or_default();
        let from_size = sizes.get(rel.from).copied().unwrap_or_default();
        let to_size = sizes.get(rel.to).copied().unwrap_or_default();
        let mut points = if rel.from == rel.to {
            self_loop_points(from_center, from_size)
        } else {
            let middle = layout.edge_middle.get(idx).map_or(&[][..], Vec::as_slice);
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
        svg.polyline(
            &points,
            rel.stroke,
            Some(rel.left.marker()),
            Some(rel.right.marker()),
        );
        if let Some(label) = &rel.label {
            labels.push((points, label.clone()));
        }
    }

    // Draw entity boxes.
    for (idx, entity) in diagram.entities.iter().enumerate() {
        budget.step()?;
        let Some(&(cx, cy)) = layout.node_center.get(idx) else {
            continue;
        };
        let Some(m) = metrics.get(idx) else {
            continue;
        };
        let left = cx - m.width / 2.0;
        let top = cy - m.height / 2.0;

        // Outer box.
        svg.rect(left, top, m.width, m.height, 4.0, theme.background, false);
        // Header strip.
        svg.rect(left, top, m.width, HEADER_H, 4.0, theme.node_fill, false);
        if !entity.attrs.is_empty() {
            // Square off bottom corners of header strip cleanly via separator line.
            svg.line(
                (left, top + HEADER_H),
                (left + m.width, top + HEADER_H),
                false,
            );
        }
        svg.text(
            cx,
            top + HEADER_H / 2.0,
            std::slice::from_ref(&entity.label),
            Anchor::Middle,
            true,
        );

        let name_x = if m.type_w > 0.0 {
            left + PAD_X + m.type_w + COL_GAP
        } else {
            left + PAD_X
        };
        let key_x = name_x + m.name_w + COL_GAP;
        let comment_x = if m.key_w > 0.0 {
            key_x + m.key_w + COL_GAP
        } else {
            key_x
        };

        for (row_idx, attr) in entity.attrs.iter().enumerate() {
            let row_top = top + HEADER_H + row_idx as f64 * ROW_H;
            let row_mid = row_top + ROW_H / 2.0;
            if row_idx % 2 == 1 {
                svg.rect_styled(
                    left + 1.0,
                    row_top,
                    m.width - 2.0,
                    ROW_H,
                    0.0,
                    theme.surface_alt,
                    "none",
                    false,
                );
            }
            if !attr.ty.is_empty() {
                svg.text_styled(
                    left + PAD_X,
                    row_mid,
                    &attr.ty,
                    Anchor::Start,
                    ATTR_FONT,
                    theme.muted,
                    false,
                    false,
                );
            }
            svg.text_styled(
                name_x,
                row_mid,
                &attr.name,
                Anchor::Start,
                ATTR_FONT,
                theme.ink,
                false,
                false,
            );
            if !attr.keys.is_empty() {
                let key_color = if attr.keys.contains("PK") {
                    theme.accent
                } else {
                    theme.warning
                };
                svg.text_styled(
                    key_x,
                    row_mid,
                    &attr.keys,
                    Anchor::Start,
                    ATTR_FONT,
                    key_color,
                    true,
                    false,
                );
            }
            if !attr.comment.is_empty() {
                svg.text_styled(
                    comment_x,
                    row_mid,
                    &attr.comment,
                    Anchor::Start,
                    ATTR_FONT,
                    theme.muted,
                    false,
                    false,
                );
            }
        }
    }

    // Draw relationship labels on top.
    let boxes = node_boxes(&layout.node_center, &sizes);
    let placed = place_edge_labels(labels, &boxes, budget);
    budget.check()?;
    for ((x, y), label) in placed {
        draw_edge_label(&mut svg, x, y, &label);
    }

    svg.finish_titled("Entity-relationship diagram", diagram.title.as_deref())
}
