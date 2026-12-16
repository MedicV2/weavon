use super::*;

#[inline(never)]
pub(super) fn fill(out: &mut String, [r, g, b]: Rgb, x: f64, y: f64, w: f64, h: f64) {
    super::super::pdf::push_pdf_op_sp(out, &[r, g, b], "rg");
    super::super::pdf::push_pdf_op(out, &[x, y, w, h], "re f");
}

pub(super) fn stroke_rect(out: &mut String, color: Rgb, x: f64, y: f64, w: f64, h: f64) {
    stroke_rect_width(out, color, 0.5, x, y, w, h);
}

#[inline(never)]
pub(super) fn stroke_rect_width(
    out: &mut String,
    [r, g, b]: Rgb,
    width: f64,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) {
    super::super::pdf::push_pdf_op_sp(out, &[r, g, b], "RG");
    super::super::pdf::push_pdf_op_sp(out, &[width], "w");
    super::super::pdf::push_pdf_op(out, &[x, y, w, h], "re S");
}

#[expect(
    clippy::too_many_arguments,
    reason = "cell border helper takes box geometry and top/bottom flags"
)]
#[inline(never)]
pub(super) fn stroke_cell_edges(
    out: &mut String,
    [r, g, b]: Rgb,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    top: bool,
    bottom: bool,
) {
    let x2 = x + w;
    let y2 = y + h;
    super::super::pdf::push_pdf_op_sp(out, &[r, g, b], "RG 0.5 w");
    super::super::pdf::push_pdf_op_sp(out, &[x, y], "m");
    super::super::pdf::push_pdf_op_sp(out, &[x, y2], "l");
    super::super::pdf::push_pdf_op_sp(out, &[x2, y], "m");
    super::super::pdf::push_pdf_op_sp(out, &[x2, y2], "l");
    if top {
        super::super::pdf::push_pdf_op_sp(out, &[x, y2], "m");
        super::super::pdf::push_pdf_op_sp(out, &[x2, y2], "l");
    }
    if bottom {
        super::super::pdf::push_pdf_op_sp(out, &[x, y], "m");
        super::super::pdf::push_pdf_op_sp(out, &[x2, y], "l");
    }
    out.push_str("S\n");
}

/// Strokes the Word borders `edges` of a box at `[x, y, w, h]`, with square
/// line ends so that the corners close. `top` and `bottom` say whether to
/// draw those two borders.
pub(super) fn stroke_edges(
    out: &mut String,
    edges: &[Option<Edge>; 4],
    [x, y, w, h]: [f64; 4],
    top: bool,
    bottom: bool,
) {
    let (x2, y2) = (x + w, y + h);
    let lines = [
        (top, [x, y2, x2, y2]),
        (true, [x2, y2, x2, y]),
        (bottom, [x, y, x2, y]),
        (true, [x, y, x, y2]),
    ];
    let mut drawn = edges
        .iter()
        .zip(lines)
        .filter_map(|(edge, (draw, line))| Some((edge.as_ref().filter(|_| draw)?, line)))
        .peekable();
    if drawn.peek().is_none() {
        return;
    }
    out.push_str("q 2 J\n");
    for (edge, [x1, y1, x2, y2]) in drawn {
        super::super::pdf::push_pdf_op_sp(out, &edge.color, "RG");
        super::super::pdf::push_pdf_op_sp(out, &[edge.width], "w");
        super::super::pdf::push_pdf_op_sp(out, &[x1, y1], "m");
        super::super::pdf::push_pdf_op(out, &[x2, y2], "l S");
    }
    out.push_str("Q\n");
}

#[inline(never)]
pub(super) fn rounded_rect_path(out: &mut String, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.552_284_749_8 * r;
    let x1 = x + w;
    let y1 = y + h;
    super::super::pdf::push_pdf_op_sp(out, &[x + r, y], "m");
    super::super::pdf::push_pdf_op_sp(out, &[x1 - r, y], "l");
    super::super::pdf::push_pdf_op_sp(out, &[x1 - r + k, y, x1, y + r - k, x1, y + r], "c");
    super::super::pdf::push_pdf_op_sp(out, &[x1, y1 - r], "l");
    super::super::pdf::push_pdf_op_sp(out, &[x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1], "c");
    super::super::pdf::push_pdf_op_sp(out, &[x + r, y1], "l");
    super::super::pdf::push_pdf_op_sp(out, &[x + r - k, y1, x, y1 - r + k, x, y1 - r], "c");
    super::super::pdf::push_pdf_op_sp(out, &[x, y + r], "l");
    super::super::pdf::push_pdf_op_sp(out, &[x, y + r - k, x + r - k, y, x + r, y], "c");
    out.push('h');
}

pub(super) fn fill_rounded_rect(
    out: &mut String,
    [r, g, b]: Rgb,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
) {
    super::super::pdf::push_pdf_op_sp(out, &[r, g, b], "rg");
    rounded_rect_path(out, x, y, w, h, radius);
    out.push_str(" f\n");
}

#[expect(
    clippy::too_many_arguments,
    reason = "rounded rect stroke needs color, width, box and radius"
)]
pub(super) fn stroke_rounded_rect(
    out: &mut String,
    [r, g, b]: Rgb,
    width: f64,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
) {
    super::super::pdf::push_pdf_op_sp(out, &[r, g, b], "RG");
    super::super::pdf::push_pdf_op_sp(out, &[width], "w");
    rounded_rect_path(out, x, y, w, h, radius);
    out.push_str(" S\n");
}

#[inline(never)]
pub(super) fn line_to(out: &mut String, [r, g, b]: Rgb, width: f64, x1: f64, y: f64, x2: f64) {
    super::super::pdf::push_pdf_op_sp(out, &[r, g, b], "RG");
    super::super::pdf::push_pdf_op_sp(out, &[width], "w");
    super::super::pdf::push_pdf_op_sp(out, &[x1, y], "m");
    super::super::pdf::push_pdf_op(out, &[x2, y], "l S");
}
