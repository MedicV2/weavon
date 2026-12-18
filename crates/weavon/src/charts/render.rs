//! Pure-Rust vector SVG renderer for native data charts (`bar`, `line`, `scatter`, `area`).
//!
//! Emits clean, deterministic, self-contained `<svg>` documents with nice
//! 1/2/5×10^k tick scaling, a colorblind-friendly palette, legends, axis labels,
//! gridlines, and negative-value baselines that render identically in HTML and
//! in embedded PDF via `weavon-vector`.

use super::{ChartKind, ResolvedChart};
use crate::diagrams::svg::{
    FONT_SIZE, push_attr_num, push_attr_str, push_esc, push_num, push_svg_header, text_width,
};
use crate::util::push_parts;

/// Colorblind-friendly Okabe-Ito-inspired palette.
const PALETTE: &str = "#0072B2#E69F00#009E73#D55E00#CC79A7#56B4E9#8C564B#332288";

const TICK_FONT: f64 = 11.5;
const AXIS_TITLE_FONT: f64 = 12.5;
const LEGEND_FONT: f64 = 12.0;
const TITLE_FONT: f64 = 16.0;

struct AxisScale {
    min: f64,
    max: f64,
    step: f64,
    ticks: Vec<f64>,
}

/// Computes auto-scaled "nice" tick values with step in `{1, 2, 5} * 10^k`.
fn compute_nice_scale(
    raw_min: f64,
    raw_max: f64,
    target_ticks: usize,
    anchor_zero: bool,
) -> crate::StrResult<AxisScale> {
    if !raw_min.is_finite() || !raw_max.is_finite() {
        return Err("the chart has non-finite numeric values".to_owned().into());
    }
    let mut lo = raw_min;
    let mut hi = raw_max;
    if anchor_zero {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    let initial_span = hi - lo;
    if !initial_span.is_finite() {
        return Err("the chart data range exceeds finite numeric bounds"
            .to_owned()
            .into());
    }
    let equal_tol = 1e-12 * lo.abs().max(hi.abs());
    if initial_span <= equal_tol {
        let delta = if lo.abs() < 1e-12 {
            1.0
        } else {
            lo.abs() * 0.2
        };
        if anchor_zero && lo >= 0.0 {
            lo = 0.0;
            hi = if raw_max == 0.0 { 1.0 } else { raw_max + delta };
        } else if anchor_zero && hi <= 0.0 {
            lo = if raw_min == 0.0 {
                -1.0
            } else {
                raw_min - delta
            };
            hi = 0.0;
        } else {
            lo -= delta;
            hi += delta;
        }
    } else if !anchor_zero {
        let pad = initial_span * 0.05;
        lo -= pad;
        hi += pad;
    }

    let range = hi - lo;
    if !lo.is_finite() || !hi.is_finite() || !range.is_finite() || range <= 0.0 {
        return Err("the chart data range exceeds finite numeric bounds"
            .to_owned()
            .into());
    }
    let step = nice_step(range / target_ticks.max(2) as f64);
    if !step.is_finite() || step <= 0.0 {
        return Err("the chart data range exceeds finite numeric bounds"
            .to_owned()
            .into());
    }
    let tick_min = (lo / step).floor() * step;
    let tick_max = (hi / step).ceil() * step;
    let tick_span = tick_max - tick_min;
    if !tick_min.is_finite() || !tick_max.is_finite() || !tick_span.is_finite() || tick_span <= 0.0
    {
        return Err("the chart data range exceeds finite numeric bounds"
            .to_owned()
            .into());
    }

    let mut ticks = Vec::new();
    let mut cur = tick_min;
    let mut guard = 0usize;
    while cur <= tick_max + step * 0.25 && guard < 16 {
        let cleaned = if cur.abs() < step * 1e-6 { 0.0 } else { cur };
        ticks.push(cleaned);
        let next = cur + step;
        if !next.is_finite() || next <= cur {
            break;
        }
        cur = next;
        guard += 1;
    }
    if ticks.len() < 2 {
        ticks = vec![tick_min, tick_max];
    }
    Ok(AxisScale {
        min: tick_min,
        max: tick_max,
        step,
        ticks,
    })
}

/// Rounds `rough` up to a nice interval in `{1, 2, 5} * 10^k`.
pub(crate) fn nice_step(rough: f64) -> f64 {
    if !rough.is_finite() || rough <= 0.0 {
        return 1.0;
    }
    let exp = rough.log10().floor();
    let base = 10.0_f64.powf(exp);
    let frac = rough / base;
    let nice = if frac <= 1.0 {
        1.0
    } else if frac <= 2.0 {
        2.0
    } else if frac <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * base
}

fn format_tick(val: f64, step: f64) -> String {
    if !val.is_finite() || val == 0.0 || val.abs() < step * 1e-6 {
        return "0".to_owned();
    }
    let abs = val.abs();
    if abs >= 1e12 {
        return format_sci(val, step);
    }
    if abs >= 1_000_000_000.0 && step >= 100_000_000.0 {
        return format_suffix(val / 1_000_000_000.0, "B");
    }
    if abs >= 1_000_000.0 && step >= 100_000.0 {
        return format_suffix(val / 1_000_000.0, "M");
    }
    if abs >= 10_000.0 && step >= 100.0 {
        return format_suffix(val / 1_000.0, "k");
    }
    if abs < 1e-4 {
        return format_sci(val, step);
    }
    let decimals = if step >= 1.0 {
        0usize
    } else {
        ((-step.log10()).ceil().max(0.0) as usize).min(12)
    };
    let s = format!("{val:.decimals$}");
    if decimals > 0 {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed.is_empty() || trimmed == "-0" {
            "0".to_owned()
        } else {
            trimmed.to_owned()
        }
    } else {
        s
    }
}

fn format_sci(val: f64, step: f64) -> String {
    let exp = val.abs().log10().floor();
    let step_exp = if step > 0.0 && step.is_finite() {
        step.log10().floor()
    } else {
        exp
    };
    let prec = ((exp - step_exp).max(0.0) as usize).min(6);
    let raw = format!("{val:.prec$e}");
    if let Some((mantissa, exponent)) = raw.split_once('e') {
        let trimmed = if mantissa.contains('.') {
            mantissa.trim_end_matches('0').trim_end_matches('.')
        } else {
            mantissa
        };
        weavon_ast::join_text!(trimmed, "e", exponent)
    } else {
        raw
    }
}

fn format_suffix(scaled: f64, suffix: &str) -> String {
    let s = format!("{scaled:.1}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    weavon_ast::join_text!(trimmed, suffix)
}

fn series_color(idx: usize, custom: Option<&str>) -> &str {
    custom.unwrap_or_else(|| {
        let off = (idx % 8) * 7;
        PALETTE.get(off..off + 7).unwrap_or("#0072B2")
    })
}

/// Renders a [`ResolvedChart`] into a standalone, deterministic SVG string.
pub(crate) fn render_chart(chart: &ResolvedChart) -> crate::StrResult<String> {
    let frame = measure_chart(chart)?;
    let width = chart.width;
    let height = chart.height;

    let aria = chart.title.as_deref().unwrap_or(match chart.kind {
        ChartKind::Bar => "Bar chart",
        ChartKind::Line => "Line chart",
        ChartKind::Scatter => "Scatter plot",
        ChartKind::Area => "Area chart",
    });

    let mut out = String::with_capacity(4096);
    push_svg_header(&mut out, 0.0, 0.0, width, height, aria, None);
    // Clean white backdrop.
    out.push_str("<rect x=\"0\" y=\"0\"");
    push_attr_num(&mut out, "width", width);
    push_attr_num(&mut out, "height", height);
    out.push_str(" fill=\"#ffffff\"/>\n");

    // Title.
    if let Some(title) = &chart.title {
        svg_text(
            &mut out,
            width / 2.0,
            18.0 + 11.0,
            "middle",
            TITLE_FONT,
            true,
            "#0f172a",
            title,
        );
    }

    draw_legend(&mut out, chart, &frame);
    draw_y_grid(&mut out, chart, &frame);
    draw_x_grid(&mut out, chart, &frame);
    // Plot data series.
    match chart.kind {
        ChartKind::Bar => draw_bar_series(&mut out, chart, &frame),
        ChartKind::Line | ChartKind::Area => draw_line_series(&mut out, chart, &frame),
        ChartKind::Scatter => draw_scatter_series(&mut out, chart, &frame)?,
    }
    draw_axes(&mut out, chart, &frame);

    out.push_str("</svg>");
    Ok(out)
}

struct ChartFrame {
    y_scale: AxisScale,
    x_scale: Option<AxisScale>,
    y_tick_labels: Vec<String>,
    legend_rows: Vec<Vec<LegendItem>>,
    title_h: f64,
    tick_scale: f64,
    plot_x: f64,
    plot_y: f64,
    plot_w: f64,
    plot_h: f64,
    zero_y: f64,
}

impl ChartFrame {
    fn map_y(&self, v: f64) -> f64 {
        let y_span = self.y_scale.max - self.y_scale.min;
        self.plot_y + self.plot_h - ((v - self.y_scale.min) / y_span) * self.plot_h
    }
}

fn measure_chart(chart: &ResolvedChart) -> crate::StrResult<ChartFrame> {
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    for s in &chart.series {
        for &(x, y) in &s.points {
            if x.is_finite() && y.is_finite() {
                x_min = x_min.min(x);
                x_max = x_max.max(x);
                y_min = y_min.min(y);
                y_max = y_max.max(y);
            }
        }
    }
    if !y_min.is_finite() || !y_max.is_finite() {
        return Err("the chart has no finite numeric values".to_owned().into());
    }

    let anchor_zero = matches!(chart.kind, ChartKind::Bar | ChartKind::Area);
    let y_scale = compute_nice_scale(y_min, y_max, 5, anchor_zero)?;
    let categorical_x = chart.kind == ChartKind::Bar || !chart.labels.is_empty();
    let x_scale = if categorical_x {
        None
    } else {
        Some(compute_nice_scale(x_min, x_max, 6, false)?)
    };

    let width = chart.width;
    let height = chart.height;
    let tick_scale = TICK_FONT / FONT_SIZE;

    // Measure widest Y tick label for left margin.
    let y_tick_labels: Vec<String> = y_scale
        .ticks
        .iter()
        .map(|&v| format_tick(v, y_scale.step))
        .collect();
    let max_y_tick_w = y_tick_labels
        .iter()
        .map(|s| text_width(s) * tick_scale)
        .fold(28.0_f64, f64::max);

    let show_legend = chart.show_legend.unwrap_or(chart.series.len() >= 2);

    // Lay out legend items into wrapped rows.
    let legend_rows = if show_legend && !chart.series.is_empty() {
        layout_legend_rows(&chart.series, (width - 48.0).max(160.0))
    } else {
        Vec::new()
    };

    let title_h = if chart.title.is_some() { 30.0 } else { 0.0 };
    let legend_h = if legend_rows.is_empty() {
        0.0
    } else {
        legend_rows.len() as f64 * 22.0 + 8.0
    };
    let margin_top = 18.0 + title_h + legend_h;
    let y_title_w = if chart.y_label.is_some() { 22.0 } else { 0.0 };
    let margin_left = (16.0 + y_title_w + max_y_tick_w + 10.0).min(width * 0.35);
    let margin_right = 24.0;
    let x_title_h = if chart.x_label.is_some() { 22.0 } else { 0.0 };
    let margin_bottom = 16.0 + 22.0 + x_title_h;

    let plot_x = margin_left;
    let plot_y = margin_top;
    let plot_w = (width - margin_left - margin_right).max(80.0);
    let plot_h = (height - margin_top - margin_bottom).max(60.0);

    let mut frame = ChartFrame {
        y_scale,
        x_scale,
        y_tick_labels,
        legend_rows,
        title_h,
        tick_scale,
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        zero_y: 0.0,
    };
    frame.zero_y = frame.map_y(0.0_f64.clamp(frame.y_scale.min, frame.y_scale.max));
    Ok(frame)
}

#[inline(never)]
fn svg_line(out: &mut String, x1: f64, y1: f64, x2: f64, y2: f64, stroke: &str, sw: &str) {
    out.push_str("<line");
    push_attr_num(out, "x1", x1);
    push_attr_num(out, "y1", y1);
    push_attr_num(out, "x2", x2);
    push_attr_num(out, "y2", y2);
    push_attr_str(out, "stroke", stroke);
    push_attr_str(out, "stroke-width", sw);
    out.push_str("/>\n");
}

#[inline(never)]
#[allow(
    clippy::too_many_arguments,
    reason = "each SVG text attribute is a separate argument"
)]
fn svg_text(
    out: &mut String,
    x: f64,
    y: f64,
    anchor: &str,
    size: f64,
    bold: bool,
    fill: &str,
    text: &str,
) {
    out.push_str("<text");
    push_attr_num(out, "x", x);
    push_attr_num(out, "y", y);
    push_attr_str(out, "text-anchor", anchor);
    out.push_str(" dominant-baseline=\"central\"");
    push_attr_num(out, "font-size", size);
    if bold {
        out.push_str(" font-weight=\"bold\"");
    }
    push_attr_str(out, "fill", fill);
    out.push('>');
    push_esc(out, text);
    out.push_str("</text>\n");
}

#[inline(never)]
fn svg_circle(out: &mut String, cx: f64, cy: f64, r: &str, tail: &[&str]) {
    out.push_str("<circle");
    push_attr_num(out, "cx", cx);
    push_attr_num(out, "cy", cy);
    push_attr_str(out, "r", r);
    push_parts(out, tail);
    out.push_str("/>\n");
}

#[inline(never)]
fn push_path_pt(d: &mut String, prefix: &str, px: f64, py: f64) {
    d.push_str(prefix);
    push_num(d, px);
    d.push(' ');
    push_num(d, py);
}

fn draw_legend(out: &mut String, chart: &ResolvedChart, frame: &ChartFrame) {
    let width = chart.width;
    let legend_rows = &frame.legend_rows;
    let title_h = frame.title_h;
    if !legend_rows.is_empty() {
        let legend_top = 18.0 + title_h + 4.0;
        for (row_idx, row) in legend_rows.iter().enumerate() {
            let row_w: f64 = row.iter().map(|item| item.width).sum::<f64>()
                + row.len().saturating_sub(1) as f64 * 16.0;
            let mut cur_x = (width - row_w) / 2.0;
            let cy = legend_top + row_idx as f64 * 22.0 + 9.0;
            for item in row {
                let Some(series) = chart.series.get(item.series_idx) else {
                    continue;
                };
                let color = series_color(item.series_idx, series.color.as_deref());
                match chart.kind {
                    ChartKind::Line => {
                        svg_line(out, cur_x, cy, cur_x + 14.0, cy, color, "2.4");
                        svg_circle(out, cur_x + 7.0, cy, "3", &[" fill=\"", color, "\""]);
                    }
                    ChartKind::Scatter => {
                        svg_circle(
                            out,
                            cur_x + 6.0,
                            cy,
                            "4",
                            &[
                                " fill=\"",
                                color,
                                "\" fill-opacity=\"0.8\" stroke=\"",
                                color,
                                "\" stroke-width=\"1\"",
                            ],
                        );
                    }
                    ChartKind::Bar | ChartKind::Area => {
                        out.push_str("<rect");
                        push_attr_num(out, "x", cur_x);
                        push_attr_num(out, "y", cy - 6.0);
                        push_parts(
                            out,
                            &[
                                " width=\"12\" height=\"12\" rx=\"2\" fill=\"",
                                color,
                                "\"/>\n",
                            ],
                        );
                    }
                }
                svg_text(
                    out,
                    cur_x + 18.0,
                    cy,
                    "start",
                    LEGEND_FONT,
                    false,
                    "#334155",
                    &series.name,
                );
                cur_x += item.width + 16.0;
            }
        }
    }
}

fn draw_y_grid(out: &mut String, chart: &ResolvedChart, frame: &ChartFrame) {
    let y_scale = &frame.y_scale;
    let &ChartFrame { plot_x, plot_w, .. } = frame;
    for (idx, &tick_val) in y_scale.ticks.iter().enumerate() {
        let py = frame.map_y(tick_val);
        if chart.show_grid {
            let is_zero = tick_val.abs() < y_scale.step * 1e-6;
            let zero_axis = is_zero && y_scale.min < 0.0 && y_scale.max > 0.0;
            svg_line(
                out,
                plot_x,
                py,
                plot_x + plot_w,
                py,
                if zero_axis { "#64748b" } else { "#e2e8f0" },
                if zero_axis { "1.2" } else { "1" },
            );
        }
        svg_line(out, plot_x - 4.0, py, plot_x, py, "#64748b", "1");
        svg_text(
            out,
            plot_x - 8.0,
            py,
            "end",
            TICK_FONT,
            false,
            "#475569",
            frame.y_tick_labels.get(idx).map_or("", String::as_str),
        );
    }
}

fn draw_x_grid(out: &mut String, chart: &ResolvedChart, frame: &ChartFrame) {
    let &ChartFrame {
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        tick_scale,
        ..
    } = frame;
    if let Some(xs) = &frame.x_scale {
        let x_span = xs.max - xs.min;
        let map_x = |v: f64| plot_x + ((v - xs.min) / x_span) * plot_w;
        for &tick_val in &xs.ticks {
            let px = map_x(tick_val);
            if chart.show_grid {
                svg_line(out, px, plot_y, px, plot_y + plot_h, "#e2e8f0", "1");
            }
            svg_line(
                out,
                px,
                plot_y + plot_h,
                px,
                plot_y + plot_h + 4.0,
                "#64748b",
                "1",
            );
            let lbl = format_tick(tick_val, xs.step);
            svg_text(
                out,
                px,
                plot_y + plot_h + 14.0,
                "middle",
                TICK_FONT,
                false,
                "#475569",
                &lbl,
            );
        }
    } else {
        let cat_count = chart.labels.len().max(
            chart
                .series
                .iter()
                .map(|s| s.points.len())
                .max()
                .unwrap_or(1),
        );
        let max_lbl_w = chart
            .labels
            .iter()
            .map(|l| text_width(l) * tick_scale)
            .fold(24.0_f64, f64::max);
        let max_fit = ((plot_w / (max_lbl_w + 10.0)).floor() as usize).max(1);
        let stride = cat_count.div_ceil(max_fit).max(1);
        for i in (0..cat_count).step_by(stride) {
            let px = cat_x(chart.kind, i, cat_count, plot_x, plot_w);
            svg_line(
                out,
                px,
                plot_y + plot_h,
                px,
                plot_y + plot_h + 4.0,
                "#64748b",
                "1",
            );
            let lbl = chart
                .labels
                .get(i)
                .cloned()
                .unwrap_or_else(|| (i + 1).to_string());
            svg_text(
                out,
                px,
                plot_y + plot_h + 14.0,
                "middle",
                TICK_FONT,
                false,
                "#475569",
                &lbl,
            );
        }
    }
}

fn draw_bar_series(out: &mut String, chart: &ResolvedChart, frame: &ChartFrame) {
    let &ChartFrame {
        plot_x,
        plot_w,
        zero_y,
        ..
    } = frame;
    let cat_count = chart
        .labels
        .len()
        .max(
            chart
                .series
                .iter()
                .map(|s| s.points.len())
                .max()
                .unwrap_or(1),
        )
        .max(1);
    let s_count = chart.series.len().max(1);
    let slot_w = plot_w / cat_count as f64;
    let group_w = slot_w * 0.72;
    let gap = if s_count > 1 {
        (group_w * 0.08 / (s_count - 1) as f64).min(4.0)
    } else {
        0.0
    };
    let bar_w = ((group_w - gap * (s_count - 1) as f64) / s_count as f64).max(2.0);
    for (s_idx, s) in chart.series.iter().enumerate() {
        let color = series_color(s_idx, s.color.as_deref());
        let use_slot_x = s.points.iter().all(|&(cat_f, _)| {
            cat_f.is_finite()
                && cat_f >= -1e-6
                && (cat_f - cat_f.round()).abs() < 1e-6
                && (cat_f.round() as usize) < cat_count
        });
        for (pt_idx, &(cat_f, y_val)) in s.points.iter().enumerate() {
            if !y_val.is_finite() {
                continue;
            }
            let cat_i = if use_slot_x {
                cat_f.round() as usize
            } else {
                pt_idx.min(cat_count - 1)
            };
            let group_left = plot_x + (cat_i as f64 + 0.5) * slot_w - group_w / 2.0;
            let bx = group_left + s_idx as f64 * (bar_w + gap);
            let py = frame.map_y(y_val);
            let (by, bh) = if py <= zero_y {
                (py, (zero_y - py).max(1.0))
            } else {
                (zero_y, (py - zero_y).max(1.0))
            };
            let rx = if bar_w >= 6.0 && bh >= 4.0 {
                " rx=\"2\""
            } else {
                ""
            };
            out.push_str("<rect");
            push_attr_num(out, "x", bx);
            push_attr_num(out, "y", by);
            push_attr_num(out, "width", bar_w);
            push_attr_num(out, "height", bh);
            push_parts(out, &[rx, " fill=\"", color, "\"/>\n"]);
        }
    }
}

fn draw_line_series(out: &mut String, chart: &ResolvedChart, frame: &ChartFrame) {
    let &ChartFrame {
        plot_x,
        plot_w,
        zero_y,
        ..
    } = frame;
    let cat_count = chart
        .labels
        .len()
        .max(
            chart
                .series
                .iter()
                .map(|s| s.points.len())
                .max()
                .unwrap_or(1),
        )
        .max(1);
    for (s_idx, s) in chart.series.iter().enumerate() {
        let color = series_color(s_idx, s.color.as_deref());
        let use_slot_x = s.points.iter().all(|&(cat_f, _)| {
            cat_f.is_finite()
                && cat_f >= -1e-6
                && (cat_f - cat_f.round()).abs() < 1e-6
                && (cat_f.round() as usize) < cat_count
        });
        let pts: Vec<(f64, f64)> = s
            .points
            .iter()
            .enumerate()
            .filter_map(|(pt_idx, &(x, y))| {
                if !x.is_finite() || !y.is_finite() {
                    return None;
                }
                let px = if let Some(xs) = &frame.x_scale {
                    let x_span = xs.max - xs.min;
                    plot_x + ((x - xs.min) / x_span) * plot_w
                } else {
                    let cat_i = if use_slot_x {
                        x.round() as usize
                    } else {
                        pt_idx.min(cat_count - 1)
                    };
                    cat_x(chart.kind, cat_i, cat_count, plot_x, plot_w)
                };
                Some((px, frame.map_y(y)))
            })
            .collect();
        if pts.is_empty() {
            continue;
        }
        if chart.kind == ChartKind::Area
            && pts.len() >= 2
            && let (Some(&first), Some(&last)) = (pts.first(), pts.last())
        {
            let mut area_d = String::new();
            push_path_pt(&mut area_d, "M", first.0, zero_y);
            for &(px, py) in &pts {
                push_path_pt(&mut area_d, " L", px, py);
            }
            push_path_pt(&mut area_d, " L", last.0, zero_y);
            area_d.push_str(" Z");
            push_parts(
                out,
                &[
                    "<path d=\"",
                    &area_d,
                    "\" fill=\"",
                    color,
                    "\" fill-opacity=\"0.22\" stroke=\"none\"/>\n",
                ],
            );
        }
        if pts.len() >= 2 {
            let mut d = String::new();
            for (i, &(px, py)) in pts.iter().enumerate() {
                push_path_pt(&mut d, if i == 0 { "M" } else { " L" }, px, py);
            }
            push_parts(
                out,
                &[
                    "<path d=\"",
                    &d,
                    "\" fill=\"none\" stroke=\"",
                    color,
                    "\" stroke-width=\"2.2\"/>\n",
                ],
            );
        }
        let marker_cap = if chart.kind == ChartKind::Area {
            40
        } else {
            60
        };
        if pts.len() <= marker_cap {
            for &(px, py) in &pts {
                svg_circle(
                    out,
                    px,
                    py,
                    "3.5",
                    &[
                        " fill=\"",
                        color,
                        "\" stroke=\"#ffffff\" stroke-width=\"1.2\"",
                    ],
                );
            }
        }
    }
}

fn draw_scatter_series(
    out: &mut String,
    chart: &ResolvedChart,
    frame: &ChartFrame,
) -> crate::StrResult<()> {
    let &ChartFrame { plot_x, plot_w, .. } = frame;
    let Some(xs) = &frame.x_scale else {
        return Err("scatter chart requires numeric x axis".to_owned().into());
    };
    let x_span = xs.max - xs.min;
    for (s_idx, s) in chart.series.iter().enumerate() {
        let color = series_color(s_idx, s.color.as_deref());
        for &(x, y) in &s.points {
            if !x.is_finite() || !y.is_finite() {
                continue;
            }
            let px = plot_x + ((x - xs.min) / x_span) * plot_w;
            let py = frame.map_y(y);
            svg_circle(
                out,
                px,
                py,
                "4.5",
                &[
                    " fill=\"",
                    color,
                    "\" fill-opacity=\"0.78\" stroke=\"",
                    color,
                    "\" stroke-width=\"1.2\"",
                ],
            );
        }
    }
    Ok(())
}

fn draw_axes(out: &mut String, chart: &ResolvedChart, frame: &ChartFrame) {
    let height = chart.height;
    let &ChartFrame {
        plot_x,
        plot_y,
        plot_w,
        plot_h,
        ..
    } = frame;
    svg_line(
        out,
        plot_x,
        plot_y,
        plot_x,
        plot_y + plot_h,
        "#334155",
        "1.2",
    );
    svg_line(
        out,
        plot_x,
        plot_y + plot_h,
        plot_x + plot_w,
        plot_y + plot_h,
        "#334155",
        "1.2",
    );

    // Axis titles.
    if let Some(xl) = &chart.x_label {
        svg_text(
            out,
            plot_x + plot_w / 2.0,
            height - 14.0,
            "middle",
            AXIS_TITLE_FONT,
            true,
            "#334155",
            xl,
        );
    }
    if let Some(yl) = &chart.y_label {
        let cx = 16.0;
        let cy = plot_y + plot_h / 2.0;
        out.push_str("<text");
        push_attr_num(out, "x", cx);
        push_attr_num(out, "y", cy);
        out.push_str(" text-anchor=\"middle\" dominant-baseline=\"central\"");
        push_attr_num(out, "font-size", AXIS_TITLE_FONT);
        out.push_str(" font-weight=\"bold\" fill=\"#334155\" transform=\"rotate(-90 ");
        push_num(out, cx);
        out.push(' ');
        push_num(out, cy);
        out.push_str(")\">");
        push_esc(out, yl);
        out.push_str("</text>\n");
    }
}

fn cat_x(kind: ChartKind, idx: usize, count: usize, plot_x: f64, plot_w: f64) -> f64 {
    if kind == ChartKind::Bar || count <= 1 {
        let slot_w = plot_w / count.max(1) as f64;
        plot_x + (idx as f64 + 0.5) * slot_w
    } else {
        plot_x + (idx as f64 / (count - 1) as f64) * plot_w
    }
}

struct LegendItem {
    series_idx: usize,
    width: f64,
}

fn layout_legend_rows(series: &[super::Series], max_row_w: f64) -> Vec<Vec<LegendItem>> {
    let scale = LEGEND_FONT / FONT_SIZE;
    let mut rows: Vec<Vec<LegendItem>> = Vec::new();
    let mut cur_row: Vec<LegendItem> = Vec::new();
    let mut cur_w = 0.0_f64;

    for (idx, s) in series.iter().enumerate() {
        let item_w = 18.0 + text_width(&s.name) * scale;
        let next_w = if cur_row.is_empty() {
            item_w
        } else {
            cur_w + 16.0 + item_w
        };
        if !cur_row.is_empty() && next_w > max_row_w {
            rows.push(cur_row);
            cur_row = Vec::new();
            cur_w = 0.0;
        }
        cur_w = if cur_row.is_empty() {
            item_w
        } else {
            cur_w + 16.0 + item_w
        };
        cur_row.push(LegendItem {
            series_idx: idx,
            width: item_w,
        });
    }
    if !cur_row.is_empty() {
        rows.push(cur_row);
    }
    rows
}
