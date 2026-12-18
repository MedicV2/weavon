use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Returns the left protrusion in points of the line beginning at `start`,
/// clamped to the available physical left margin.
pub(super) fn line_left_protrusion(items: &[KpItem], start: usize, config: BreakConfig) -> f64 {
    if !config.protrusion || !matches!(config.align, Align::Left | Align::Justify) {
        return 0.0;
    }
    let max_left = config.max_left_protrusion.max(0.0);
    if max_left <= 0.0 {
        return 0.0;
    }
    match items.get(start) {
        Some(KpItem::Box {
            payload: BoxPayload::Text { left_prot, .. },
            ..
        }) => left_prot.min(max_left),
        _ => 0.0,
    }
}

/// Returns the right protrusion in points of a line ending at break index `b`,
/// clamped to the available physical right margin.
pub(super) fn line_right_protrusion(
    items: &[KpItem],
    prefix: &Prefix,
    start: usize,
    b: usize,
    is_final: bool,
    config: BreakConfig,
) -> f64 {
    if !config.protrusion || is_final || !matches!(config.align, Align::Justify | Align::Right) {
        return 0.0;
    }
    let max_right = config.max_right_protrusion.max(0.0);
    if max_right <= 0.0 {
        return 0.0;
    }
    if let Some(KpItem::Penalty {
        insert_hyphen: Some(_),
        hyphen_right_prot,
        ..
    }) = items.get(b)
    {
        return hyphen_right_prot.min(max_right);
    }
    if let Some(idx) = prefix
        .prev_box
        .get(b.min(items.len()))
        .copied()
        .flatten()
        .filter(|&idx| idx >= start)
        && let Some(KpItem::Box {
            payload: BoxPayload::Text { right_prot, .. },
            ..
        }) = items.get(idx)
    {
        return right_prot.min(max_right);
    }
    0.0
}

/// Returns `true` when the final line `items[start..end]` of a multi-line CJK
/// paragraph contains only a single content character (ignoring punctuation and
/// trailing superscript note markers such as `件。¹`).
pub(super) fn is_cjk_widow_last_line(
    items: &[KpItem],
    start: usize,
    end: usize,
    base_size: f64,
) -> bool {
    let mut content_chars = 0usize;
    let mut saw_cjk_or_punct = false;
    for item in items.get(start..end).unwrap_or_default() {
        let KpItem::Box { width, payload, .. } = item else {
            continue;
        };
        match payload {
            BoxPayload::Text { text, .. } => {
                // Skip trailing tiny superscript footnote markers like `1` or `a`
                // after a CJK sentence stop (`件。¹`).
                if saw_cjk_or_punct
                    && *width < base_size * 0.72
                    && text.chars().all(|c| c.is_ascii_digit())
                {
                    continue;
                }
                for c in text.chars() {
                    if c.is_whitespace() {
                        continue;
                    }
                    let class = cjk::classify_char(c);
                    if class.is_fullwidth_punct() || c.is_ascii_punctuation() {
                        saw_cjk_or_punct = true;
                        continue;
                    }
                    saw_cjk_or_punct = true;
                    content_chars += 1;
                    if content_chars >= 2 {
                        return false;
                    }
                }
            }
            BoxPayload::Ruby(ruby) => {
                content_chars += ruby.base.chars().count().max(1);
                if content_chars >= 2 {
                    return false;
                }
            }
            BoxPayload::Image { .. } | BoxPayload::Math { .. } | BoxPayload::Checkbox(..) => {
                return false;
            }
        }
    }
    content_chars == 1
}

/// Maps an adjustment ratio `r` to its Knuth–Plass fitness class (`0..=3`).
pub(super) fn fitness_class(r: f64) -> u8 {
    if r < -0.5 {
        0
    } else if r <= 0.5 {
        1
    } else if r <= 1.0 {
        2
    } else {
        3
    }
}

/// Core Knuth–Plass dynamic-programming solver.
///
/// Returns the ordered list of break indices in `items` (ending with the
/// finishing forced break `items.len() - 1`), or `None` if no feasible break
/// sequence exists under `(allow_auto, max_r, emergency_stretch)` or if
/// `work_budget` is exhausted.
#[expect(
    clippy::too_many_arguments,
    reason = "Knuth-Plass DP pass needs items, prefix sums, config, mode, tolerances, and work budget"
)]
pub(super) fn solve_dp(
    items: &[KpItem],
    prefix: &Prefix,
    config: BreakConfig,
    has_cjk_items: bool,
    allow_auto: bool,
    max_r: f64,
    emergency_stretch: f64,
    work_budget: &mut usize,
) -> Option<Vec<usize>> {
    let first_start = prefix.next_box.first().copied().unwrap_or(items.len());
    if first_start >= items.len() {
        return None;
    }

    let mut nodes: Vec<Node> = Vec::with_capacity(items.len().min(1024) + 16);
    nodes.push(Node {
        pos: 0,
        next_start: first_start,
        start_w: prefix.w.get(first_start).copied().unwrap_or(0.0),
        start_y: prefix.y.get(first_start).copied().unwrap_or(0.0),
        start_z: prefix.z.get(first_start).copied().unwrap_or(0.0),
        start_exp: prefix.exp.get(first_start).copied().unwrap_or(0.0),
        next_left_prot: line_left_protrusion(items, first_start, config),
        fitness: 1,
        flagged: false,
        demerits: 0.0,
        prev: None,
        line_no: 0,
    });
    let mut active: Vec<usize> = vec![0];
    let mut next_active: Vec<usize> = Vec::new();
    let max_right_prot_slack = if config.protrusion {
        config.base_size.min(config.max_right_protrusion.max(0.0))
    } else {
        0.0
    };
    let allow_exp_stretch = !has_cjk_items && config.expansion && config.align == Align::Justify;
    let allow_exp_shrink = allow_exp_stretch;
    let ragged_slack_body = (3.0 * config.base_size).max(config.width * 0.25) + emergency_stretch;

    for b in 0..items.len() {
        let Some((pen_w, penalty, flagged)) = legal_break(items, b, allow_auto) else {
            continue;
        };

        let is_final = penalty <= NEG_INF_PENALTY;
        let b_w = prefix.w.get(b).copied().unwrap_or(0.0) + pen_w;
        let b_y = prefix.y.get(b).copied().unwrap_or(0.0);
        let b_z = prefix.z.get(b).copied().unwrap_or(0.0);
        let b_exp = prefix.exp.get(b).copied().unwrap_or(0.0);
        let all_active_started = active
            .last()
            .and_then(|&idx| nodes.get(idx))
            .is_some_and(|n| n.next_start <= b && n.next_start < items.len());
        // Best candidate predecessor for each of the 4 fitness classes.
        let mut best: [Option<(usize, f64)>; 4] = [None; 4];
        next_active.clear();

        for (pos_in_active, &a_idx) in active.iter().enumerate() {
            if *work_budget == 0 {
                return None;
            }
            *work_budget -= 1;

            let Some(&a) = nodes.get(a_idx) else {
                continue;
            };
            let start = a.next_start;
            if start >= items.len() || b < start {
                continue;
            }

            let actual_w = b_w - a.start_w;
            let y = b_y - a.start_y;
            let exp_w = b_exp - a.start_exp;
            let exp_budget_stretch = if allow_exp_stretch {
                MAX_EXPANSION * exp_w
            } else {
                0.0
            };

            // Monotonicity early-break: `active` is ordered by ascending
            // `next_start`, so `actual_w`, `y`, and `exp_w` are monotonically
            // non-increasing along `active`. Once a body line (`line_no > 0`)
            // cannot reach `config.width` even at `max_r`, every later active
            // node is also strictly too short and cannot be feasible or overfull.
            if !is_final && a.line_no > 0 && all_active_started {
                let max_stretch = if config.align == Align::Justify {
                    (y + exp_budget_stretch + emergency_stretch) * max_r
                } else {
                    ragged_slack_body * max_r
                };
                if actual_w + max_stretch < config.width - 0.01 {
                    next_active.extend_from_slice(active.at(pos_in_active..));
                    break;
                }
            }

            let z = b_z - a.start_z;
            let right_prot = line_right_protrusion(items, prefix, start, b, is_final, config);
            let line_w = if a.line_no == 0 && config.text_indent != 0.0 {
                (config.width - config.text_indent).max(1.0)
            } else {
                config.width
            };
            let left_prot = if a.line_no == 0 && config.text_indent > 0.0 {
                0.0
            } else {
                a.next_left_prot
            };
            let target_w = line_w + left_prot + right_prot;

            let exp_budget_shrink = if allow_exp_shrink {
                MAX_EXPANSION * exp_w
            } else {
                0.0
            };

            let fit = LineFit {
                actual_w,
                target_w,
                line_w,
                y,
                z,
                exp_budget_stretch,
                exp_budget_shrink,
            };
            let r = adjustment_ratio(fit, is_final, config, emergency_stretch);

            // Keep active node alive unless it is irreversibly overfull (even
            // allowing for right-margin protrusion at a future break) or we
            // hit a forced break.
            let shrink_allowance = if config.align == Align::Justify {
                z + exp_budget_shrink
            } else {
                0.0
            };
            let overfull_beyond_slack =
                actual_w - shrink_allowance > line_w + left_prot + max_right_prot_slack + 0.01;
            if !is_final && !overfull_beyond_slack {
                next_active.push(a_idx);
            }

            if r >= -1.0 && r <= max_r {
                let class = fitness_class(r);
                let cjk_widow = has_cjk_items
                    && is_final
                    && a.line_no > 0
                    && is_cjk_widow_last_line(items, start, b, config.base_size);
                let total = a.demerits + line_demerits(r, class, penalty, flagged, &a, cjk_widow);
                let slot = &mut best[usize::from(class)];
                if slot.is_none_or(|(_, prev_best)| total < prev_best) {
                    *slot = Some((a_idx, total));
                }
            }
        }

        // Insert up to 4 best nodes (one per fitness class) at break `b`.
        let line_start = line_start_after(items, prefix, config, b);
        push_best_nodes(&mut nodes, &mut next_active, best, b, flagged, line_start);

        std::mem::swap(&mut active, &mut next_active);
        if active.is_empty() {
            return None;
        }
    }

    best_path(&nodes, &active, items.len().saturating_sub(1))
}

fn legal_break(items: &[KpItem], b: usize, allow_auto: bool) -> Option<(f64, i32, bool)> {
    // Determine whether item `b` is a legal break point.
    match items[b] {
        KpItem::Box { .. } => None,
        KpItem::Glue { .. } => {
            // Legal break at glue only if immediately preceded by a box.
            if b == 0 || !matches!(items[b - 1], KpItem::Box { .. }) {
                return None;
            }
            Some((0.0, 0, false))
        }
        KpItem::Penalty {
            width,
            penalty,
            flagged,
            auto_hyphen,
            ..
        } => {
            if penalty >= INF_PENALTY || (auto_hyphen && !allow_auto) {
                return None;
            }
            Some((width, penalty, flagged))
        }
    }
}

#[derive(Clone, Copy)]
struct LineFit {
    actual_w: f64,
    target_w: f64,
    line_w: f64,
    y: f64,
    z: f64,
    exp_budget_stretch: f64,
    exp_budget_shrink: f64,
}

fn adjustment_ratio(
    fit: LineFit,
    is_final: bool,
    config: BreakConfig,
    emergency_stretch: f64,
) -> f64 {
    let LineFit {
        actual_w,
        target_w,
        line_w,
        y,
        z,
        exp_budget_stretch,
        exp_budget_shrink,
    } = fit;
    if is_final {
        // Final un-justified line is always rendered unshrunk/flush-left;
        // never accept a line wider than `target_w`.
        if actual_w <= target_w + 0.01 {
            0.0
        } else {
            -INF_RATIO
        }
    } else if config.align == Align::Justify {
        if actual_w < target_w {
            let avail_stretch = y + exp_budget_stretch + emergency_stretch;
            if avail_stretch > 1e-6 {
                (target_w - actual_w) / avail_stretch
            } else {
                INF_RATIO
            }
        } else if actual_w > target_w {
            let avail_shrink = z + exp_budget_shrink;
            if avail_shrink > 1e-6 {
                (target_w - actual_w) / avail_shrink
            } else {
                -INF_RATIO
            }
        } else {
            0.0
        }
    } else {
        // Ragged-right / center / right: never compress spaces past width;
        // penalize short lines smoothly via ragged slack.
        if actual_w > target_w + 0.01 {
            -INF_RATIO
        } else {
            let ragged_slack = (3.0 * config.base_size).max(line_w * 0.25) + emergency_stretch;
            (target_w - actual_w) / ragged_slack
        }
    }
}

fn line_demerits(r: f64, class: u8, penalty: i32, flagged: bool, a: &Node, cjk_widow: bool) -> f64 {
    let badness = (100.0 * r.abs().powi(3)).min(10_000.0);
    let pen = f64::from(penalty);
    let mut demerits = if penalty >= 0 {
        (LINE_PENALTY + badness + pen).powi(2)
    } else if penalty > NEG_INF_PENALTY {
        (LINE_PENALTY + badness).powi(2) - pen * pen
    } else {
        (LINE_PENALTY + badness).powi(2)
    };
    if a.flagged && flagged {
        demerits += FLAGGED_DEMERITS;
    }
    if a.line_no > 0 && (i32::from(a.fitness) - i32::from(class)).abs() > 1 {
        demerits += FITNESS_DEMERITS;
    }
    if cjk_widow {
        // JLReq §3.9 / CLReq §3.4.3: strongly discourage leaving a
        // lone single CJK character (+ punctuation/note marker) on
        // the final line of a multi-line paragraph.
        demerits += 200_000.0;
    }
    demerits
}

#[derive(Clone, Copy)]
struct LineStart {
    next_start: usize,
    w: f64,
    y: f64,
    z: f64,
    exp: f64,
    left_prot: f64,
}

fn line_start_after(items: &[KpItem], prefix: &Prefix, config: BreakConfig, b: usize) -> LineStart {
    let next_start = prefix
        .next_box
        .get((b + 1).min(items.len()))
        .copied()
        .unwrap_or(items.len());
    LineStart {
        next_start,
        w: prefix.w.get(next_start).copied().unwrap_or(0.0),
        y: prefix.y.get(next_start).copied().unwrap_or(0.0),
        z: prefix.z.get(next_start).copied().unwrap_or(0.0),
        exp: prefix.exp.get(next_start).copied().unwrap_or(0.0),
        left_prot: line_left_protrusion(items, next_start, config),
    }
}

fn push_best_nodes(
    nodes: &mut Vec<Node>,
    next_active: &mut Vec<usize>,
    best: [Option<(usize, f64)>; 4],
    b: usize,
    flagged: bool,
    line_start: LineStart,
) {
    for (class, candidate) in best.into_iter().enumerate() {
        if let Some((prev_idx, total_demerits)) = candidate {
            let new_idx = nodes.len();
            let prev_line_no = nodes.get(prev_idx).map_or(0, |n| n.line_no);
            nodes.push(Node {
                pos: b,
                next_start: line_start.next_start,
                start_w: line_start.w,
                start_y: line_start.y,
                start_z: line_start.z,
                start_exp: line_start.exp,
                next_left_prot: line_start.left_prot,
                fitness: class as u8,
                flagged,
                demerits: total_demerits,
                prev: Some(prev_idx),
                line_no: prev_line_no + 1,
            });
            next_active.push(new_idx);
        }
    }
}

fn best_path(nodes: &[Node], active: &[usize], final_pos: usize) -> Option<Vec<usize>> {
    let best_end = active
        .iter()
        .copied()
        .filter(|&idx| nodes.get(idx).is_some_and(|n| n.pos == final_pos))
        .min_by(|&a, &b| {
            let da = nodes.get(a).map_or(f64::INFINITY, |n| n.demerits);
            let db = nodes.get(b).map_or(f64::INFINITY, |n| n.demerits);
            da.total_cmp(&db)
        })?;

    let mut breaks = Vec::new();
    let mut cur = Some(best_end);
    while let Some(idx) = cur {
        let Some(&node) = nodes.get(idx) else {
            break;
        };
        if node.line_no > 0 {
            breaks.push(node.pos);
        }
        cur = node.prev;
    }
    breaks.reverse();
    Some(breaks)
}
