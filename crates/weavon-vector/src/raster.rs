//! Pure-Rust analytic signed-area anti-aliased 2D rasterizer.
//!
//! Renders a [`Scene`] into an 8-bit straight RGBA pixel buffer ([`Rgba8`])
//! supporting `NonZero` and `EvenOdd` fill rules, solid colors, linear and
//! radial gradients, clip paths, Porter-Duff `source-over` alpha blending,
//! dashed/capped/joined strokes, and pluggable [`GlyphOutliner`] text rendering
//! with a built-in ASCII vector stroke fallback.

use std::f64::consts::PI;

use crate::scene::{
    ClipPath, Color, FillRule, GradientUnits, Item, LineCap, LineJoin, LinearGradient, Paint,
    PathSeg, RadialGradient, Scene, Stroke, TextItem, Transform, path_bounds,
    sample_gradient_stops,
};
use crate::stroke_font::fallback_text_paths;
use crate::{SvgLimits, VectorError};

/// Cumulative limit on flattened curve/path points across one [`render`] call.
pub const MAX_TOTAL_FLATTENED_POINTS: usize = 250_000;

/// Maximum loop iterations allowed inside [`apply_dash_pattern`].
const MAX_DASH_ITERATIONS: usize = 131_072;

/// Maximum emitted dash subpaths inside [`apply_dash_pattern`].
const MAX_DASH_SUBPATHS: usize = 32_768;

/// Minimum total dash cycle length in device pixels before clamping upward.
const MIN_DEVICE_DASH_CYCLE: f64 = 0.25;

/// Cumulative per-render clip-mask rasterization byte budget (128 MiB).
const MAX_CLIP_MASK_BYTES: usize = 128 * 1024 * 1024;

/// Scanline strip height for analytic coverage accumulation.
const STRIP_HEIGHT: usize = 64;

struct FlattenBudget {
    remaining: usize,
}

impl FlattenBudget {
    fn new(max_points: usize) -> Self {
        Self {
            remaining: max_points,
        }
    }

    #[inline]
    fn try_take(&mut self, n: usize) -> Result<(), VectorError> {
        if n > self.remaining {
            return Err(VectorError::LimitExceeded("max_flattened_points"));
        }
        self.remaining -= n;
        Ok(())
    }
}

struct RasterScratch {
    deltas: Vec<f64>,
    clip_mask: Vec<u8>,
    clip_layer: Vec<u8>,
    cached_clip: Option<(*const ClipPath, usize)>,
    clip_work_bytes: usize,
}

impl RasterScratch {
    fn new(width: u32) -> Self {
        let stride = (width as usize) + 1;
        Self {
            deltas: vec![0.0_f64; stride * STRIP_HEIGHT],
            clip_mask: Vec::new(),
            clip_layer: Vec::new(),
            cached_clip: None,
            clip_work_bytes: 0,
        }
    }

    /// Populates `self.clip_mask` for `clips` (reusing both the buffer and any
    /// cached rasterization of an identical `Arc<[ClipPath]>` slice).
    /// Returns `Ok(true)` if `self.clip_mask` should be applied, or `Ok(false)`
    /// if the item has no clip.
    fn prepare_clip_mask(
        &mut self,
        clips: Option<&[ClipPath]>,
        root_xform: Transform,
        width: u32,
        height: u32,
        budget: &mut FlattenBudget,
    ) -> Result<bool, VectorError> {
        let Some(clips) = clips.filter(|c| !c.is_empty()) else {
            return Ok(false);
        };
        let cache_key = (clips.as_ptr(), clips.len());
        if self.cached_clip == Some(cache_key) {
            return Ok(true);
        }

        let mask_len = (width as usize)
            .checked_mul(height as usize)
            .ok_or(VectorError::LimitExceeded("max_clip_mask_bytes"))?;
        let total_paths: usize = clips
            .iter()
            .map(|c| c.paths.len().max(1))
            .fold(0usize, usize::saturating_add);
        let needed_work = mask_len.saturating_mul(total_paths);
        self.clip_work_bytes = self.clip_work_bytes.saturating_add(needed_work);
        if self.clip_work_bytes > MAX_CLIP_MASK_BYTES {
            return Err(VectorError::LimitExceeded("max_clip_mask_bytes"));
        }

        self.clip_mask.resize(mask_len, 0);
        self.clip_mask.fill(0);
        rasterize_single_clip(
            &clips[0],
            root_xform,
            width as usize,
            height as usize,
            &mut self.deltas,
            &mut self.clip_mask,
            budget,
        )?;

        for clip in &clips[1..] {
            self.clip_layer.resize(mask_len, 0);
            self.clip_layer.fill(0);
            rasterize_single_clip(
                clip,
                root_xform,
                width as usize,
                height as usize,
                &mut self.deltas,
                &mut self.clip_layer,
                budget,
            )?;
            for (dst, &src) in self.clip_mask.iter_mut().zip(&self.clip_layer) {
                *dst = ((u16::from(*dst) * u16::from(src) + 127) / 255) as u8;
            }
        }

        self.cached_clip = Some(cache_key);
        Ok(true)
    }
}

/// An 8-bit-per-channel straight (non-premultiplied) RGBA image buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba8 {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Row-major RGBA pixel bytes (`width * height * 4` bytes).
    pub data: Vec<u8>,
}

impl Rgba8 {
    /// Returns the `[r, g, b, a]` pixel at `(x, y)`, or `None` if out of bounds.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let slice = self.data.get(idx..idx + 4)?;
        Some([slice[0], slice[1], slice[2], slice[3]])
    }
}

/// Hook for converting [`TextItem`] elements into vector outline paths during
/// rasterization (for example via TrueType outlines from `weavon-font`).
pub trait GlyphOutliner {
    /// Appends vector outline segments for `item` (in the item's local
    /// coordinate space, before `item.transform`) into `sink`.
    ///
    /// Return `true` if the outliner handled the item, or `false` to fall back
    /// to the built-in ASCII vector stroke font.
    fn outline_text(&self, item: &TextItem, sink: &mut Vec<PathSeg>) -> bool;
}

/// Rasterizes `scene` at scale factor `scale` into an anti-aliased [`Rgba8`]
/// buffer, enforcing `limits.max_raster_dim`.
///
/// # Errors
///
/// Returns [`VectorError::InvalidParameter`] if `scale` or scene dimensions are
/// non-positive or non-finite, or [`VectorError::LimitExceeded`] if the output
/// dimensions exceed `limits.max_raster_dim`.
pub fn render(
    scene: &Scene,
    scale: f64,
    limits: &SvgLimits,
    outliner: Option<&dyn GlyphOutliner>,
) -> Result<Rgba8, VectorError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(VectorError::InvalidParameter(
            "raster scale must be finite and positive",
        ));
    }
    if !scene.width.is_finite()
        || !scene.height.is_finite()
        || scene.width <= 0.0
        || scene.height <= 0.0
    {
        return Err(VectorError::InvalidParameter(
            "scene width and height must be finite and positive",
        ));
    }
    let px_w_f = (scene.width * scale).ceil();
    let px_h_f = (scene.height * scale).ceil();
    if !px_w_f.is_finite()
        || !px_h_f.is_finite()
        || px_w_f > f64::from(limits.max_raster_dim)
        || px_h_f > f64::from(limits.max_raster_dim)
    {
        return Err(VectorError::LimitExceeded("max_raster_dim"));
    }
    let width = (px_w_f as u32).max(1);
    let height = (px_h_f as u32).max(1);
    if width > limits.max_raster_dim || height > limits.max_raster_dim {
        return Err(VectorError::LimitExceeded("max_raster_dim"));
    }
    let byte_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(VectorError::LimitExceeded("max_raster_dim"))?;

    let mut image = Rgba8 {
        width,
        height,
        data: vec![0u8; byte_len],
    };

    let root_xform = Transform::scale(scale, scale).multiply(scene.view_box_transform());
    let mut budget = FlattenBudget::new(MAX_TOTAL_FLATTENED_POINTS);
    let mut scratch = RasterScratch::new(width);

    for item in &scene.items {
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
                let has_clip = scratch.prepare_clip_mask(
                    clip.as_deref(),
                    root_xform,
                    width,
                    height,
                    &mut budget,
                )?;
                let full_xform = root_xform.multiply(*transform);
                let local_bounds = path_bounds(segs);

                if let Some(f) = fill
                    && f.opacity * *opacity > 0.0
                {
                    let edges = flatten_to_edges(
                        segs,
                        full_xform,
                        true,
                        Some(f64::from(height)),
                        &mut budget,
                    )?;
                    let sampler = PaintSampler::new(&f.paint, full_xform, local_bounds);
                    let clip_mask = has_clip.then_some(scratch.clip_mask.as_slice());
                    rasterize_fill(
                        &edges,
                        f.rule,
                        &sampler,
                        (f.opacity * *opacity) as f32,
                        clip_mask,
                        &mut scratch.deltas,
                        &mut image,
                    );
                }

                if let Some(s) = stroke
                    && s.width > 0.0
                    && s.opacity * *opacity > 0.0
                {
                    let tol = estimate_user_tolerance(full_xform);
                    let stroked =
                        stroke_to_polygons(segs, s, tol, full_xform, width, height, &mut budget)?;
                    let edges = polygons_to_edges(&stroked, full_xform);
                    let sampler = PaintSampler::new(&s.paint, full_xform, local_bounds);
                    let clip_mask = has_clip.then_some(scratch.clip_mask.as_slice());
                    rasterize_fill(
                        &edges,
                        FillRule::NonZero,
                        &sampler,
                        (s.opacity * *opacity) as f32,
                        clip_mask,
                        &mut scratch.deltas,
                        &mut image,
                    );
                }
            }
            Item::Text(text) => {
                render_text_item(
                    text,
                    root_xform,
                    outliner,
                    &mut budget,
                    &mut scratch.deltas,
                    &mut image,
                )?;
            }
            Item::Image {
                x,
                y,
                width: dst_w,
                height: dst_h,
                rgba_width,
                rgba_height,
                rgba,
                transform,
                opacity,
            } => {
                if *opacity <= 0.0 || *dst_w <= 0.0 || *dst_h <= 0.0 {
                    continue;
                }
                let full_xform = root_xform.multiply(*transform);
                blit_image(
                    *x,
                    *y,
                    *dst_w,
                    *dst_h,
                    *rgba_width,
                    *rgba_height,
                    rgba,
                    full_xform,
                    *opacity as f32,
                    &mut image,
                );
            }
        }
    }

    Ok(image)
}

fn render_text_item(
    item: &TextItem,
    root_xform: Transform,
    outliner: Option<&dyn GlyphOutliner>,
    budget: &mut FlattenBudget,
    deltas: &mut [f64],
    image: &mut Rgba8,
) -> Result<(), VectorError> {
    if item.text.is_empty() {
        return Ok(());
    }
    let full_xform = root_xform.multiply(item.transform);
    let mut outlined = Vec::new();
    let handled = outliner.is_some_and(|o| o.outline_text(item, &mut outlined));

    if handled {
        if outlined.is_empty() {
            return Ok(());
        }
        let bounds = path_bounds(&outlined);
        if let Some(f) = &item.fill
            && f.opacity > 0.0
        {
            let edges = flatten_to_edges(
                &outlined,
                full_xform,
                true,
                Some(f64::from(image.height)),
                budget,
            )?;
            let sampler = PaintSampler::new(&f.paint, full_xform, bounds);
            rasterize_fill(
                &edges,
                f.rule,
                &sampler,
                f.opacity as f32,
                None,
                deltas,
                image,
            );
        }
        if let Some(s) = &item.stroke
            && s.width > 0.0
            && s.opacity > 0.0
        {
            let tol = estimate_user_tolerance(full_xform);
            let stroked = stroke_to_polygons(
                &outlined,
                s,
                tol,
                full_xform,
                image.width,
                image.height,
                budget,
            )?;
            let edges = polygons_to_edges(&stroked, full_xform);
            let sampler = PaintSampler::new(&s.paint, full_xform, bounds);
            rasterize_fill(
                &edges,
                FillRule::NonZero,
                &sampler,
                s.opacity as f32,
                None,
                deltas,
                image,
            );
        }
        return Ok(());
    }

    // Built-in ASCII vector stroke font fallback.
    let (segs, stroke_w) = fallback_text_paths(item);
    if segs.is_empty() {
        return Ok(());
    }
    let (paint, opacity) = if let Some(f) = &item.fill {
        (f.paint.clone(), f.opacity)
    } else if let Some(s) = &item.stroke {
        (s.paint.clone(), s.opacity)
    } else {
        (Paint::Solid(Color::BLACK), 1.0)
    };
    if opacity <= 0.0 {
        return Ok(());
    }
    let fallback_stroke = Stroke {
        paint: paint.clone(),
        width: stroke_w,
        cap: LineCap::Round,
        join: LineJoin::Round,
        ..Stroke::default()
    };
    let bounds = path_bounds(&segs);
    let tol = estimate_user_tolerance(full_xform);
    let stroked = stroke_to_polygons(
        &segs,
        &fallback_stroke,
        tol,
        full_xform,
        image.width,
        image.height,
        budget,
    )?;
    let edges = polygons_to_edges(&stroked, full_xform);
    let sampler = PaintSampler::new(&paint, full_xform, bounds);
    rasterize_fill(
        &edges,
        FillRule::NonZero,
        &sampler,
        opacity as f32,
        None,
        deltas,
        image,
    );
    Ok(())
}

fn estimate_user_tolerance(xform: Transform) -> f64 {
    let [a, b, c, d, _, _] = xform.0;
    let s = a.hypot(b).max(c.hypot(d)).max(1e-3);
    (0.25 / s).clamp(1e-4, 2.0)
}

/// Flattened subpath in 2D space.
struct Subpath {
    pts: Vec<(f64, f64)>,
    closed: bool,
}

/// Adaptive De Casteljau flattening of `segs` with tolerance `tol`, enforcing
/// `budget` before allocating flattened points.
fn flatten_path(
    segs: &[PathSeg],
    xform: Transform,
    tol: f64,
    y_clip: Option<f64>,
    budget: &mut FlattenBudget,
) -> Result<Vec<Subpath>, VectorError> {
    let mut out = Vec::new();
    let mut cur_pts: Vec<(f64, f64)> = Vec::new();
    let mut cur = (0.0, 0.0);
    let mut start = (0.0, 0.0);

    for &seg in segs {
        match seg {
            PathSeg::MoveTo(x, y) => {
                if cur_pts.len() >= 2 {
                    out.push(Subpath {
                        pts: std::mem::take(&mut cur_pts),
                        closed: false,
                    });
                } else {
                    cur_pts.clear();
                }
                let p = xform.apply(x, y);
                cur = p;
                start = p;
                budget.try_take(1)?;
                cur_pts.push(p);
            }
            PathSeg::LineTo(x, y) => {
                let p = xform.apply(x, y);
                if cur_pts.is_empty() {
                    budget.try_take(1)?;
                    cur_pts.push(cur);
                    start = cur;
                }
                budget.try_take(1)?;
                cur_pts.push(p);
                cur = p;
            }
            PathSeg::QuadTo(x1, y1, x, y) => {
                let p1 = xform.apply(x1, y1);
                let p2 = xform.apply(x, y);
                if cur_pts.is_empty() {
                    budget.try_take(1)?;
                    cur_pts.push(cur);
                    start = cur;
                }
                flatten_quad(cur, p1, p2, tol, 0, y_clip, budget, &mut cur_pts)?;
                cur = p2;
            }
            PathSeg::CubicTo(x1, y1, x2, y2, x, y) => {
                let p1 = xform.apply(x1, y1);
                let p2 = xform.apply(x2, y2);
                let p3 = xform.apply(x, y);
                if cur_pts.is_empty() {
                    budget.try_take(1)?;
                    cur_pts.push(cur);
                    start = cur;
                }
                flatten_cubic(cur, p1, p2, p3, tol, 0, y_clip, budget, &mut cur_pts)?;
                cur = p3;
            }
            PathSeg::Close => {
                if !cur_pts.is_empty() {
                    out.push(Subpath {
                        pts: std::mem::take(&mut cur_pts),
                        closed: true,
                    });
                }
                cur = start;
            }
        }
    }
    if cur_pts.len() >= 2 {
        out.push(Subpath {
            pts: cur_pts,
            closed: false,
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn flatten_quad(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    tol: f64,
    depth: u8,
    y_clip: Option<f64>,
    budget: &mut FlattenBudget,
    out: &mut Vec<(f64, f64)>,
) -> Result<(), VectorError> {
    if !(p0.0.is_finite()
        && p0.1.is_finite()
        && p1.0.is_finite()
        && p1.1.is_finite()
        && p2.0.is_finite()
        && p2.1.is_finite())
    {
        return Ok(());
    }
    if let Some(max_y) = y_clip
        && ((p0.1 < 0.0 && p1.1 < 0.0 && p2.1 < 0.0)
            || (p0.1 > max_y && p1.1 > max_y && p2.1 > max_y))
    {
        budget.try_take(1)?;
        out.push(p2);
        return Ok(());
    }
    let dx = p0.0 - 2.0 * p1.0 + p2.0;
    let dy = p0.1 - 2.0 * p1.1 + p2.1;
    let err_sq = dx * dx + dy * dy;
    let limit = (4.0 * tol) * (4.0 * tol);
    if depth >= 10 || !err_sq.is_finite() || err_sq <= limit {
        budget.try_take(1)?;
        out.push(p2);
        return Ok(());
    }
    let q0 = ((p0.0 + p1.0) * 0.5, (p0.1 + p1.1) * 0.5);
    let q1 = ((p1.0 + p2.0) * 0.5, (p1.1 + p2.1) * 0.5);
    let mid = ((q0.0 + q1.0) * 0.5, (q0.1 + q1.1) * 0.5);
    flatten_quad(p0, q0, mid, tol, depth + 1, y_clip, budget, out)?;
    flatten_quad(mid, q1, p2, tol, depth + 1, y_clip, budget, out)
}

#[allow(clippy::too_many_arguments)]
fn flatten_cubic(
    p0: (f64, f64),
    p1: (f64, f64),
    p2: (f64, f64),
    p3: (f64, f64),
    tol: f64,
    depth: u8,
    y_clip: Option<f64>,
    budget: &mut FlattenBudget,
    out: &mut Vec<(f64, f64)>,
) -> Result<(), VectorError> {
    if !(p0.0.is_finite()
        && p0.1.is_finite()
        && p1.0.is_finite()
        && p1.1.is_finite()
        && p2.0.is_finite()
        && p2.1.is_finite()
        && p3.0.is_finite()
        && p3.1.is_finite())
    {
        return Ok(());
    }
    if let Some(max_y) = y_clip
        && ((p0.1 < 0.0 && p1.1 < 0.0 && p2.1 < 0.0 && p3.1 < 0.0)
            || (p0.1 > max_y && p1.1 > max_y && p2.1 > max_y && p3.1 > max_y))
    {
        budget.try_take(1)?;
        out.push(p3);
        return Ok(());
    }
    let d1x = 3.0 * p1.0 - 2.0 * p0.0 - p3.0;
    let d1y = 3.0 * p1.1 - 2.0 * p0.1 - p3.1;
    let d2x = 3.0 * p2.0 - p0.0 - 2.0 * p3.0;
    let d2y = 3.0 * p2.1 - p0.1 - 2.0 * p3.1;
    let err1 = d1x * d1x + d1y * d1y;
    let err2 = d2x * d2x + d2y * d2y;
    let err_sq = err1.max(err2);
    let limit = 16.0 * tol * tol;
    if depth >= 10 || !err_sq.is_finite() || err_sq <= limit {
        budget.try_take(1)?;
        out.push(p3);
        return Ok(());
    }
    let m01 = ((p0.0 + p1.0) * 0.5, (p0.1 + p1.1) * 0.5);
    let m12 = ((p1.0 + p2.0) * 0.5, (p1.1 + p2.1) * 0.5);
    let m23 = ((p2.0 + p3.0) * 0.5, (p2.1 + p3.1) * 0.5);
    let q0 = ((m01.0 + m12.0) * 0.5, (m01.1 + m12.1) * 0.5);
    let q1 = ((m12.0 + m23.0) * 0.5, (m12.1 + m23.1) * 0.5);
    let mid = ((q0.0 + q1.0) * 0.5, (q0.1 + q1.1) * 0.5);
    flatten_cubic(p0, m01, q0, mid, tol, depth + 1, y_clip, budget, out)?;
    flatten_cubic(mid, q1, m23, p3, tol, depth + 1, y_clip, budget, out)
}

/// A directed edge sorted top-to-bottom for scanline accumulation.
#[derive(Clone, Copy)]
struct Edge {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    dir: f64,
}

fn push_edge(edges: &mut Vec<Edge>, a: (f64, f64), b: (f64, f64)) {
    if !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite()) {
        return;
    }
    let dy = b.1 - a.1;
    if dy.abs() <= 1e-12 {
        return;
    }
    if dy > 0.0 {
        edges.push(Edge {
            x0: a.0,
            y0: a.1,
            x1: b.0,
            y1: b.1,
            dir: 1.0,
        });
    } else {
        edges.push(Edge {
            x0: b.0,
            y0: b.1,
            x1: a.0,
            y1: a.1,
            dir: -1.0,
        });
    }
}

fn flatten_to_edges(
    segs: &[PathSeg],
    xform: Transform,
    close_open: bool,
    y_clip: Option<f64>,
    budget: &mut FlattenBudget,
) -> Result<Vec<Edge>, VectorError> {
    let subpaths = flatten_path(segs, xform, 0.2, y_clip, budget)?;
    let mut edges = Vec::new();
    for sp in subpaths {
        if sp.pts.len() < 2 {
            continue;
        }
        for pair in sp.pts.windows(2) {
            push_edge(&mut edges, pair[0], pair[1]);
        }
        if (sp.closed || close_open)
            && let (Some(&first), Some(&last)) = (sp.pts.first(), sp.pts.last())
        {
            push_edge(&mut edges, last, first);
        }
    }
    Ok(edges)
}

fn polygons_to_edges(polys: &[Vec<(f64, f64)>], xform: Transform) -> Vec<Edge> {
    let mut edges = Vec::new();
    for poly in polys {
        if poly.len() < 3 {
            continue;
        }
        let first = xform.apply(poly[0].0, poly[0].1);
        let mut prev = first;
        for &pt in &poly[1..] {
            let cur = xform.apply(pt.0, pt.1);
            push_edge(&mut edges, prev, cur);
            prev = cur;
        }
        push_edge(&mut edges, prev, first);
    }
    edges
}

/// Converts a stroked path into filled offset polygons in local user space.
#[allow(clippy::too_many_arguments)]
fn stroke_to_polygons(
    segs: &[PathSeg],
    stroke: &Stroke,
    tol: f64,
    full_xform: Transform,
    width: u32,
    height: u32,
    budget: &mut FlattenBudget,
) -> Result<Vec<Vec<(f64, f64)>>, VectorError> {
    let hw = stroke.width * 0.5;
    if !(hw > 0.0 && hw.is_finite()) {
        return Ok(Vec::new());
    }
    let raw_subpaths = flatten_path(segs, Transform::identity(), tol, None, budget)?;
    let subpaths = if !stroke.dash_array.is_empty() {
        apply_dash_pattern(
            &raw_subpaths,
            &stroke.dash_array,
            stroke.dash_offset,
            hw,
            stroke.miter_limit,
            full_xform,
            width,
            height,
        )
    } else {
        raw_subpaths
    };

    let mut out = Vec::new();
    for sp in subpaths {
        stroke_subpath(
            &sp,
            hw,
            stroke.cap,
            stroke.join,
            stroke.miter_limit,
            budget,
            &mut out,
        )?;
    }
    Ok(out)
}

fn clone_subpaths(subpaths: &[Subpath]) -> Vec<Subpath> {
    subpaths
        .iter()
        .map(|sp| Subpath {
            pts: sp.pts.clone(),
            closed: sp.closed,
        })
        .collect()
}

/// Liang-Barsky parametric clipping of segment `(a, b)` against axis-aligned
/// `rect = (min_x, min_y, max_x, max_y)`, returning `Some((t0, t1))` with
/// `0.0 <= t0 <= t1 <= 1.0`, or `None` if completely outside.
fn clip_segment_liang_barsky(
    a: (f64, f64),
    b: (f64, f64),
    rect: (f64, f64, f64, f64),
) -> Option<(f64, f64)> {
    if !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite()) {
        return None;
    }
    let (min_x, min_y, max_x, max_y) = rect;
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [
        (-dx, a.0 - min_x),
        (dx, max_x - a.0),
        (-dy, a.1 - min_y),
        (dy, max_y - a.1),
    ] {
        if p.abs() <= 1e-18 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    (t0 <= t1 && t0.is_finite() && t1.is_finite()).then_some((t0, t1))
}

/// Advances dash phase `(idx, rem, drawing)` forward by `dist` in O(`pattern.len()`).
fn advance_dash_phase(
    pattern: &[f64],
    cycle: f64,
    idx: &mut usize,
    rem: &mut f64,
    drawing: &mut bool,
    dist: f64,
) {
    if !dist.is_finite() || dist <= 0.0 {
        return;
    }
    let mut skip = dist.rem_euclid(cycle);
    if !skip.is_finite() {
        *idx = 0;
        *rem = pattern[0];
        *drawing = true;
        return;
    }
    if skip < *rem {
        *rem -= skip;
        return;
    }
    skip -= *rem;
    for _ in 0..=pattern.len() {
        *idx = (*idx + 1) % pattern.len();
        if skip <= pattern[*idx] {
            *rem = (pattern[*idx] - skip).max(0.0);
            *drawing = idx.is_multiple_of(2);
            return;
        }
        skip -= pattern[*idx];
    }
    *rem = pattern[*idx];
    *drawing = idx.is_multiple_of(2);
}

#[allow(clippy::too_many_arguments)]
fn apply_dash_pattern(
    subpaths: &[Subpath],
    dash_array: &[f64],
    dash_offset: f64,
    hw: f64,
    miter_limit: f64,
    full_xform: Transform,
    width: u32,
    height: u32,
) -> Vec<Subpath> {
    // Reject/ignore any dash array containing negative or non-finite values.
    if dash_array.is_empty() || dash_array.iter().any(|d| !d.is_finite() || *d < 0.0) {
        return clone_subpaths(subpaths);
    }
    let mut pattern: Vec<f64> = dash_array.to_vec();
    if pattern.len() % 2 == 1 {
        pattern.extend_from_within(..);
    }
    let mut cycle: f64 = pattern.iter().sum();
    if !cycle.is_finite() || cycle <= 0.0 {
        return clone_subpaths(subpaths);
    }

    let [a, b, c, d, _, _] = full_xform.0;
    let dev_scale = a.hypot(b).max(c.hypot(d));
    if !dev_scale.is_finite() || dev_scale <= 1e-12 {
        return Vec::new();
    }

    // Clamp dash cycle length to a sensible minimum in device space so tiny
    // periods cannot trigger millions of sub-pixel iterations.
    let min_user_cycle = (MIN_DEVICE_DASH_CYCLE / dev_scale).max(1e-6);
    if cycle < min_user_cycle {
        let scale_up = min_user_cycle / cycle;
        for entry in &mut pattern {
            *entry *= scale_up;
        }
        cycle = pattern.iter().sum();
        if !cycle.is_finite() || cycle <= 0.0 {
            return clone_subpaths(subpaths);
        }
    }

    let safe_offset = if dash_offset.is_finite() {
        dash_offset
    } else {
        0.0
    };

    // Padded device-space viewport for pre-dash culling/clipping.
    let max_pad = (f64::from(width.max(height)) * 2.0 + 64.0).min(8192.0);
    let pad_px = (hw * dev_scale * miter_limit.clamp(1.0, 10.0) + 4.0).clamp(4.0, max_pad);
    let clip_rect = (
        -pad_px,
        -pad_px,
        f64::from(width) + pad_px,
        f64::from(height) + pad_px,
    );

    let mut out = Vec::new();
    let mut iterations = 0usize;

    for sp in subpaths {
        if sp.pts.len() < 2 {
            continue;
        }
        let mut pts = sp.pts.clone();
        if sp.closed
            && let (Some(&first), Some(&last)) = (pts.first(), pts.last())
            && (first.0 - last.0).hypot(first.1 - last.1) > 1e-9
        {
            pts.push(first);
        }

        // Advance pattern to initial normalized offset (bounded to `pattern.len()` steps).
        let mut offset = safe_offset.rem_euclid(cycle);
        let mut idx = 0usize;
        for _ in 0..pattern.len() {
            if offset <= pattern[idx] {
                break;
            }
            offset -= pattern[idx];
            idx = (idx + 1) % pattern.len();
        }
        let mut rem = (pattern[idx] - offset).max(0.0);
        let mut drawing = idx.is_multiple_of(2);
        let mut cur_dash: Vec<(f64, f64)> = Vec::new();

        for pair in pts.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            if !(p0.0.is_finite() && p0.1.is_finite() && p1.0.is_finite() && p1.1.is_finite()) {
                continue;
            }
            let raw_len = (p1.0 - p0.0).hypot(p1.1 - p0.1);
            if !raw_len.is_finite() || raw_len <= 1e-12 {
                continue;
            }

            let da = full_xform.apply(p0.0, p0.1);
            let db = full_xform.apply(p1.0, p1.1);
            let Some((t0, t1)) = clip_segment_liang_barsky(da, db, clip_rect) else {
                // Entire segment lies outside the padded viewport: cull in O(1).
                if drawing && cur_dash.len() >= 2 {
                    out.push(Subpath {
                        pts: std::mem::take(&mut cur_dash),
                        closed: false,
                    });
                } else {
                    cur_dash.clear();
                }
                advance_dash_phase(&pattern, cycle, &mut idx, &mut rem, &mut drawing, raw_len);
                continue;
            };

            if t0 > 0.0 {
                if drawing && cur_dash.len() >= 2 {
                    out.push(Subpath {
                        pts: std::mem::take(&mut cur_dash),
                        closed: false,
                    });
                } else {
                    cur_dash.clear();
                }
                advance_dash_phase(
                    &pattern,
                    cycle,
                    &mut idx,
                    &mut rem,
                    &mut drawing,
                    raw_len * t0,
                );
            }

            let mut ax = if t0 == 0.0 {
                p0.0
            } else {
                p0.0 + (p1.0 - p0.0) * t0
            };
            let mut ay = if t0 == 0.0 {
                p0.1
            } else {
                p0.1 + (p1.1 - p0.1) * t0
            };
            let bx = if t1 == 1.0 {
                p1.0
            } else {
                p0.0 + (p1.0 - p0.0) * t1
            };
            let by = if t1 == 1.0 {
                p1.1
            } else {
                p0.1 + (p1.1 - p0.1) * t1
            };

            let mut seg_len = (bx - ax).hypot(by - ay);
            if seg_len.is_finite() && seg_len > 1e-12 {
                if drawing && cur_dash.is_empty() {
                    cur_dash.push((ax, ay));
                }
                while seg_len > 1e-12 {
                    iterations += 1;
                    if iterations > MAX_DASH_ITERATIONS || out.len() >= MAX_DASH_SUBPATHS {
                        if drawing && cur_dash.len() >= 2 && out.len() < MAX_DASH_SUBPATHS {
                            out.push(Subpath {
                                pts: cur_dash,
                                closed: false,
                            });
                        }
                        return out;
                    }
                    if rem <= 1e-12 {
                        if drawing && cur_dash.len() >= 2 {
                            out.push(Subpath {
                                pts: std::mem::take(&mut cur_dash),
                                closed: false,
                            });
                        } else {
                            cur_dash.clear();
                        }
                        idx = (idx + 1) % pattern.len();
                        drawing = idx.is_multiple_of(2);
                        rem = pattern[idx];
                        if drawing {
                            cur_dash.push((ax, ay));
                        }
                        continue;
                    }
                    if seg_len < rem {
                        rem -= seg_len;
                        if drawing {
                            cur_dash.push((bx, by));
                        }
                        seg_len = 0.0;
                    } else {
                        let frac = rem / seg_len;
                        let nx = ax + (bx - ax) * frac;
                        let ny = ay + (by - ay) * frac;
                        if drawing {
                            cur_dash.push((nx, ny));
                            if cur_dash.len() >= 2 {
                                out.push(Subpath {
                                    pts: std::mem::take(&mut cur_dash),
                                    closed: false,
                                });
                            } else {
                                cur_dash.clear();
                            }
                        }
                        ax = nx;
                        ay = ny;
                        let next_len = seg_len - rem;
                        if !next_len.is_finite() || next_len >= seg_len {
                            break;
                        }
                        seg_len = next_len;
                        idx = (idx + 1) % pattern.len();
                        drawing = idx.is_multiple_of(2);
                        rem = pattern[idx];
                        if drawing {
                            cur_dash.push((ax, ay));
                        }
                    }
                }
            }

            if t1 < 1.0 {
                if drawing && cur_dash.len() >= 2 {
                    out.push(Subpath {
                        pts: std::mem::take(&mut cur_dash),
                        closed: false,
                    });
                } else {
                    cur_dash.clear();
                }
                advance_dash_phase(
                    &pattern,
                    cycle,
                    &mut idx,
                    &mut rem,
                    &mut drawing,
                    raw_len * (1.0 - t1),
                );
            }
        }
        if drawing && cur_dash.len() >= 2 && out.len() < MAX_DASH_SUBPATHS {
            out.push(Subpath {
                pts: cur_dash,
                closed: false,
            });
        }
    }
    out
}

fn stroke_subpath(
    sp: &Subpath,
    hw: f64,
    cap: LineCap,
    join: LineJoin,
    miter_limit: f64,
    budget: &mut FlattenBudget,
    out: &mut Vec<Vec<(f64, f64)>>,
) -> Result<(), VectorError> {
    // Deduplicate consecutive identical points.
    let mut pts: Vec<(f64, f64)> = Vec::with_capacity(sp.pts.len());
    for &p in &sp.pts {
        if pts
            .last()
            .is_none_or(|&prev| (p.0 - prev.0).hypot(p.1 - prev.1) > 1e-9)
        {
            pts.push(p);
        }
    }
    if sp.closed
        && pts.len() > 2
        && let (Some(&first), Some(&last)) = (pts.first(), pts.last())
        && (first.0 - last.0).hypot(first.1 - last.1) <= 1e-9
    {
        pts.pop();
    }
    if pts.is_empty() {
        return Ok(());
    }
    if pts.len() == 1 {
        // Zero-length subpath: draw cap only for Round/Square.
        let p = pts[0];
        match cap {
            LineCap::Butt => {}
            LineCap::Square => {
                budget.try_take(4)?;
                out.push(vec![
                    (p.0 - hw, p.1 - hw),
                    (p.0 + hw, p.1 - hw),
                    (p.0 + hw, p.1 + hw),
                    (p.0 - hw, p.1 + hw),
                ]);
            }
            LineCap::Round => {
                budget.try_take(16)?;
                let mut ring = Vec::with_capacity(16);
                for i in 0..16 {
                    let a = (i as f64 / 16.0) * 2.0 * PI;
                    ring.push((p.0 + hw * a.cos(), p.1 + hw * a.sin()));
                }
                out.push(ring);
            }
        }
        return Ok(());
    }
    budget.try_take(pts.len())?;

    // Build segment tangent and left-normal vectors.
    let seg_count = if sp.closed { pts.len() } else { pts.len() - 1 };
    let mut normals = Vec::with_capacity(seg_count);
    let mut tangents = Vec::with_capacity(seg_count);
    for i in 0..seg_count {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len = dx.hypot(dy).max(1e-12);
        let tx = dx / len;
        let ty = dy / len;
        tangents.push((tx, ty));
        normals.push((-ty, tx));
    }

    let mut left: Vec<(f64, f64)> = Vec::new();
    let mut right: Vec<(f64, f64)> = Vec::new();

    if sp.closed {
        for i in 0..seg_count {
            let prev = (i + seg_count - 1) % seg_count;
            let p = pts[i];
            let n1 = normals[prev];
            let n2 = normals[i];
            let cross = tangents[prev].0 * tangents[i].1 - tangents[prev].1 * tangents[i].0;
            add_join(&mut left, p, n1, n2, hw, join, miter_limit, cross < 0.0);
            add_join(
                &mut right,
                p,
                (-n1.0, -n1.1),
                (-n2.0, -n2.1),
                hw,
                join,
                miter_limit,
                cross > 0.0,
            );
        }
        right.reverse();
        out.push(left);
        out.push(right);
    } else {
        // Open subpath: build one combined closed contour (left forward -> end cap -> right backward -> start cap).
        let p_start = pts[0];
        let n_start = normals[0];
        left.push((p_start.0 + n_start.0 * hw, p_start.1 + n_start.1 * hw));
        right.push((p_start.0 - n_start.0 * hw, p_start.1 - n_start.1 * hw));

        for i in 1..seg_count {
            let p = pts[i];
            let n1 = normals[i - 1];
            let n2 = normals[i];
            let cross = tangents[i - 1].0 * tangents[i].1 - tangents[i - 1].1 * tangents[i].0;
            add_join(&mut left, p, n1, n2, hw, join, miter_limit, cross < 0.0);
            add_join(
                &mut right,
                p,
                (-n1.0, -n1.1),
                (-n2.0, -n2.1),
                hw,
                join,
                miter_limit,
                cross > 0.0,
            );
        }

        let p_end = pts[pts.len() - 1];
        let n_end = normals[seg_count - 1];
        let t_end = tangents[seg_count - 1];
        left.push((p_end.0 + n_end.0 * hw, p_end.1 + n_end.1 * hw));
        right.push((p_end.0 - n_end.0 * hw, p_end.1 - n_end.1 * hw));

        add_cap(&mut left, p_end, n_end, t_end, hw, cap);
        for &pt in right.iter().rev() {
            left.push(pt);
        }
        let t_start = tangents[0];
        add_cap(
            &mut left,
            p_start,
            (-n_start.0, -n_start.1),
            (-t_start.0, -t_start.1),
            hw,
            cap,
        );
        out.push(left);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn add_join(
    contour: &mut Vec<(f64, f64)>,
    p: (f64, f64),
    n1: (f64, f64),
    n2: (f64, f64),
    hw: f64,
    join: LineJoin,
    miter_limit: f64,
    is_outer: bool,
) {
    let p1 = (p.0 + n1.0 * hw, p.1 + n1.1 * hw);
    let p2 = (p.0 + n2.0 * hw, p.1 + n2.1 * hw);
    let dot = (n1.0 * n2.0 + n1.1 * n2.1).clamp(-1.0, 1.0);
    if dot > 0.9999 {
        contour.push(p2);
        return;
    }
    if !is_outer {
        // Inner side of bend: bevel through the vertex to avoid loops.
        contour.push(p1);
        contour.push(p);
        contour.push(p2);
        return;
    }
    contour.push(p1);
    match join {
        LineJoin::Bevel => {
            contour.push(p2);
        }
        LineJoin::Miter => {
            let denom = 1.0 + dot;
            let ratio_sq = if denom > 1e-12 {
                2.0 / denom
            } else {
                f64::INFINITY
            };
            if ratio_sq <= miter_limit * miter_limit {
                let scale = hw / denom;
                contour.push((p.0 + (n1.0 + n2.0) * scale, p.1 + (n1.1 + n2.1) * scale));
            }
            contour.push(p2);
        }
        LineJoin::Round => {
            let a1 = n1.1.atan2(n1.0);
            let a2 = n2.1.atan2(n2.0);
            let mut delta = a2 - a1;
            if delta > PI {
                delta -= 2.0 * PI;
            } else if delta < -PI {
                delta += 2.0 * PI;
            }
            let steps = ((delta.abs() / (PI / 8.0)).ceil() as usize).clamp(2, 16);
            for k in 1..steps {
                let ang = a1 + delta * (k as f64 / steps as f64);
                contour.push((p.0 + hw * ang.cos(), p.1 + hw * ang.sin()));
            }
            contour.push(p2);
        }
    }
}

fn add_cap(
    contour: &mut Vec<(f64, f64)>,
    p: (f64, f64),
    normal: (f64, f64),
    tangent: (f64, f64),
    hw: f64,
    cap: LineCap,
) {
    match cap {
        LineCap::Butt => {}
        LineCap::Square => {
            let ext_x = tangent.0 * hw;
            let ext_y = tangent.1 * hw;
            contour.push((p.0 + normal.0 * hw + ext_x, p.1 + normal.1 * hw + ext_y));
            contour.push((p.0 - normal.0 * hw + ext_x, p.1 - normal.1 * hw + ext_y));
        }
        LineCap::Round => {
            let start = normal.1.atan2(normal.0);
            // Sweep toward `tangent` by pi radians.
            let cross = normal.0 * tangent.1 - normal.1 * tangent.0;
            let dir = if cross >= 0.0 { 1.0 } else { -1.0 };
            const STEPS: usize = 8;
            for k in 1..STEPS {
                let ang = start + dir * PI * (k as f64 / STEPS as f64);
                contour.push((p.0 + hw * ang.cos(), p.1 + hw * ang.sin()));
            }
        }
    }
}

/// Evaluates solid or gradient paint at pixel centers `(x + 0.5, y + 0.5)`.
enum PaintSampler<'a> {
    Solid(Color),
    Linear {
        grad: &'a LinearGradient,
        inv: Option<Transform>,
        dx: f64,
        dy: f64,
        len_sq: f64,
    },
    Radial {
        grad: &'a RadialGradient,
        inv: Option<Transform>,
    },
}

impl<'a> PaintSampler<'a> {
    fn new(paint: &'a Paint, pixel_from_local: Transform, local_bounds: Option<[f64; 4]>) -> Self {
        match paint {
            Paint::Solid(c) => Self::Solid(*c),
            Paint::LinearGradient(g) => {
                let obb = obb_transform(g.units, local_bounds);
                let inv = pixel_from_local
                    .multiply(obb)
                    .multiply(g.transform)
                    .inverse();
                let dx = g.x2 - g.x1;
                let dy = g.y2 - g.y1;
                Self::Linear {
                    grad: g,
                    inv,
                    dx,
                    dy,
                    len_sq: dx * dx + dy * dy,
                }
            }
            Paint::RadialGradient(g) => {
                let obb = obb_transform(g.units, local_bounds);
                let inv = pixel_from_local
                    .multiply(obb)
                    .multiply(g.transform)
                    .inverse();
                Self::Radial { grad: g, inv }
            }
        }
    }

    fn sample(&self, px: f64, py: f64) -> Color {
        match self {
            Self::Solid(c) => *c,
            Self::Linear {
                grad,
                inv,
                dx,
                dy,
                len_sq,
            } => {
                let Some(inv) = inv else {
                    return sample_gradient_stops(&grad.stops, 0.0, grad.spread);
                };
                if *len_sq <= 1e-18 {
                    return sample_gradient_stops(&grad.stops, 0.0, grad.spread);
                }
                let (gx, gy) = inv.apply(px, py);
                let t = ((gx - grad.x1) * dx + (gy - grad.y1) * dy) / len_sq;
                sample_gradient_stops(&grad.stops, t, grad.spread)
            }
            Self::Radial { grad, inv } => {
                let Some(inv) = inv else {
                    return sample_gradient_stops(&grad.stops, 0.0, grad.spread);
                };
                if grad.r <= 1e-12 {
                    return sample_gradient_stops(&grad.stops, 1.0, grad.spread);
                }
                let (gx, gy) = inv.apply(px, py);
                let t = radial_t(gx, gy, grad.cx, grad.cy, grad.r, grad.fx, grad.fy);
                sample_gradient_stops(&grad.stops, t, grad.spread)
            }
        }
    }
}

fn obb_transform(units: GradientUnits, bounds: Option<[f64; 4]>) -> Transform {
    match (units, bounds) {
        (GradientUnits::ObjectBoundingBox, Some([x0, y0, x1, y1])) => {
            Transform([x1 - x0, 0.0, 0.0, y1 - y0, x0, y0])
        }
        _ => Transform::identity(),
    }
}

fn radial_t(gx: f64, gy: f64, cx: f64, cy: f64, r: f64, fx_in: f64, fy_in: f64) -> f64 {
    let mut fdx = fx_in - cx;
    let mut fdy = fy_in - cy;
    let fdist = fdx.hypot(fdy);
    if fdist <= 1e-9 {
        return (gx - cx).hypot(gy - cy) / r;
    }
    // Clamp focal point strictly inside the outer circle per SVG spec.
    if fdist >= r * 0.999 {
        let s = (r * 0.999) / fdist;
        fdx *= s;
        fdy *= s;
    }
    let fx = cx + fdx;
    let fy = cy + fdy;
    let dx = gx - fx;
    let dy = gy - fy;
    let cdx = cx - fx;
    let cdy = cy - fy;
    // Solve |P - (F + t*(C - F))|^2 = (t * r)^2 for t >= 0.
    let a = cdx * cdx + cdy * cdy - r * r;
    let b = -2.0 * (dx * cdx + dy * cdy);
    let c = dx * dx + dy * dy;
    let disc = (b * b - 4.0 * a * c).max(0.0);
    if a.abs() <= 1e-12 {
        return if b.abs() > 1e-12 { -c / b } else { 0.0 };
    }
    let sqrt_d = disc.sqrt();
    let t1 = (-b - sqrt_d) / (2.0 * a);
    let t2 = (-b + sqrt_d) / (2.0 * a);
    t1.max(t2).max(0.0)
}

/// Rasterizes a single [`ClipPath`] (union of its child paths) into reusable `mask`.
fn rasterize_single_clip(
    clip: &ClipPath,
    root_xform: Transform,
    w: usize,
    h: usize,
    deltas: &mut [f64],
    mask: &mut [u8],
    budget: &mut FlattenBudget,
) -> Result<(), VectorError> {
    let clip_xform = root_xform.multiply(clip.transform);
    for (cpath, rule) in clip.paths.iter() {
        let edges = flatten_to_edges(cpath, clip_xform, true, Some(h as f64), budget)?;
        accumulate_mask(&edges, *rule, w, h, deltas, mask);
    }
    Ok(())
}

/// Analytic scanline signed-area coverage accumulator (processes in 64-row strips
/// using caller-provided `deltas` to bound temporary memory even at 4096×4096).
fn rasterize_fill(
    edges: &[Edge],
    rule: FillRule,
    sampler: &PaintSampler<'_>,
    opacity: f32,
    clip_mask: Option<&[u8]>,
    deltas: &mut [f64],
    image: &mut Rgba8,
) {
    if edges.is_empty() || opacity <= 0.0 {
        return;
    }
    let w = image.width as usize;
    let h = image.height as usize;
    let (y_min, y_max) = edge_y_bounds(edges, h);
    if y_min >= y_max {
        return;
    }

    let stride = w + 1;

    let mut sy0 = y_min;
    while sy0 < y_max {
        let sy1 = (sy0 + STRIP_HEIGHT).min(y_max);
        let rows = sy1 - sy0;
        deltas[..stride * rows].fill(0.0);

        accumulate_strip(edges, sy0, sy1, w, deltas);

        for local_y in 0..rows {
            let py = sy0 + local_y;
            let row_d = &deltas[local_y * stride..(local_y + 1) * stride];
            let mut acc = 0.0_f64;
            let row_px = py * w;
            for (px, &d) in row_d.iter().take(w).enumerate() {
                acc += d;
                let cov = coverage_from_winding(acc, rule);
                if cov <= 1e-4 {
                    continue;
                }
                let mut alpha = cov as f32 * opacity;
                if let Some(mask) = clip_mask {
                    let m = mask[row_px + px];
                    if m == 0 {
                        continue;
                    }
                    alpha *= f32::from(m) / 255.0;
                }
                let color = sampler.sample(px as f64 + 0.5, py as f64 + 0.5);
                let sa = (f32::from(color.a) / 255.0) * alpha;
                if sa <= 1e-4 {
                    continue;
                }
                let dst_idx = (row_px + px) * 4;
                blend_source_over(&mut image.data[dst_idx..dst_idx + 4], color, sa);
            }
        }
        sy0 = sy1;
    }
}

fn accumulate_mask(
    edges: &[Edge],
    rule: FillRule,
    w: usize,
    h: usize,
    deltas: &mut [f64],
    mask: &mut [u8],
) {
    if edges.is_empty() {
        return;
    }
    let (y_min, y_max) = edge_y_bounds(edges, h);
    if y_min >= y_max {
        return;
    }
    let stride = w + 1;

    let mut sy0 = y_min;
    while sy0 < y_max {
        let sy1 = (sy0 + STRIP_HEIGHT).min(y_max);
        let rows = sy1 - sy0;
        deltas[..stride * rows].fill(0.0);

        accumulate_strip(edges, sy0, sy1, w, deltas);

        for local_y in 0..rows {
            let py = sy0 + local_y;
            let row_d = &deltas[local_y * stride..(local_y + 1) * stride];
            let mut acc = 0.0_f64;
            let row_px = py * w;
            for (px, &d) in row_d.iter().take(w).enumerate() {
                acc += d;
                let cov = coverage_from_winding(acc, rule);
                if cov > 0.0 {
                    let val = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
                    let slot = &mut mask[row_px + px];
                    *slot = (*slot).max(val);
                }
            }
        }
        sy0 = sy1;
    }
}

fn edge_y_bounds(edges: &[Edge], h: usize) -> (usize, usize) {
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for e in edges {
        min_y = min_y.min(e.y0);
        max_y = max_y.max(e.y1);
    }
    let y0 = (min_y.floor().max(0.0) as usize).min(h);
    let y1 = (max_y.ceil().max(0.0) as usize).min(h);
    (y0, y1)
}

fn accumulate_strip(edges: &[Edge], sy0: usize, sy1: usize, w: usize, deltas: &mut [f64]) {
    let stride = w + 1;
    let wf = w as f64;
    let sy0_f = sy0 as f64;
    let sy1_f = sy1 as f64;

    for e in edges {
        if e.y1 <= sy0_f || e.y0 >= sy1_f {
            continue;
        }
        let inv_dy = 1.0 / (e.y1 - e.y0);
        let dx_dy = (e.x1 - e.x0) * inv_dy;

        let cy0 = e.y0.max(sy0_f);
        let cy1 = e.y1.min(sy1_f);
        let row_start = (cy0.floor() as usize).clamp(sy0, sy1.saturating_sub(1));
        let row_end = (cy1.ceil() as usize).clamp(row_start, sy1);

        for row in row_start..row_end {
            let ry0 = cy0.max(row as f64);
            let ry1 = cy1.min((row + 1) as f64);
            let seg_h = ry1 - ry0;
            if seg_h <= 1e-12 {
                continue;
            }
            let h = seg_h * e.dir;
            let ax = e.x0 + (ry0 - e.y0) * dx_dy;
            let bx = e.x0 + (ry1 - e.y0) * dx_dy;
            let row_d = &mut deltas[(row - sy0) * stride..(row - sy0 + 1) * stride];

            let (lx, rx) = if ax <= bx { (ax, bx) } else { (bx, ax) };
            if rx <= 0.0 {
                row_d[0] += h;
                continue;
            }
            if lx >= wf {
                continue;
            }
            let dx = rx - lx;
            if dx <= 1e-12 {
                let ix = lx.floor() as isize;
                if ix < 0 {
                    row_d[0] += h;
                } else if (ix as usize) < w {
                    let idx = ix as usize;
                    let frac = lx - (idx as f64);
                    row_d[idx] += h * (1.0 - frac);
                    row_d[idx + 1] += h * frac;
                }
                continue;
            }
            if lx < 0.0 {
                row_d[0] += h * (-lx / dx);
            }
            let cx0 = lx.max(0.0);
            let cx1 = rx.min(wf);
            let mut ix = (cx0.floor() as usize).min(w);
            while ix < w && (ix as f64) < cx1 {
                let x0 = cx0.max(ix as f64);
                let x1 = cx1.min((ix + 1) as f64);
                let part_h = h * ((x1 - x0) / dx);
                let xm = 0.5 * (x0 + x1) - (ix as f64);
                row_d[ix] += part_h * (1.0 - xm);
                row_d[ix + 1] += part_h * xm;
                ix += 1;
            }
        }
    }
}

#[inline]
fn coverage_from_winding(winding: f64, rule: FillRule) -> f64 {
    match rule {
        FillRule::NonZero => winding.abs().min(1.0),
        FillRule::EvenOdd => {
            let m = winding.abs() % 2.0;
            if m > 1.0 { 2.0 - m } else { m }
        }
    }
}

#[inline]
fn blend_source_over(dst: &mut [u8], src: Color, sa: f32) {
    let sa = sa.clamp(0.0, 1.0);
    if sa >= 0.9999 {
        dst[0] = src.r;
        dst[1] = src.g;
        dst[2] = src.b;
        dst[3] = 255;
        return;
    }
    let da = f32::from(dst[3]) / 255.0;
    let inv_sa = 1.0 - sa;
    let out_a = sa + da * inv_sa;
    if out_a <= 1e-6 {
        return;
    }
    let inv_out = 1.0 / out_a;
    dst[0] = ((f32::from(src.r) * sa + f32::from(dst[0]) * da * inv_sa) * inv_out)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[1] = ((f32::from(src.g) * sa + f32::from(dst[1]) * da * inv_sa) * inv_out)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[2] = ((f32::from(src.b) * sa + f32::from(dst[2]) * da * inv_sa) * inv_out)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[allow(clippy::too_many_arguments)]
fn blit_image(
    x: f64,
    y: f64,
    dst_w: f64,
    dst_h: f64,
    src_w: u32,
    src_h: u32,
    rgba: &[u8],
    xform: Transform,
    opacity: f32,
    image: &mut Rgba8,
) {
    let expected = (src_w as usize)
        .saturating_mul(src_h as usize)
        .saturating_mul(4);
    if src_w == 0 || src_h == 0 || rgba.len() < expected {
        return;
    }
    let Some(inv) = xform.inverse() else { return };
    let corners = [
        xform.apply(x, y),
        xform.apply(x + dst_w, y),
        xform.apply(x + dst_w, y + dst_h),
        xform.apply(x, y + dst_h),
    ];
    let min_x = corners
        .iter()
        .map(|p| p.0)
        .fold(f64::INFINITY, f64::min)
        .floor()
        .max(0.0) as u32;
    let max_x = corners
        .iter()
        .map(|p| p.0)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .min(f64::from(image.width)) as u32;
    let min_y = corners
        .iter()
        .map(|p| p.1)
        .fold(f64::INFINITY, f64::min)
        .floor()
        .max(0.0) as u32;
    let max_y = corners
        .iter()
        .map(|p| p.1)
        .fold(f64::NEG_INFINITY, f64::max)
        .ceil()
        .min(f64::from(image.height)) as u32;

    let w = image.width as usize;
    for py in min_y..max_y {
        for px in min_x..max_x {
            let (lx, ly) = inv.apply(f64::from(px) + 0.5, f64::from(py) + 0.5);
            let u = (lx - x) / dst_w;
            let v = (ly - y) / dst_h;
            if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                continue;
            }
            let sx = ((u * f64::from(src_w)).floor() as u32).min(src_w - 1);
            let sy = ((v * f64::from(src_h)).floor() as u32).min(src_h - 1);
            let sidx = ((sy as usize) * (src_w as usize) + (sx as usize)) * 4;
            let color = Color::rgba(rgba[sidx], rgba[sidx + 1], rgba[sidx + 2], rgba[sidx + 3]);
            let sa = (f32::from(color.a) / 255.0) * opacity;
            if sa > 1e-4 {
                let didx = ((py as usize) * w + (px as usize)) * 4;
                blend_source_over(&mut image.data[didx..didx + 4], color, sa);
            }
        }
    }
}
