//! Pure-Rust PDF content-stream vector operator emitter.
//!
//! Converts a [`Scene`] (in SVG Y-down coordinates) into PDF 1.4+ graphics
//! operators inside an isolated `q ... Q` block spanning `[0..scene.width,
//! 0..scene.height]` in standard Y-up PDF user space.

use std::fmt::{self, Write as _};
use weavon_ast::slicing::EditExt as _;

use crate::VectorError;

use crate::scene::{
    ClipPath, Color, Fill, FillRule, GradientUnits, Item, LineCap, LineJoin, LinearGradient, Paint,
    PathSeg, RadialGradient, Scene, Stroke, TextAnchor, TextChunk, TextItem, Transform,
    sample_gradient_stops,
};
use crate::stroke_font::{fallback_run_paths, fallback_text_advance, fallback_text_paths};
use crate::svg_path::KAPPA;
use crate::svg_path::path_bounds;

/// A PDF graphics-state resource entry referenced by `/GSn gs` operators
/// emitted by [`emit_pdf_with_gstates`].
#[derive(Clone, Debug, PartialEq)]
pub struct PdfExtGState {
    /// Resource dictionary key name without leading slash (for example `"GS1"`).
    pub name: String,
    /// Non-stroking (fill) alpha in `[0.0, 1.0]` (`/ca`).
    pub fill_alpha: f32,
    /// Stroking alpha in `[0.0, 1.0]` (`/CA`).
    pub stroke_alpha: f32,
}

#[derive(Default)]
struct GStateTable {
    entries: Vec<PdfExtGState>,
    index: Vec<((u16, u16), usize)>,
}

impl GStateTable {
    fn quantize(alpha: f32) -> u16 {
        let clamped = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };
        (clamped * 10_000.0).round() as u16
    }

    fn emit_if_needed(&mut self, out: &mut Content<'_>, fill_alpha: f32, stroke_alpha: f32) {
        let fq = Self::quantize(fill_alpha);
        let sq = Self::quantize(stroke_alpha);
        if fq >= 10_000 && sq >= 10_000 {
            return;
        }
        self.emit_alpha(out, fq, sq);
    }

    fn emit_alpha(&mut self, out: &mut Content<'_>, fq: u16, sq: u16) {
        let idx = if let Some(&(_, id)) = self.index.iter().find(|&&(k, _)| k == (fq, sq)) {
            id
        } else {
            let id = self.entries.len();
            self.entries.push(PdfExtGState {
                name: weavon_ast::join_text!("GS", id + 1),
                fill_alpha: f32::from(fq) / 10_000.0,
                stroke_alpha: f32::from(sq) / 10_000.0,
            });
            self.index.push(((fq, sq), id));
            id
        };
        let name = &self.entries[idx].name;
        let _ = writeln!(out, "/{name} gs");
    }
}

/// Hook allowing a PDF writer (such as `weavon-pdf`) to emit native embedded
/// font text operators for [`TextItem`] elements.
///
/// The returned operators run after the scene transform, the clip paths,
/// `item.transform`, and a local Y-flip at `(item.x, item.y)`. The baseline
/// anchor is `(0, 0)` in PDF coordinates.
pub trait PdfTextEmitter {
    /// Writes PDF text operators for `item` into `out`.
    ///
    /// Return `true` if handled, or `false` to fall back to the built-in vector
    /// stroke font.
    fn emit_text(&mut self, item: &TextItem, out: &mut String) -> bool;

    /// Writes PDF text operators for a multi-span inline [`TextChunk`] into `out`.
    ///
    /// The returned operators run after the scene transform, the clip paths,
    /// `chunk.transform`, and a local Y-flip at `(chunk.x, chunk.y)`. The baseline
    /// anchor is `(0, 0)` in PDF coordinates (Y grows upward, so a span's
    /// SVG Y-down `y_offset` becomes `-y_offset` in PDF coordinates).
    ///
    /// Return `true` if handled, or `false` to fall back to the built-in vector
    /// stroke font.
    fn emit_text_chunk(&mut self, _chunk: &TextChunk, _out: &mut String) -> bool {
        false
    }
}

/// Emits PDF content-stream vector operators for `scene` into `out`.
///
/// The emitted operators assume the caller has positioned the PDF current
/// transformation matrix so that `(0, 0)` is the bottom-left corner of the
/// target box and `scene.width × scene.height` are in PDF user units.
///
/// # Errors
///
/// Returns a size limit error and leaves `out` unchanged if the stream is too large.
pub fn emit_pdf(
    scene: &Scene,
    out: &mut String,
    text_emitter: Option<&mut dyn PdfTextEmitter>,
) -> Result<(), VectorError> {
    emit_pdf_impl(scene, out, text_emitter, None, MAX_PDF_OPS_BYTES)
}

/// Emits PDF operators and returns the graphics states for `/Resources /ExtGState`.
///
/// # Errors
///
/// Returns a size limit error and leaves `out` unchanged if the stream is too large.
pub fn emit_pdf_with_gstates(
    scene: &Scene,
    out: &mut String,
    text_emitter: Option<&mut dyn PdfTextEmitter>,
) -> Result<Vec<PdfExtGState>, VectorError> {
    emit_pdf_with_gstates_bounded(scene, out, text_emitter, MAX_PDF_OPS_BYTES)
}

/// Emits PDF operators and returns the graphics states for `/Resources /ExtGState`.
///
/// # Errors
///
/// Returns a size limit error and leaves `out` unchanged if the stream exceeds
/// `max_bytes` or the per-scene limit.
pub fn emit_pdf_with_gstates_bounded(
    scene: &Scene,
    out: &mut String,
    text_emitter: Option<&mut dyn PdfTextEmitter>,
    max_bytes: usize,
) -> Result<Vec<PdfExtGState>, VectorError> {
    let mut gstates = GStateTable::default();
    emit_pdf_impl(scene, out, text_emitter, Some(&mut gstates), max_bytes)?;
    Ok(gstates.entries)
}

/// Maximum content stream size of one PDF form.
pub const MAX_PDF_OPS_BYTES: usize = 8 * 1024 * 1024;

struct Content<'a> {
    out: &'a mut String,
    end: usize,
    exceeded: bool,
}

impl Content<'_> {
    fn push_str(&mut self, text: &str) {
        let _ = self.write_str(text);
    }

    fn push(&mut self, c: char) {
        let _ = self.write_char(c);
    }
}

impl fmt::Write for Content<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.exceeded || text.len() > self.end - self.out.len() {
            self.exceeded = true;
            return Err(fmt::Error);
        }
        self.out.push_str(text);
        Ok(())
    }
}

fn emit_pdf_impl(
    scene: &Scene,
    out: &mut String,
    mut text_emitter: Option<&mut dyn PdfTextEmitter>,
    mut gstates: Option<&mut GStateTable>,
    max_bytes: usize,
) -> Result<(), VectorError> {
    let start = out.len();
    let mut content = Content {
        out,
        end: start.saturating_add(max_bytes.min(MAX_PDF_OPS_BYTES)),
        exceeded: false,
    };
    emit_scene(scene, &mut content, &mut text_emitter, &mut gstates);
    if content.exceeded {
        content.out.truncate_at(start);
        return Err(VectorError::LimitExceeded("max_pdf_ops_bytes"));
    }
    Ok(())
}

fn emit_scene(
    scene: &Scene,
    out: &mut Content<'_>,
    text_emitter: &mut Option<&mut dyn PdfTextEmitter>,
    gstates: &mut Option<&mut GStateTable>,
) {
    let h = if scene.height.is_finite() && scene.height > 0.0 {
        scene.height
    } else {
        0.0
    };
    let vb = scene.view_box_transform();
    if !vb.is_identity() && !is_valid_pdf_cm(vb) {
        return;
    }
    out.push_str("q\n");
    // Flip SVG Y-down space into PDF Y-up space.
    write_cm(out, Transform([1.0, 0.0, 0.0, -1.0, 0.0, h]));
    if !vb.is_identity() {
        write_cm(out, vb);
    }

    for item in &scene.items {
        if out.exceeded {
            break;
        }
        match item {
            Item::Path {
                segs,
                fill,
                stroke,
                transform,
                clip,
                opacity,
            } => {
                if *opacity <= 0.0 || segs.is_empty() {
                    continue;
                }
                emit_path_item(
                    out,
                    segs,
                    fill.as_ref(),
                    stroke.as_ref(),
                    *transform,
                    clip.as_deref(),
                    *opacity,
                    gstates.as_deref_mut(),
                );
            }
            Item::Text(text) => {
                emit_text_item(out, text, text_emitter, gstates.as_deref_mut());
            }
            Item::TextChunk(chunk) => {
                emit_text_chunk_item(out, chunk, text_emitter, gstates.as_deref_mut());
            }
            Item::Image { .. } => {
                // Embedded raster images require PDF XObject resources outside the
                // content stream; callers handle image XObjects at the page level.
            }
        }
    }
    out.push_str("Q\n");
}

#[expect(
    clippy::too_many_arguments,
    reason = "a path uses separate fill, stroke, transform, and clip settings"
)]
fn emit_path_item(
    out: &mut Content<'_>,
    segs: &[PathSeg],
    fill: Option<&Fill>,
    stroke: Option<&Stroke>,
    transform: Transform,
    clips: Option<&[ClipPath]>,
    opacity: f64,
    mut gstates: Option<&mut GStateTable>,
) {
    if !transform.is_identity() && !is_valid_pdf_cm(transform) {
        return;
    }
    let visible_fill = fill.filter(|f| f.opacity * opacity > 0.0);
    let visible_stroke = stroke.filter(|s| s.width > 0.0 && s.opacity * opacity > 0.0);
    if visible_fill.is_none() && visible_stroke.is_none() {
        return;
    }

    out.push_str("q\n");
    emit_clips(out, clips);
    if !transform.is_identity() {
        write_cm(out, transform);
    }

    match (visible_fill, visible_stroke) {
        (Some(f), Some(s)) => match (&f.paint, &s.paint) {
            (Paint::Solid(fc), Paint::Solid(sc)) if fc.a > 0 && sc.a > 0 => {
                if let Some(gs) = gstates.as_deref_mut() {
                    let fa = (f.opacity * opacity * (f64::from(fc.a) / 255.0)) as f32;
                    let sa = (s.opacity * opacity * (f64::from(sc.a) / 255.0)) as f32;
                    gs.emit_if_needed(out, fa, sa);
                }
                write_fill_rgb(out, *fc);
                write_stroke_state(out, s, *sc);
                write_path_ops(out, segs);
                out.push_str(match f.rule {
                    FillRule::NonZero => "B\n",
                    FillRule::EvenOdd => "B*\n",
                });
            }
            _ => {
                emit_fill_only(out, segs, f, opacity, gstates.as_deref_mut());
                emit_stroke_only(out, segs, s, opacity, gstates);
            }
        },
        (Some(f), None) => emit_fill_only(out, segs, f, opacity, gstates),
        (None, Some(s)) => emit_stroke_only(out, segs, s, opacity, gstates),
        (None, None) => {}
    }

    out.push_str("Q\n");
}

fn emit_fill_only(
    out: &mut Content<'_>,
    segs: &[PathSeg],
    fill: &Fill,
    item_opacity: f64,
    gstates: Option<&mut GStateTable>,
) {
    let eff_opacity = (fill.opacity * item_opacity).clamp(0.0, 1.0);
    match &fill.paint {
        Paint::Solid(c) => {
            if c.a == 0 {
                return;
            }
            if let Some(gs) = gstates {
                let fa = (eff_opacity * (f64::from(c.a) / 255.0)) as f32;
                gs.emit_if_needed(out, fa, 1.0);
            }
            write_fill_rgb(out, *c);
            write_path_ops(out, segs);
            out.push_str(match fill.rule {
                FillRule::NonZero => "f\n",
                FillRule::EvenOdd => "f*\n",
            });
        }
        Paint::LinearGradient(grad) => {
            emit_linear_gradient_fill(out, segs, fill.rule, grad, eff_opacity, gstates);
        }
        Paint::RadialGradient(grad) => {
            emit_radial_gradient_fill(out, segs, fill.rule, grad, eff_opacity, gstates);
        }
    }
}

fn emit_stroke_only(
    out: &mut Content<'_>,
    segs: &[PathSeg],
    stroke: &Stroke,
    item_opacity: f64,
    gstates: Option<&mut GStateTable>,
) {
    let color = paint_color(&stroke.paint);
    if color.a == 0 {
        return;
    }
    if let Some(gs) = gstates {
        let sa =
            ((stroke.opacity * item_opacity).clamp(0.0, 1.0) * (f64::from(color.a) / 255.0)) as f32;
        gs.emit_if_needed(out, 1.0, sa);
    }
    write_stroke_state(out, stroke, color);
    write_path_ops(out, segs);
    out.push_str("S\n");
}

fn emit_clips(out: &mut Content<'_>, clips: Option<&[ClipPath]>) {
    for clip in clips.unwrap_or_default() {
        if out.exceeded {
            break;
        }
        emit_clip(out, clip);
    }
}

/// Emits a compound path and clips to the union of its child paths.
fn emit_clip(out: &mut Content<'_>, clip: &ClipPath) {
    let mut emitted_paths = 0usize;
    let mut all_even_odd = true;
    for (cpath, rule) in clip.paths.iter() {
        if cpath.is_empty() {
            continue;
        }
        if out.exceeded {
            break;
        }
        emitted_paths += 1;
        if *rule != FillRule::EvenOdd {
            all_even_odd = false;
        }
        write_transformed_path(out, cpath, clip.transform);
    }
    if emitted_paths > 0 {
        // Use even-odd only for a single child path; multiple overlapping even-odd
        // children would cancel in their intersection under `W*`, violating SVG union.
        out.push_str(if emitted_paths == 1 && all_even_odd {
            "W* n\n"
        } else {
            "W n\n"
        });
    }
}

/// Approximates a linear gradient fill using clipped perpendicular color bands.
fn emit_linear_gradient_fill(
    out: &mut Content<'_>,
    segs: &[PathSeg],
    rule: FillRule,
    grad: &LinearGradient,
    fill_opacity: f64,
    mut gstates: Option<&mut GStateTable>,
) {
    if grad.stops.is_empty() {
        return;
    }
    let Some([min_x, min_y, max_x, max_y]) = path_bounds(segs) else {
        return;
    };
    let obb = match grad.units {
        GradientUnits::ObjectBoundingBox => {
            Transform([max_x - min_x, 0.0, 0.0, max_y - min_y, min_x, min_y])
        }
        GradientUnits::UserSpaceOnUse => Transform::identity(),
    };
    let g_xform = obb.multiply(grad.transform);
    let dx = grad.x2 - grad.x1;
    let dy = grad.y2 - grad.y1;
    let len_sq = dx * dx + dy * dy;

    out.push_str("q\n");
    write_path_ops(out, segs);
    out.push_str(match rule {
        FillRule::NonZero => "W n\n",
        FillRule::EvenOdd => "W* n\n",
    });

    let solid_fallback = |out: &mut Content<'_>, gstates: Option<&mut GStateTable>| {
        let c = sample_gradient_stops(&grad.stops, 0.0, grad.spread);
        if let Some(gs) = gstates {
            let fa = (fill_opacity * (f64::from(c.a) / 255.0)) as f32;
            gs.emit_if_needed(out, fa, 1.0);
        }
        write_fill_rgb(out, c);
        write_rect_fill(out, min_x, min_y, max_x - min_x, max_y - min_y);
        out.push_str("Q\n");
    };

    let inv = (len_sq.is_finite() && len_sq > 1e-18)
        .then(|| g_xform.inverse())
        .flatten();
    let Some(inv) = inv else {
        solid_fallback(out, gstates);
        return;
    };

    let len = len_sq.sqrt();
    let ux = dx / len;
    let uy = dy / len;
    let nx = -uy;
    let ny = ux;

    // Project bbox corners into gradient space onto the gradient axis and its perpendicular.
    let corners = [
        (min_x, min_y),
        (max_x, min_y),
        (max_x, max_y),
        (min_x, max_y),
    ];
    let mut t_min = f64::INFINITY;
    let mut t_max = f64::NEG_INFINITY;
    let mut s_min = f64::INFINITY;
    let mut s_max = f64::NEG_INFINITY;
    for &(cx, cy) in &corners {
        let (gx, gy) = inv.apply(cx, cy);
        let rx = gx - grad.x1;
        let ry = gy - grad.y1;
        let t = (rx * ux + ry * uy) / len;
        let s = rx * nx + ry * ny;
        t_min = t_min.min(t);
        t_max = t_max.max(t);
        s_min = s_min.min(s);
        s_max = s_max.max(s);
    }
    let t_span = t_max - t_min;
    let s_span = s_max - s_min;
    let pad = s_span.max(1.0) * 0.05;
    s_min -= pad;
    s_max += pad;
    if !t_min.is_finite()
        || !t_max.is_finite()
        || !t_span.is_finite()
        || !s_min.is_finite()
        || !s_max.is_finite()
        || !s_span.is_finite()
    {
        solid_fallback(out, gstates);
        return;
    }

    const BANDS: usize = 32;
    let span = t_span.max(1e-6);
    let mut cur_alpha = 10_000_u16;
    for i in 0..BANDS {
        let t0 = t_min + span * (i as f64 / BANDS as f64);
        let t1 = t_min + span * ((i + 1) as f64 / BANDS as f64) + span * 0.005;
        let tm = 0.5 * (t0 + t1);
        let c = sample_gradient_stops(&grad.stops, tm, grad.spread);
        if let Some(gs) = gstates.as_deref_mut() {
            let fa = (fill_opacity * (f64::from(c.a) / 255.0)) as f32;
            let q = GStateTable::quantize(fa);
            if q != cur_alpha {
                gs.emit_alpha(out, q, 10_000);
                cur_alpha = q;
            }
        }
        write_fill_rgb(out, c);

        let ax = grad.x1 + ux * (t0 * len);
        let ay = grad.y1 + uy * (t0 * len);
        let bx = grad.x1 + ux * (t1 * len);
        let by = grad.y1 + uy * (t1 * len);

        let (x0, y0) = g_xform.apply(ax + nx * s_min, ay + ny * s_min);
        let (x1, y1) = g_xform.apply(bx + nx * s_min, by + ny * s_min);
        let (x2, y2) = g_xform.apply(bx + nx * s_max, by + ny * s_max);
        let (x3, y3) = g_xform.apply(ax + nx * s_max, ay + ny * s_max);

        write_pt(out, x0, y0);
        out.push_str(" m ");
        write_pt(out, x1, y1);
        out.push_str(" l ");
        write_pt(out, x2, y2);
        out.push_str(" l ");
        write_pt(out, x3, y3);
        out.push_str(" l h f\n");
    }
    out.push_str("Q\n");
}

/// Approximates a radial gradient fill using clipped concentric ellipses.
fn emit_radial_gradient_fill(
    out: &mut Content<'_>,
    segs: &[PathSeg],
    rule: FillRule,
    grad: &RadialGradient,
    fill_opacity: f64,
    mut gstates: Option<&mut GStateTable>,
) {
    if grad.stops.is_empty() {
        return;
    }
    let Some([min_x, min_y, max_x, max_y]) = path_bounds(segs) else {
        return;
    };
    let obb = match grad.units {
        GradientUnits::ObjectBoundingBox => {
            Transform([max_x - min_x, 0.0, 0.0, max_y - min_y, min_x, min_y])
        }
        GradientUnits::UserSpaceOnUse => Transform::identity(),
    };
    let g_xform = obb.multiply(grad.transform);

    out.push_str("q\n");
    write_path_ops(out, segs);
    out.push_str(match rule {
        FillRule::NonZero => "W n\n",
        FillRule::EvenOdd => "W* n\n",
    });

    // Base fill with outermost stop color.
    let outer = sample_gradient_stops(&grad.stops, 1.0, grad.spread);
    let mut cur_alpha = 10_000_u16;
    if let Some(gs) = gstates.as_deref_mut() {
        let fa = (fill_opacity * (f64::from(outer.a) / 255.0)) as f32;
        let q = GStateTable::quantize(fa);
        if q != cur_alpha {
            gs.emit_alpha(out, q, 10_000);
            cur_alpha = q;
        }
    }
    write_fill_rgb(out, outer);
    write_rect_fill(out, min_x, min_y, max_x - min_x, max_y - min_y);

    if grad.r > 1e-9 && (g_xform.is_identity() || is_valid_pdf_cm(g_xform)) {
        if !g_xform.is_identity() {
            write_cm(out, g_xform);
        }
        const RINGS: usize = 24;
        for i in (0..RINGS).rev() {
            let t = (i as f64 + 0.5) / (RINGS as f64);
            let r = grad.r * ((i + 1) as f64 / RINGS as f64);
            let cx = grad.fx + (grad.cx - grad.fx) * t;
            let cy = grad.fy + (grad.cy - grad.fy) * t;
            let c = sample_gradient_stops(&grad.stops, t, grad.spread);
            if let Some(gs) = gstates.as_deref_mut() {
                let fa = (fill_opacity * (f64::from(c.a) / 255.0)) as f32;
                let q = GStateTable::quantize(fa);
                if q != cur_alpha {
                    gs.emit_alpha(out, q, 10_000);
                    cur_alpha = q;
                }
            }
            write_fill_rgb(out, c);
            write_circle_fill(out, cx, cy, r);
        }
    }
    out.push_str("Q\n");
}

fn emit_text_item(
    out: &mut Content<'_>,
    item: &TextItem,
    text_emitter: &mut Option<&mut dyn PdfTextEmitter>,
    gstates: Option<&mut GStateTable>,
) {
    if item.text.is_empty() || (!item.transform.is_identity() && !is_valid_pdf_cm(item.transform)) {
        return;
    }
    let mut ops = String::new();
    if text_emitter
        .as_deref_mut()
        .is_some_and(|emitter| emitter.emit_text(item, &mut ops))
    {
        if ops.is_empty() {
            return;
        }
        out.push_str("q\n");
        emit_clips(out, item.clip.as_deref());
        if let Some(gs) = gstates {
            let fill = item
                .fill
                .as_ref()
                .map_or(1.0, |f| paint_alpha(&f.paint, f.opacity));
            let stroke = item
                .stroke
                .as_ref()
                .map_or(1.0, |s| paint_alpha(&s.paint, s.opacity));
            gs.emit_if_needed(out, fill, stroke);
        }
        if !item.transform.is_identity() {
            write_cm(out, item.transform);
        }
        write_cm(out, Transform([1.0, 0.0, 0.0, -1.0, item.x, item.y]));
        out.push_str(&ops);
        out.push_str("Q\n");
        return;
    }

    // Vector stroke fallback when no external PDF font emitter handles the text.
    let (segs, stroke_w) = fallback_text_paths(item);
    if segs.is_empty() {
        return;
    }
    let (paint, opacity) = item
        .fill
        .as_ref()
        .map(|f| (&f.paint, f.opacity))
        .or_else(|| item.stroke.as_ref().map(|s| (&s.paint, s.opacity)))
        .unwrap_or((&Paint::Solid(Color::BLACK), 1.0));
    let stroke = Stroke {
        paint: Paint::Solid(paint_color(paint)),
        width: stroke_w,
        cap: LineCap::Round,
        join: LineJoin::Round,
        ..Stroke::default()
    };
    emit_path_item(
        out,
        &segs,
        None,
        Some(&stroke),
        item.transform,
        item.clip.as_deref(),
        opacity,
        gstates,
    );
}

fn emit_text_chunk_item(
    out: &mut Content<'_>,
    chunk: &TextChunk,
    text_emitter: &mut Option<&mut dyn PdfTextEmitter>,
    mut gstates: Option<&mut GStateTable>,
) {
    if chunk.spans.is_empty()
        || (!chunk.transform.is_identity() && !is_valid_pdf_cm(chunk.transform))
    {
        return;
    }
    let mut ops = String::new();
    if text_emitter
        .as_deref_mut()
        .is_some_and(|emitter| emitter.emit_text_chunk(chunk, &mut ops))
    {
        if ops.is_empty() {
            return;
        }
        out.push_str("q\n");
        emit_clips(out, chunk.clip.as_deref());
        if let Some(gs) = gstates {
            let first_fill = chunk
                .spans
                .iter()
                .find_map(|s| s.fill.as_ref())
                .map_or(1.0, |f| paint_alpha(&f.paint, f.opacity));
            let first_stroke = chunk
                .spans
                .iter()
                .find_map(|s| s.stroke.as_ref())
                .map_or(1.0, |s| paint_alpha(&s.paint, s.opacity));
            gs.emit_if_needed(out, first_fill, first_stroke);
        }
        if !chunk.transform.is_identity() {
            write_cm(out, chunk.transform);
        }
        write_cm(out, Transform([1.0, 0.0, 0.0, -1.0, chunk.x, chunk.y]));
        out.push_str(&ops);
        out.push_str("Q\n");
        return;
    }

    // Vector stroke fallback for multi-span chunks.
    let mut total_adv = 0.0;
    let mut advances = Vec::with_capacity(chunk.spans.len());
    for span in &chunk.spans {
        let adv = fallback_text_advance(&span.text, span.font_size);
        total_adv += span.dx + adv;
        advances.push(adv);
    }
    let mut pen_x = match chunk.anchor {
        TextAnchor::Start => chunk.x,
        TextAnchor::Middle => chunk.x - total_adv * 0.5,
        TextAnchor::End => chunk.x - total_adv,
    };
    for (span, adv) in chunk.spans.iter().zip(advances) {
        pen_x += span.dx;
        let (segs, stroke_w) = fallback_run_paths(
            &span.text,
            pen_x,
            chunk.y + span.y_offset,
            span.font_size,
            span.bold,
            span.italic,
        );
        pen_x += adv;
        if segs.is_empty() {
            continue;
        }
        let (paint, opacity) = span
            .fill
            .as_ref()
            .map(|f| (&f.paint, f.opacity))
            .or_else(|| span.stroke.as_ref().map(|s| (&s.paint, s.opacity)))
            .unwrap_or((&Paint::Solid(Color::BLACK), 1.0));
        let stroke = Stroke {
            paint: Paint::Solid(paint_color(paint)),
            width: stroke_w,
            cap: LineCap::Round,
            join: LineJoin::Round,
            ..Stroke::default()
        };
        emit_path_item(
            out,
            &segs,
            None,
            Some(&stroke),
            chunk.transform,
            chunk.clip.as_deref(),
            opacity,
            gstates.as_deref_mut(),
        );
    }
}

fn paint_alpha(paint: &Paint, opacity: f64) -> f32 {
    (opacity * f64::from(paint_color(paint).a) / 255.0) as f32
}

fn paint_color(paint: &Paint) -> Color {
    match paint {
        Paint::Solid(c) => *c,
        Paint::LinearGradient(g) => sample_gradient_stops(&g.stops, 0.5, g.spread),
        Paint::RadialGradient(g) => sample_gradient_stops(&g.stops, 0.5, g.spread),
    }
}

fn write_path_ops(out: &mut Content<'_>, segs: &[PathSeg]) {
    write_transformed_path(out, segs, Transform::identity());
}

fn write_transformed_path(out: &mut Content<'_>, segs: &[PathSeg], transform: Transform) {
    let point = |x, y| {
        if transform.is_identity() {
            (x, y)
        } else {
            transform.apply(x, y)
        }
    };
    let mut cur = (0.0_f64, 0.0_f64);
    let mut start = (0.0_f64, 0.0_f64);
    for &seg in segs {
        if out.exceeded {
            break;
        }
        match seg {
            PathSeg::MoveTo(x, y) => {
                let (x, y) = point(x, y);
                write_pt(out, x, y);
                out.push_str(" m\n");
                cur = (x, y);
                start = (x, y);
            }
            PathSeg::LineTo(x, y) => {
                let (x, y) = point(x, y);
                write_pt(out, x, y);
                out.push_str(" l\n");
                cur = (x, y);
            }
            PathSeg::QuadTo(qx, qy, x, y) => {
                let (qx, qy) = point(qx, qy);
                let (x, y) = point(x, y);
                // Exact degree elevation from quadratic to cubic Bézier.
                let c1x = cur.0 + (2.0 / 3.0) * (qx - cur.0);
                let c1y = cur.1 + (2.0 / 3.0) * (qy - cur.1);
                let c2x = x + (2.0 / 3.0) * (qx - x);
                let c2y = y + (2.0 / 3.0) * (qy - y);
                write_pt(out, c1x, c1y);
                out.push(' ');
                write_pt(out, c2x, c2y);
                out.push(' ');
                write_pt(out, x, y);
                out.push_str(" c\n");
                cur = (x, y);
            }
            PathSeg::CubicTo(x1, y1, x2, y2, x, y) => {
                let (x1, y1) = point(x1, y1);
                let (x2, y2) = point(x2, y2);
                let (x, y) = point(x, y);
                write_pt(out, x1, y1);
                out.push(' ');
                write_pt(out, x2, y2);
                out.push(' ');
                write_pt(out, x, y);
                out.push_str(" c\n");
                cur = (x, y);
            }
            PathSeg::Close => {
                out.push_str("h\n");
                cur = start;
            }
        }
    }
}

fn write_stroke_state(out: &mut Content<'_>, stroke: &Stroke, color: Color) {
    write_stroke_rgb(out, color);
    write_num(out, stroke.width);
    out.push_str(" w\n");
    let cap = match stroke.cap {
        LineCap::Butt => 0,
        LineCap::Round => 1,
        LineCap::Square => 2,
    };
    let join = match stroke.join {
        LineJoin::Miter => 0,
        LineJoin::Round => 1,
        LineJoin::Bevel => 2,
    };
    let _ = writeln!(out, "{cap} J\n{join} j");
    write_num(out, stroke.miter_limit.max(1.0));
    out.push_str(" M\n");
    if stroke.dash_array.is_empty() {
        out.push_str("[] 0 d\n");
    } else {
        out.push('[');
        for (i, &d) in stroke.dash_array.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            write_num(out, d.max(0.0));
        }
        out.push_str("] ");
        write_num(out, stroke.dash_offset);
        out.push_str(" d\n");
    }
}

fn write_fill_rgb(out: &mut Content<'_>, c: Color) {
    write_num(out, f64::from(c.r) / 255.0);
    out.push(' ');
    write_num(out, f64::from(c.g) / 255.0);
    out.push(' ');
    write_num(out, f64::from(c.b) / 255.0);
    out.push_str(" rg\n");
}

fn write_stroke_rgb(out: &mut Content<'_>, c: Color) {
    write_num(out, f64::from(c.r) / 255.0);
    out.push(' ');
    write_num(out, f64::from(c.g) / 255.0);
    out.push(' ');
    write_num(out, f64::from(c.b) / 255.0);
    out.push_str(" RG\n");
}

fn write_cm(out: &mut Content<'_>, t: Transform) {
    for (i, &v) in t.0.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        write_num(out, v);
    }
    out.push_str(" cm\n");
}

fn write_rect_fill(out: &mut Content<'_>, x: f64, y: f64, w: f64, h: f64) {
    write_pt(out, x, y);
    out.push(' ');
    write_pt(out, w, h);
    out.push_str(" re f\n");
}

fn write_circle_fill(out: &mut Content<'_>, cx: f64, cy: f64, r: f64) {
    let k = r * KAPPA;
    let segs = [
        PathSeg::MoveTo(cx + r, cy),
        PathSeg::CubicTo(cx + r, cy + k, cx + k, cy + r, cx, cy + r),
        PathSeg::CubicTo(cx - k, cy + r, cx - r, cy + k, cx - r, cy),
        PathSeg::CubicTo(cx - r, cy - k, cx - k, cy - r, cx, cy - r),
        PathSeg::CubicTo(cx + k, cy - r, cx + r, cy - k, cx + r, cy),
        PathSeg::Close,
    ];
    write_path_ops(out, &segs);
    out.push_str("f\n");
}

fn write_pt(out: &mut Content<'_>, x: f64, y: f64) {
    write_num(out, x);
    out.push(' ');
    write_num(out, y);
}

/// Maximum magnitude emitted for any single PDF number so `v * 10_000.0` stays
/// well within exact `f64` integer precision and PDF viewer real limits.
const MAX_PDF_NUM: f64 = 1.0e9;
const PDF_SCALE: u64 = 10_000;

fn scaled_pdf_num(v: f64) -> i64 {
    (v.clamp(-MAX_PDF_NUM, MAX_PDF_NUM) * PDF_SCALE as f64).round() as i64
}

/// Returns `true` if `t` is finite and non-singular both before and after
/// 4-decimal PDF number rounding (so `write_cm` never writes `0 0 0 0 0 0 cm`).
fn is_valid_pdf_cm(t: Transform) -> bool {
    if !t.is_finite() {
        return false;
    }
    let [a, b, c, d, _, _] = t.0;
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() <= 1e-12 {
        return false;
    }
    let [ra, rb, rc, rd] = [a, b, c, d].map(|v| scaled_pdf_num(v) as f64 / PDF_SCALE as f64);
    let rdet = ra * rd - rb * rc;
    rdet.is_finite() && rdet.abs() > 1e-12
}

fn write_num(out: &mut Content<'_>, v: f64) {
    let scaled = if v.is_finite() { scaled_pdf_num(v) } else { 0 };
    if scaled < 0 {
        out.push('-');
    }
    let magnitude = scaled.unsigned_abs();
    let _ = write!(out, "{}", magnitude / PDF_SCALE);
    let mut fraction = magnitude % PDF_SCALE;
    if fraction != 0 {
        out.push('.');
        let mut divisor = PDF_SCALE / 10;
        while fraction != 0 {
            out.push(char::from(b'0' + (fraction / divisor) as u8));
            fraction %= divisor;
            divisor /= 10;
        }
    }
}
