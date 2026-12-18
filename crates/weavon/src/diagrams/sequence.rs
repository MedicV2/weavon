//! Mermaid sequence diagrams (`sequenceDiagram`): the parser and the layout.
//!
//! The parser reads participants and actors, messages with eight arrow
//! forms, notes, the frames `alt`, `else`, `opt`, `loop`, `par`, `and`,
//! `critical`, `break` and `rect`, and `autonumber`. The layout puts the
//! participants in columns and each event in its own row.

use std::collections::HashMap;
use weavon_ast::SortCold as _;
use weavon_ast::slicing::SliceExt as _;

use super::budget::Budget;
use super::config::MermaidConfig;
use super::graph::{Limits, MAX_GROUP_DEPTH, MAX_GROUPS, check_label, one_line};
use super::svg::{Anchor, LINE_HEIGHT, Marker, Stroke, Svg, label_lines, label_size, text_width};
use super::theme::Theme;

#[derive(Debug, Clone)]
struct Participant {
    label: String,
    actor: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteSide {
    Over,
    Left,
    Right,
}

#[derive(Debug, Clone)]
enum Event {
    Message {
        from: usize,
        to: usize,
        text: String,
        stroke: Stroke,
        head: Option<Marker>,
        /// `Some(true)` starts an activation at the target, `Some(false)`
        /// ends the innermost one.
        activation: Option<bool>,
    },
    /// Starts an activation bar at the participant.
    Activate(usize),
    /// Ends the innermost activation bar of the participant.
    Deactivate(usize),
    Note {
        side: NoteSide,
        first: usize,
        last: usize,
        text: String,
    },
    FrameStart {
        kind: String,
        text: String,
    },
    FrameElse {
        text: String,
    },
    FrameEnd,
    BoxStart {
        title: String,
        color: Option<String>,
    },
    BoxEnd,
}

struct Numbering {
    next: usize,
    step: usize,
}

/// The arrows, the longest first: text bytes, len, stroke and head.
const ARROWS: &[([u8; 4], u8, Stroke, Option<Marker>)] = &[
    (*b"-->>", 4, Stroke::Dashed, Some(Marker::Arrow)),
    (*b"->> ", 3, Stroke::Solid, Some(Marker::Arrow)),
    (*b"--x ", 3, Stroke::Dashed, Some(Marker::Cross)),
    (*b"-x  ", 2, Stroke::Solid, Some(Marker::Cross)),
    (*b"--) ", 3, Stroke::Dashed, Some(Marker::Open)),
    (*b"-)  ", 2, Stroke::Solid, Some(Marker::Open)),
    (*b"--> ", 3, Stroke::Dashed, None),
    (*b"->  ", 2, Stroke::Solid, None),
];

struct Diagram {
    title: Option<String>,
    participants: Vec<Participant>,
    ids: HashMap<String, usize>,
    events: Vec<Event>,
    max_nodes: usize,
}

impl Diagram {
    fn participant(&mut self, id: &str) -> crate::StrResult<usize> {
        let id = id.trim();
        if id.is_empty() {
            return Err("a participant has no name".into());
        }
        if let Some(&index) = self.ids.get(id) {
            return Ok(index);
        }
        if self.participants.len() >= self.max_nodes {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                self.max_nodes,
                " participants (the node limit)"
            )
            .into());
        }
        self.participants.push(Participant {
            label: id.to_owned(),
            actor: false,
        });
        self.ids.insert(id.to_owned(), self.participants.len() - 1);
        Ok(self.participants.len() - 1)
    }
}

/// Parses a sequence diagram and returns the SVG text. `ids` starts the
/// marker identifiers.
///
/// Each event (a message, a note, a frame start, a divider and a frame
/// end) counts against the edge limit. A diagram has at most 64 frames,
/// nested at most 16 deep.
pub(crate) fn render_sequence(
    body: &[(usize, &str)],
    config: &MermaidConfig,
    limits: Limits,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let max_edges = limits.max_edges;
    let mut diagram = Diagram {
        title: None,
        participants: Vec::new(),
        ids: HashMap::new(),
        events: Vec::new(),
        max_nodes: limits.max_nodes,
    };
    let mut autonumber: Option<Numbering> = config
        .boolean("sequence.showSequenceNumbers")
        .unwrap_or(false)
        .then_some(Numbering { next: 1, step: 1 });
    let mut paused: Option<Numbering> = None;
    let mut frames = 0usize;
    // `true` for a frame, `false` for a `box` that `end` also closes.
    let mut open: Vec<bool> = Vec::new();
    for &(line_number, line) in body {
        budget.step()?;
        let line = line.trim().trim_end_matches(';').trim();
        let fail = |message: crate::StrErr| message.at_line(line_number);
        let (first, rest) = match line.split_once(char::is_whitespace) {
            Some((first, rest)) => (first, rest.trim()),
            None => (line, ""),
        };
        weavon_ast::match_name! { first,
            "" | "accTitle" | "accDescr" | "links" | "link" | "create" | "destroy" => {},
            "title" => {
                if !rest.is_empty() {
                    check_label(rest).map_err(fail)?;
                    diagram.title = Some(rest.to_owned());
                }
            },
            "activate" | "deactivate" => {
                let index = diagram.participant(rest).map_err(fail)?;
                diagram.events.push(if first == "activate" {
                    Event::Activate(index)
                } else {
                    Event::Deactivate(index)
                });
            },
            "autonumber" => {
                let mut words = rest.split_whitespace();
                match words.next() {
                    Some("off" | "stop") => {
                        if let Some(state) = autonumber.take() {
                            paused = Some(state);
                        }
                    }
                    Some("resume") => {
                        if autonumber.is_none() {
                            autonumber = paused.take();
                        }
                    }
                    Some(first) => {
                        autonumber = Some(Numbering {
                            next: first.parse().unwrap_or(1),
                            step: words.next().and_then(|w| w.parse().ok()).unwrap_or(1),
                        });
                    }
                    None => {
                        autonumber.get_or_insert(Numbering { next: 1, step: 1 });
                    }
                }
            },
            "participant" | "actor" => {
                let (id, label) = match rest.split_once(" as ") {
                    Some((id, label)) => (id.trim(), Some(label.trim())),
                    None => (rest, None),
                };
                let index = diagram.participant(id).map_err(fail)?;
                if let Some(participant) = diagram.participants.get_mut(index) {
                    if let Some(label) = label {
                        participant.label = label.to_owned();
                    }
                    participant.actor = first == "actor";
                }
            },
            "box" => {
                if open.len() >= MAX_GROUP_DEPTH {
                    return Err(fail(
                        weavon_ast::join_text!(
                            "the frames are nested more than ",
                            MAX_GROUP_DEPTH,
                            " deep (the group limit)"
                        )
                        .into(),
                    ));
                }
                open.push(false);
                let (color, title) = split_box_header(rest);
                diagram.events.push(Event::BoxStart {
                    title: title.to_owned(),
                    color,
                });
            },
            "end" => match open.pop() {
                Some(true) => diagram.events.push(Event::FrameEnd),
                Some(false) => diagram.events.push(Event::BoxEnd),
                None => return Err(fail("'end' without a frame".into())),
            },
            "else" | "and" => {
                if !open.last().copied().unwrap_or(false) {
                    return Err(fail(
                        weavon_ast::join_text!("'", first, "' outside a frame").into(),
                    ));
                }
                diagram.events.push(Event::FrameElse {
                    text: rest.to_owned(),
                });
            },
            "alt" | "opt" | "loop" | "par" | "critical" | "break" | "rect" => {
                frames += 1;
                if frames > MAX_GROUPS {
                    return Err(fail(
                        weavon_ast::join_text!(
                            "the diagram has more than ",
                            MAX_GROUPS,
                            " frames (the group limit)"
                        )
                        .into(),
                    ));
                }
                if open.len() >= MAX_GROUP_DEPTH {
                    return Err(fail(
                        weavon_ast::join_text!(
                            "the frames are nested more than ",
                            MAX_GROUP_DEPTH,
                            " deep (the group limit)"
                        )
                        .into(),
                    ));
                }
                open.push(true);
                diagram.events.push(Event::FrameStart {
                    kind: first.to_owned(),
                    text: rest.to_owned(),
                });
            },
            _ => if first.eq_ignore_ascii_case("note") {
                let event = parse_note(&mut diagram, rest).map_err(fail)?;
                diagram.events.push(event);
            } else {
                let mut event = parse_message(&mut diagram, line).map_err(fail)?;
                if let Some(Numbering { next, step }) = autonumber.as_mut()
                    && let Event::Message { text, .. } = &mut event
                {
                    *text = weavon_ast::join_text!(next, ". ", text);
                    *next = next.saturating_add(*step);
                }
                diagram.events.push(event);
            }
        }
        if diagram.events.len() > max_edges {
            return Err(weavon_ast::join_text!(
                "the diagram has more than ",
                max_edges,
                " events (the edge limit)"
            )
            .into());
        }
    }
    if !open.is_empty() {
        return Err("a frame has no 'end'".into());
    }
    if diagram.participants.is_empty() {
        return Err("the sequence diagram has no participants".into());
    }
    for participant in &diagram.participants {
        check_label(&participant.label)?;
    }
    for event in &diagram.events {
        match event {
            Event::Message { text, .. }
            | Event::Note { text, .. }
            | Event::FrameStart { text, .. }
            | Event::FrameElse { text } => check_label(text)?,
            Event::BoxStart { title, .. } => check_label(title)?,
            Event::Activate(_) | Event::Deactivate(_) | Event::BoxEnd | Event::FrameEnd => {}
        }
    }
    layout(
        &diagram,
        config.boolean("sequence.mirrorActors").unwrap_or(true),
        ids,
        theme,
        budget,
    )
}

fn parse_note(diagram: &mut Diagram, rest: &str) -> crate::StrResult<Event> {
    let (place, text) = rest
        .split_once(':')
        .ok_or_else(|| "a note has no ':'".to_owned())?;
    let place = place.trim();
    let lower = place.to_ascii_lowercase();
    let (side, prefix_len) = if lower.starts_with("over ") {
        (NoteSide::Over, 5)
    } else if lower.starts_with("left of ") {
        (NoteSide::Left, 8)
    } else if lower.starts_with("right of ") {
        (NoteSide::Right, 9)
    } else {
        return Err(weavon_ast::join_text!("unknown note place '", place, "'").into());
    };
    let names = place.get(prefix_len..).unwrap_or("");
    let mut indices = Vec::new();
    for name in names.split(',') {
        indices.push(diagram.participant(name)?);
    }
    let first = indices.iter().copied().min().unwrap_or_default();
    let last = indices.iter().copied().max().unwrap_or_default();
    Ok(Event::Note {
        side,
        first,
        last,
        text: text.trim().to_owned(),
    })
}

fn parse_message(diagram: &mut Diagram, line: &str) -> crate::StrResult<Event> {
    let (head, text) = match line.split_once(':') {
        Some((head, text)) => (head, text.trim()),
        None => (line, ""),
    };
    let found = head.char_indices().find_map(|(index, c)| {
        if c != '-' || index == 0 {
            return None;
        }
        let rest = head.get(index..)?;
        ARROWS.iter().find_map(|&(arrow, len, stroke, marker)| {
            let arrow = std::str::from_utf8(arrow.at(..usize::from(len))).ok()?;
            if rest.starts_with(arrow) {
                Some((index, (usize::from(len), stroke, marker)))
            } else {
                // An activation sign takes the place of the trailing space:
                // `A->>+B` and `A-->>-B`.
                let trimmed = arrow.trim_end();
                (rest.starts_with(trimmed)
                    && matches!(rest.as_bytes().get(trimmed.len()), Some(b'+' | b'-')))
                .then_some((index, (trimmed.len(), stroke, marker)))
            }
        })
    });
    let Some((index, (arrow_len, stroke, marker))) = found else {
        let shown = super::prefix(line, 24);
        return Err(weavon_ast::join_text!("cannot read the statement '", shown, "'").into());
    };
    let from = diagram.participant(head.get(..index).unwrap_or(""))?;
    let raw_target = head.get(index + arrow_len..).unwrap_or("").trim();
    let activation = match raw_target.as_bytes().first() {
        Some(b'+') => Some(true),
        Some(b'-') => Some(false),
        _ => None,
    };
    let target = raw_target.trim_start_matches(['+', '-']).trim();
    let to = diagram.participant(target)?;
    Ok(Event::Message {
        from,
        to,
        text: text.to_owned(),
        stroke,
        head: marker,
        activation,
    })
}

/// A frame such as `alt` or `loop`, with its rows.
struct Frame {
    kind: String,
    text: String,
    start: f64,
    end: f64,
    /// The `else` and `and` dividers: row and text.
    dividers: Vec<(f64, String)>,
    /// The nesting depth: 0 for an outer frame.
    depth: usize,
}

struct Band {
    start: f64,
    end: f64,
    depth: usize,
    title: String,
    color: Option<String>,
}

const BOX_HEIGHT: f64 = 40.0;
const ACTOR_HEIGHT: f64 = 52.0;
const TOP: f64 = 0.0;
const MIN_GAP: f64 = 60.0;
const SELF_WIDTH: f64 = 36.0;

fn layout(
    diagram: &Diagram,
    mirror_actors: bool,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let Columns { widths, xs } = column_positions(diagram);
    let mut svg = Svg::new(ids, *theme);
    let PlacedEvents {
        later,
        frames,
        bottom,
        boxes,
        activations,
    } = place_events(diagram, &xs, ids, theme, budget);
    budget.check()?;
    // Frames go first, behind the lines.
    let (left_edge, right_edge) = (
        xs.first().copied().unwrap_or(0.0) - widths.first().copied().unwrap_or(80.0) / 2.0,
        xs.last().copied().unwrap_or(0.0) + widths.last().copied().unwrap_or(80.0) / 2.0,
    );
    for Band {
        start,
        end,
        depth,
        title,
        color,
    } in boxes
    {
        let inset = 8.0 * depth as f64;
        let x0 = left_edge - 8.0 + inset;
        let x1 = (right_edge + 8.0 - inset).max(x0 + 24.0);
        let fill = color.as_deref().unwrap_or(theme.group_fill);
        svg.rect_styled(
            x0,
            start,
            x1 - x0,
            end - start,
            0.0,
            fill,
            theme.group_stroke,
            false,
        );
        if !title.is_empty() {
            svg.text(
                x0 + 8.0,
                start + LINE_HEIGHT / 2.0 + 2.0,
                &[title],
                Anchor::Start,
                true,
            );
        }
    }
    draw_frames(&mut svg, frames, left_edge, right_edge);
    // Lifelines. An actor has its name under the figure.
    for (participant, &x) in diagram.participants.iter().zip(&xs) {
        let start = if participant.actor {
            TOP + ACTOR_HEIGHT
        } else {
            TOP + BOX_HEIGHT
        };
        svg.line((x, start), (x, bottom), true);
    }
    // Activation bars, over the lifelines and under the messages.
    for &(participant, depth, top, end) in &activations {
        let x = xs.get(participant).copied().unwrap_or(0.0);
        let left = x - 4.0 + depth as f64 * 4.0;
        svg.rect(
            left,
            top,
            8.0,
            (end - top).max(0.0),
            0.0,
            theme.node_fill,
            false,
        );
    }
    // Participant boxes at the top and, unless the source turns them off,
    // at the bottom.
    for ((participant, &x), &w) in diagram.participants.iter().zip(&xs).zip(&widths) {
        for &top in [TOP, bottom].iter().take(if mirror_actors { 2 } else { 1 }) {
            draw_participant(&mut svg, participant, x, top, w);
        }
    }
    svg.append(later);
    svg.finish_titled("Sequence diagram", diagram.title.as_deref())
}

struct Columns {
    widths: Vec<f64>,
    xs: Vec<f64>,
}

fn column_positions(diagram: &Diagram) -> Columns {
    let count = diagram.participants.len();
    let widths: Vec<f64> = diagram
        .participants
        .iter()
        .map(|p| (label_size(&label_lines(&p.label)).0 + 24.0).max(80.0))
        .collect();
    // The space that each gap between two columns needs.
    let mut gaps: Vec<f64> = widths
        .windows(2)
        .filter_map(|w| match w {
            &[a, b] => Some(a / 2.0 + b / 2.0 + MIN_GAP / 2.0),
            _ => None,
        })
        .collect();
    for event in &diagram.events {
        match event {
            Event::Message { from, to, text, .. } if from != to => {
                let (low, high) = ((*from).min(*to), (*from).max(*to));
                let need = label_size(&label_lines(text)).0 + 32.0;
                let span = high - low;
                for gap in gaps.iter_mut().take(high).skip(low) {
                    *gap = gap.max(need / span as f64);
                }
            }
            Event::Message { from, text, .. } => {
                if let Some(gap) = gaps.get_mut(*from) {
                    let w = widths.get(*from).copied().unwrap_or(80.0);
                    let need = w / 2.0 + SELF_WIDTH + label_size(&label_lines(text)).0 + 24.0;
                    *gap = gap.max(need);
                }
            }
            _ => {}
        }
    }
    let mut xs = Vec::with_capacity(count);
    let mut x = widths.first().copied().unwrap_or(80.0) / 2.0;
    for index in 0..count {
        xs.push(x);
        x += gaps.get(index).copied().unwrap_or(0.0);
    }
    Columns { widths, xs }
}

struct PlacedEvents {
    later: Svg,
    frames: Vec<Frame>,
    bottom: f64,
    boxes: Vec<Band>,
    /// The activation bars: participant, nesting depth, top and bottom.
    activations: Vec<(usize, usize, f64, f64)>,
}

fn place_events(
    diagram: &Diagram,
    xs: &[f64],
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> PlacedEvents {
    let mut y = TOP + ACTOR_HEIGHT + 16.0;
    let mut frames: Vec<Frame> = Vec::new();
    let mut drawn_frames: Vec<Frame> = Vec::new();
    let mut later = Svg::new(ids, *theme);
    let mut boxes: Vec<Band> = Vec::new();
    let mut open_boxes: Vec<usize> = Vec::new();
    let mut active: Vec<Vec<(f64, usize)>> = vec![Vec::new(); diagram.participants.len()];
    let mut activations: Vec<(usize, usize, f64, f64)> = Vec::new();
    for event in &diagram.events {
        if budget.spent() {
            break;
        }
        match event {
            Event::Message {
                from,
                to,
                text,
                stroke,
                head,
                activation,
            } => {
                let lines = label_lines(text);
                let (_, height) = label_size(&lines);
                let text_present = !text.is_empty();
                let label_room = if text_present { height + 4.0 } else { 4.0 };
                y += label_room;
                if let Some(activate) = activation {
                    if *activate {
                        start_activation(&mut active, *to, y);
                    } else {
                        end_activation(&mut active, &mut activations, *from, y);
                    }
                }
                let x0 = xs.get(*from).copied().unwrap_or(0.0);
                let x1 = xs.get(*to).copied().unwrap_or(0.0);
                if from == to {
                    later.polyline(
                        &[
                            (x0, y),
                            (x0 + SELF_WIDTH, y),
                            (x0 + SELF_WIDTH, y + 22.0),
                            (x0 + 2.0, y + 22.0),
                        ],
                        *stroke,
                        None,
                        *head,
                    );
                    if text_present {
                        later.text(
                            x0 + 8.0,
                            y - height / 2.0 - 2.0,
                            &lines,
                            Anchor::Start,
                            false,
                        );
                    }
                    y += 22.0 + 18.0;
                } else {
                    let end = if x1 > x0 { x1 - 2.0 } else { x1 + 2.0 };
                    later.polyline(&[(x0, y), (end, y)], *stroke, None, *head);
                    if text_present {
                        later.text(
                            (x0 + x1) / 2.0,
                            y - height / 2.0 - 4.0,
                            &lines,
                            Anchor::Middle,
                            false,
                        );
                    }
                    y += 18.0;
                }
            }
            Event::Note {
                side,
                first,
                last,
                text,
            } => {
                let lines = label_lines(text);
                let (text_w, text_h) = label_size(&lines);
                let width = (text_w + 20.0).max(80.0);
                let height = text_h + 12.0;
                let xf = xs.get(*first).copied().unwrap_or(0.0);
                let xl = xs.get(*last).copied().unwrap_or(0.0);
                let (left, note_width) = match side {
                    NoteSide::Over if first != last => {
                        let left = xf - 30.0;
                        let right = xl + 30.0;
                        let span = (right - left).max(width);
                        ((left + right) / 2.0 - span / 2.0, span)
                    }
                    NoteSide::Over => (xf - width / 2.0, width),
                    NoteSide::Left => (xf - 12.0 - width, width),
                    NoteSide::Right => (xf + 12.0, width),
                };
                later.rect_styled(
                    left,
                    y,
                    note_width,
                    height,
                    0.0,
                    theme.note_fill,
                    theme.note_stroke,
                    false,
                );
                later.text(
                    left + note_width / 2.0,
                    y + height / 2.0,
                    &lines,
                    Anchor::Middle,
                    false,
                );
                y += height + 14.0;
            }
            Event::BoxStart { title, color } => {
                boxes.push(Band {
                    start: y,
                    end: y,
                    depth: open_boxes.len(),
                    title: title.clone(),
                    color: color.clone(),
                });
                open_boxes.push(boxes.len() - 1);
                if !title.is_empty() {
                    y += LINE_HEIGHT + 4.0;
                }
            }
            Event::BoxEnd => {
                if let Some(band) = open_boxes.pop().and_then(|index| boxes.get_mut(index)) {
                    band.end = y;
                }
            }
            Event::Activate(participant) => start_activation(&mut active, *participant, y),
            Event::Deactivate(participant) => {
                end_activation(&mut active, &mut activations, *participant, y);
            }
            Event::FrameStart { kind, text } => {
                frames.push(Frame {
                    kind: kind.clone(),
                    text: one_line(text),
                    start: y,
                    end: y,
                    dividers: Vec::new(),
                    depth: frames.len(),
                });
                y += LINE_HEIGHT + 16.0;
            }
            Event::FrameElse { text } => {
                if let Some(frame) = frames.last_mut() {
                    frame.dividers.push((y, one_line(text)));
                }
                y += LINE_HEIGHT + 12.0;
            }
            Event::FrameEnd => {
                if let Some(mut frame) = frames.pop() {
                    frame.end = y + 4.0;
                    drawn_frames.push(frame);
                }
                y += 16.0;
            }
        }
    }
    for (participant, stack) in active.iter_mut().enumerate() {
        while let Some((start, depth)) = stack.pop() {
            activations.push((participant, depth, start, y));
        }
    }
    PlacedEvents {
        later,
        frames: drawn_frames,
        bottom: y + 8.0,
        boxes,
        activations,
    }
}

/// Starts an activation bar for a participant.
fn start_activation(active: &mut [Vec<(f64, usize)>], participant: usize, y: f64) {
    if let Some(stack) = active.get_mut(participant) {
        let depth = stack.len();
        stack.push((y, depth));
    }
}

/// Ends the innermost activation bar of a participant.
fn end_activation(
    active: &mut [Vec<(f64, usize)>],
    bars: &mut Vec<(usize, usize, f64, f64)>,
    participant: usize,
    y: f64,
) {
    if let Some(stack) = active.get_mut(participant)
        && let Some((start, depth)) = stack.pop()
    {
        bars.push((participant, depth, start, y));
    }
}

fn draw_frames(svg: &mut Svg, mut frames: Vec<Frame>, left_edge: f64, right_edge: f64) {
    let theme = svg.theme();
    frames.sort_cold_by_key(|frame| frame.depth);
    for frame in &frames {
        let Frame {
            kind,
            text,
            start,
            end,
            dividers,
            depth,
        } = frame;
        let inset = 8.0 * *depth as f64;
        let x0 = left_edge - 12.0 + inset;
        // A deep frame in a narrow diagram keeps a positive width.
        let x1 = (right_edge + 12.0 - inset).max(x0 + 24.0);
        if kind == "rect" {
            let fill = parse_color(text).unwrap_or_else(|| theme.group_fill.to_owned());
            svg.rect(x0, *start, x1 - x0, end - start, 0.0, &fill, false);
            continue;
        }
        svg.rect(x0, *start, x1 - x0, end - start, 0.0, "none", false);
        let tab = text_width(kind) + 16.0;
        svg.polygon(
            &[
                (x0, *start),
                (x0 + tab, *start),
                (x0 + tab, start + LINE_HEIGHT),
                (x0 + tab - 6.0, start + LINE_HEIGHT + 6.0),
                (x0, start + LINE_HEIGHT + 6.0),
            ],
            theme.node_fill,
        );
        svg.text(
            x0 + 8.0,
            start + (LINE_HEIGHT + 6.0) / 2.0,
            std::slice::from_ref(kind),
            Anchor::Start,
            true,
        );
        if !text.is_empty() {
            svg.text(
                x0 + tab + 8.0,
                start + (LINE_HEIGHT + 6.0) / 2.0,
                &[weavon_ast::join_text!("[", text, "]")],
                Anchor::Start,
                false,
            );
        }
        for (divider, label) in dividers {
            svg.line((x0, *divider), (x1, *divider), true);
            if !label.is_empty() {
                svg.text(
                    (x0 + x1) / 2.0,
                    divider + (LINE_HEIGHT + 4.0) / 2.0,
                    &[weavon_ast::join_text!("[", label, "]")],
                    Anchor::Middle,
                    false,
                );
            }
        }
    }
}

fn split_box_header(rest: &str) -> (Option<String>, &str) {
    let rest = rest.trim();
    if rest.starts_with("rgb(")
        && let Some(close) = rest.find(')')
    {
        let (color, title) = rest.split_at(close + 1);
        if let Some(color) = parse_color(color) {
            return (Some(color), title.trim());
        }
    }
    let (first, title) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    match parse_color(first) {
        Some(color) => (Some(color), title.trim()),
        None => (None, rest),
    }
}

fn parse_color(text: &str) -> Option<String> {
    let text = text.trim();
    if let Some(inner) = text
        .strip_prefix("rgb(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let mut parts = inner.split(',');
        let r: u8 = parts.next()?.trim().parse().ok()?;
        let g: u8 = parts.next()?.trim().parse().ok()?;
        let b: u8 = parts.next()?.trim().parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        return Some(format!("#{r:02x}{g:02x}{b:02x}"));
    }
    let hex = text.strip_prefix('#')?;
    (matches!(hex.len(), 3 | 6) && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| text.to_owned())
}

fn draw_participant(svg: &mut Svg, participant: &Participant, x: f64, top: f64, width: f64) {
    let theme = svg.theme();
    let lines = label_lines(&participant.label);
    if participant.actor {
        // A stick figure above the name.
        let cx = x;
        let head_y = top + 7.0;
        svg.ellipse(cx, head_y, 6.0, 6.0, theme.background);
        svg.line((cx, top + 13.0), (cx, top + 24.0), false);
        svg.line((cx - 9.0, top + 17.0), (cx + 9.0, top + 17.0), false);
        svg.line((cx, top + 24.0), (cx - 7.0, top + 32.0), false);
        svg.line((cx, top + 24.0), (cx + 7.0, top + 32.0), false);
        svg.text(
            x,
            top + 32.0 + LINE_HEIGHT / 2.0,
            &lines,
            Anchor::Middle,
            true,
        );
    } else {
        svg.rect(
            x - width / 2.0,
            top,
            width,
            BOX_HEIGHT,
            4.0,
            theme.node_fill,
            false,
        );
        svg.text(x, top + BOX_HEIGHT / 2.0, &lines, Anchor::Middle, true);
    }
}
