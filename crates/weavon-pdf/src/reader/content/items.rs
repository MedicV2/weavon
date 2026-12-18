use std::ops::Range;

use weavon_pages::{
    Color, Fill, FillRule, Glyph, GlyphRun, PageImage, PageItem, PathOp, Point, Rect, Stroke,
    TextRenderMode, Transform2D, VectorPath, WritingDirection,
};

use super::*;

const MAX_PAGE_ITEM_BYTES: usize = 64 << 20;
const ITEM_BYTES: usize = size_of::<PageItem>();
const OP_BYTES: usize = size_of::<PathOp>();
const GLYPH_BYTES: usize = size_of::<Glyph>();
const DASH_BYTES: usize = size_of::<f32>();

type PaintOperator = fn(&mut Interpreter<'_, '_>, &[u8], &[Object], &Rc<Dict>) -> Result<()>;

/// The page item code. The interpreter calls it only through the
/// [`Geometry`] that the page reader makes, so a program that reads only
/// text does not link this code.
pub(super) struct Recorder {
    pub(super) push_segment: fn(&mut Interpreter<'_, '_>, Segment),
    pub(super) finish_path: fn(&mut Interpreter<'_, '_>, Option<&Painting>),
    pub(super) paint_operator: PaintOperator,
    pub(super) clip_to_form: fn(&mut Interpreter<'_, '_>, [f64; 4]),
    pub(super) record_image: fn(&mut Interpreter<'_, '_>, &str, (u32, u32)),
    pub(super) start_glyphs: fn(&Interpreter<'_, '_>, &Font) -> Option<ShownGlyphs>,
    pub(super) push_glyph: fn(&mut ShownGlyphs, &mut Geometry, u32, Range<usize>, Place) -> bool,
    pub(super) record_text: fn(&mut Interpreter<'_, '_>, &Font, &str, Option<ShownGlyphs>, bool),
}

static RECORDER: Recorder = Recorder {
    push_segment: |interpreter, segment| interpreter.push_segment(segment),
    finish_path: |interpreter, painting| interpreter.finish_path(painting),
    paint_operator: |interpreter, operator, operands, resources| {
        interpreter.paint_operator(operator, operands, resources)
    },
    clip_to_form: |interpreter, bbox| interpreter.clip_to_form(bbox),
    record_image: |interpreter, key, size| interpreter.record_image(key, size),
    start_glyphs: |interpreter, font| interpreter.start_glyphs(font),
    push_glyph: ShownGlyphs::push,
    record_text: |interpreter, font, text, shown, from_actual_text| {
        interpreter.record_text(font, text, shown, from_actual_text)
    },
};

pub(super) struct Geometry {
    pub(super) recorder: &'static Recorder,
    page_to_display: Matrix,
    bytes_left: usize,
    clip_pending: bool,
    pub(super) items: Vec<PageItem>,
}

impl Geometry {
    pub(super) fn new(page_to_display: Transform2D, max_output: usize) -> Self {
        Self {
            recorder: &RECORDER,
            page_to_display: page_to_display.coefficients().map(f64::from),
            bytes_left: MAX_PAGE_ITEM_BYTES.min(max_output),
            clip_pending: false,
            items: Vec::new(),
        }
    }

    fn take(&mut self, bytes: usize) -> bool {
        match self.bytes_left.checked_sub(bytes) {
            Some(left) => {
                self.bytes_left = left;
                true
            }
            None => {
                self.bytes_left = 0;
                false
            }
        }
    }
}

#[derive(Clone)]
enum ColorSpace {
    Gray,
    Rgb,
    Cmyk,
    Tint(Option<Rc<Tint>>),
    Other,
}

struct Tint {
    function: Rc<Function>,
    alternate: ColorSpace,
}

impl ColorSpace {
    fn named(family: &str) -> Self {
        weavon_ast::match_name! { family,
            "DeviceGray" | "CalGray" => Self::Gray,
            "DeviceRGB" | "CalRGB" => Self::Rgb,
            "DeviceCMYK" => Self::Cmyk,
            _ => Self::Other,
        }
    }

    fn color(&self, values: &[f64]) -> Option<Color> {
        match (self, values) {
            (Self::Gray, [level, ..]) => Some(Color::Gray {
                level: byte(*level),
            }),
            (Self::Rgb, [r, g, b, ..]) => Some(Color::Rgba {
                r: byte(*r),
                g: byte(*g),
                b: byte(*b),
                a: 255,
            }),
            (Self::Cmyk, [c, m, y, k, ..]) => Some(Color::Cmyk {
                c: byte(*c),
                m: byte(*m),
                y: byte(*y),
                k: byte(*k),
            }),
            _ => None,
        }
    }
}

fn tint_color(tint: Option<&Tint>, value: f64, steps_left: &mut usize) -> Color {
    tint.and_then(|tint| {
        let values = tint.function.eval(value, steps_left)?;
        tint.alternate.color(&values)
    })
    .unwrap_or_else(|| Color::Gray {
        level: 255 - byte(value),
    })
}

fn byte(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[derive(Clone)]
struct Brush {
    space: ColorSpace,
    color: Color,
}

impl Brush {
    fn device(space: ColorSpace, values: &[f64]) -> Self {
        let color = space.color(values).unwrap_or(Color::BLACK);
        Self { space, color }
    }

    /// A `/Separation` space starts at the tint 1.0 (ISO 32000-1, 8.6.8).
    fn new(space: ColorSpace, steps_left: &mut usize) -> Self {
        let color = match &space {
            ColorSpace::Tint(tint) => tint_color(tint.as_deref(), 1.0, steps_left),
            _ => Color::BLACK,
        };
        Self { space, color }
    }

    fn set(&mut self, values: &[f64], steps_left: &mut usize) {
        let color = match &self.space {
            ColorSpace::Tint(tint) => values
                .first()
                .map(|&value| tint_color(tint.as_deref(), value, steps_left)),
            space => space.color(values),
        };
        self.color = color.unwrap_or(self.color);
    }
}

fn device_space(document: &mut Document<'_>, entry: &Object) -> Result<ColorSpace> {
    if let Some(family) = entry.as_name() {
        return Ok(ColorSpace::named(family));
    }
    let Some(array) = entry.as_array() else {
        return Ok(ColorSpace::Other);
    };
    Ok(match array.first().and_then(Object::as_name) {
        Some("ICCBased") => {
            let profile = match array.get(1) {
                Some(profile) => document.resolve(profile)?,
                None => Object::Null,
            };
            let components = match &profile {
                Object::Stream(profile) => document.lookup(&profile.dict, "N")?.as_i64(),
                _ => None,
            };
            match components {
                Some(1) => ColorSpace::Gray,
                Some(3) => ColorSpace::Rgb,
                Some(4) => ColorSpace::Cmyk,
                _ => ColorSpace::Other,
            }
        }
        Some(family) => ColorSpace::named(family),
        None => ColorSpace::Other,
    })
}

#[derive(Clone)]
pub(super) struct Paint {
    fill: Brush,
    stroke: Brush,
    fill_alpha: f32,
    stroke_alpha: f32,
    line_width: f64,
    dash: Rc<[f64]>,
    dash_phase: f64,
    render_mode: TextRenderMode,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            fill: Brush::device(ColorSpace::Gray, &[]),
            stroke: Brush::device(ColorSpace::Gray, &[]),
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            line_width: 1.0,
            dash: Rc::from([]),
            dash_phase: 0.0,
            render_mode: TextRenderMode::Fill,
        }
    }
}

pub(super) enum Segment {
    Move((f64, f64)),
    Line((f64, f64)),
    Cubic([(f64, f64); 3]),
    Close,
}

pub(super) struct Painting {
    pub(super) close: bool,
    pub(super) fill: Option<FillRule>,
    pub(super) stroke: bool,
}

impl Painting {
    pub(super) fn of(operator: &[u8]) -> Option<Self> {
        let (close, fill, stroke) = match operator {
            b"S" => (false, None, true),
            b"s" => (true, None, true),
            b"f" | b"F" => (false, Some(FillRule::NonZero), false),
            b"f*" => (false, Some(FillRule::EvenOdd), false),
            b"B" => (false, Some(FillRule::NonZero), true),
            b"B*" => (false, Some(FillRule::EvenOdd), true),
            b"b" => (true, Some(FillRule::NonZero), true),
            b"b*" => (true, Some(FillRule::EvenOdd), true),
            _ => return None,
        };
        Some(Self {
            close,
            fill,
            stroke,
        })
    }
}

pub(super) struct ShownGlyphs {
    text_to_display: Matrix,
    rise: f64,
    bottom: f64,
    top: f64,
    run_bytes: usize,
    glyphs: Vec<Glyph>,
}

pub(super) struct Place {
    pub(super) pen: (f64, f64),
    pub(super) horizontal_origin: (f64, f64),
    pub(super) width: f64,
    pub(super) step: (f64, f64),
}

impl ShownGlyphs {
    fn push(
        &mut self,
        geometry: &mut Geometry,
        glyph_id: u32,
        text_range: Range<usize>,
        Place {
            pen,
            horizontal_origin: (x, y),
            width,
            step,
        }: Place,
    ) -> bool {
        let full = &self.text_to_display;
        let range = u32::try_from(text_range.start)
            .ok()
            .zip(u32::try_from(text_range.end).ok());
        let advance = step.0 * full[0].hypot(full[1]) - step.1 * full[2].hypot(full[3]);
        let (Some((start, end)), Some(origin), Some(bbox), Some(advance)) = (
            range,
            point(full, pen.0, pen.1 + self.rise),
            quad_box(full, x, y + self.bottom, x + width, y + self.top),
            narrow(advance),
        ) else {
            return true;
        };
        let mut bytes = GLYPH_BYTES + text_range.len();
        if self.glyphs.is_empty() {
            bytes += self.run_bytes;
        }
        if !geometry.take(bytes) {
            return false;
        }
        self.glyphs
            .push(Glyph::new(glyph_id, start..end, origin, advance, bbox));
        true
    }
}

fn narrow(value: f64) -> Option<f32> {
    let narrow = value as f32;
    narrow.is_finite().then_some(narrow)
}

fn point(m: &Matrix, x: f64, y: f64) -> Option<Point> {
    let (x, y) = transform(m, x, y);
    Point::new(x as f32, y as f32)
}

fn quad_box(m: &Matrix, x0: f64, y0: f64, x1: f64, y1: f64) -> Option<Rect> {
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| point(m, x, y));
    let [Some(a), Some(b), Some(c), Some(d)] = corners else {
        return None;
    };
    Rect::from_points(a, c)?.union(Rect::from_points(b, d)?)
}

fn grow(bbox: Rect, (dx, dy): (f64, f64)) -> Rect {
    let edge = |value: f32, by: f64| (f64::from(value) + by) as f32;
    Rect::new(
        edge(bbox.x0(), -dx),
        edge(bbox.y0(), -dy),
        edge(bbox.x1(), dx),
        edge(bbox.y1(), dy),
    )
    .unwrap_or(bbox)
}

fn path_box(ops: &[PathOp]) -> Option<Rect> {
    let mut points = ops.iter().flat_map(|op| match *op {
        PathOp::MoveTo { to } | PathOp::LineTo { to } => [Some(to), None, None],
        PathOp::CubicTo { c1, c2, to } => [Some(c1), Some(c2), Some(to)],
        _ => [None, None, None],
    });
    let first = points.next().flatten()?;
    points
        .flatten()
        .try_fold(Rect::from_points(first, first)?, |bbox, point| {
            bbox.union(Rect::from_points(point, point)?)
        })
}

fn for_each_line(ops: &[PathOp], mut each: impl FnMut(Point, Point, bool)) {
    let (mut start, mut current, mut first) = (None, None, true);
    for op in ops {
        match *op {
            PathOp::MoveTo { to } => {
                (start, current, first) = (Some(to), Some(to), true);
                continue;
            }
            PathOp::LineTo { to } => {
                if let Some(from) = current {
                    each(from, to, first);
                }
                current = Some(to);
            }
            PathOp::CubicTo { to, .. } => current = Some(to),
            PathOp::Close => {
                if let (Some(from), Some(to)) = (current, start) {
                    each(from, to, first);
                }
                (current, first) = (start, true);
                continue;
            }
            _ => {}
        }
        first = false;
    }
}

#[derive(Clone, Copy)]
struct Pen {
    width: f64,
    dash_scale: f64,
}

impl Pen {
    fn mean(full: &Matrix) -> Self {
        let scale = (full[0] * full[3] - full[1] * full[2]).abs().sqrt();
        Pen {
            width: scale,
            dash_scale: scale,
        }
    }

    /// The user-space pen is a circle that `full` maps to an ellipse, so the
    /// width across a line depends on its direction (ISO 32000-1, 8.4.3.2).
    fn of_line(full: &Matrix, from: Point, to: Point) -> Option<(Self, f64)> {
        let dx = f64::from(to.x()) - f64::from(from.x());
        let dy = f64::from(to.y()) - f64::from(from.y());
        let det = full[0] * full[3] - full[1] * full[2];
        let ux = (full[3] * dx - full[2] * dy) / det;
        let uy = (full[0] * dy - full[1] * dx) / det;
        let user = ux.hypot(uy);
        let length = dx.hypot(dy) / user;
        let width = det.abs() / length;
        let pen = Pen {
            width,
            dash_scale: length,
        };
        (length > 0.0 && length.is_finite() && width.is_finite()).then_some((pen, user))
    }

    fn is_near(self, other: Self) -> bool {
        (self.width - other.width).abs() <= 1e-4 * self.width.max(other.width)
    }
}

enum Pens {
    One(Pen),
    Each,
}

impl Pens {
    fn of(full: &Matrix, ops: &[PathOp]) -> Self {
        let mean = Pen::mean(full);
        if ops.iter().any(|op| matches!(op, PathOp::CubicTo { .. })) {
            return Self::One(mean);
        }
        let mut first = None;
        let mut same = true;
        for_each_line(ops, |from, to, _| {
            if let Some((pen, _)) = Pen::of_line(full, from, to) {
                let reference = *first.get_or_insert(pen);
                same &= pen.is_near(reference);
            }
        });
        match (first, same) {
            (Some(pen), true) => Self::One(pen),
            (None, _) => Self::One(mean),
            (Some(_), false) => Self::Each,
        }
    }
}

fn mcid_of(mcid: Option<i64>) -> Option<u32> {
    mcid.and_then(|mcid| u32::try_from(mcid).ok())
}

impl Interpreter<'_, '_> {
    fn take_bytes_or_stop(&mut self, bytes: usize) -> bool {
        let taken = self
            .geometry
            .as_mut()
            .is_some_and(|geometry| geometry.take(bytes));
        if !taken {
            self.stop();
        }
        taken
    }

    fn to_display(&self, matrix: &Matrix) -> Option<Matrix> {
        let geometry = self.geometry.as_ref()?;
        Some(multiply(matrix, &geometry.page_to_display))
    }

    fn push_item(&mut self, item: PageItem) {
        if let Some(geometry) = &mut self.geometry {
            geometry.items.push(item);
        }
    }

    fn is_visible(&self, bbox: Rect) -> bool {
        self.state
            .clip
            .is_some_and(|clip| clip.intersect(bbox).is_some())
    }

    fn clip_to(&mut self, region: Option<Rect>) {
        if let Some(region) = region {
            self.state.clip = self.state.clip.and_then(|clip| clip.intersect(region));
        }
    }

    fn clip_to_form(&mut self, [x0, y0, x1, y1]: [f64; 4]) {
        let region = self
            .to_display(&self.state.ctm)
            .and_then(|full| quad_box(&full, x0, y0, x1, y1));
        self.clip_to(region);
    }

    fn paint_operator(
        &mut self,
        operator: &[u8],
        operands: &[Object],
        resources: &Rc<Dict>,
    ) -> Result<()> {
        let number = |index: usize| operands.get(index).and_then(Object::as_f64);
        let mut values = [0.0; 4];
        let mut count = 0;
        for (slot, value) in values
            .iter_mut()
            .zip(operands.iter().map_while(Object::as_f64))
        {
            *slot = value;
            count += 1;
        }
        let values = values.get(..count).unwrap_or_default();
        let steps_left = &mut self.cache.functions.steps_left;
        let paint = &mut self.state.paint;
        match operator {
            b"g" => paint.fill = Brush::device(ColorSpace::Gray, values),
            b"G" => paint.stroke = Brush::device(ColorSpace::Gray, values),
            b"rg" => paint.fill = Brush::device(ColorSpace::Rgb, values),
            b"RG" => paint.stroke = Brush::device(ColorSpace::Rgb, values),
            b"k" => paint.fill = Brush::device(ColorSpace::Cmyk, values),
            b"K" => paint.stroke = Brush::device(ColorSpace::Cmyk, values),
            b"cs" => {
                let space = self.color_space(operands, resources)?;
                self.state.paint.fill = Brush::new(space, &mut self.cache.functions.steps_left);
            }
            b"CS" => {
                let space = self.color_space(operands, resources)?;
                self.state.paint.stroke = Brush::new(space, &mut self.cache.functions.steps_left);
            }
            b"sc" | b"scn" => paint.fill.set(values, steps_left),
            b"SC" | b"SCN" => paint.stroke.set(values, steps_left),
            b"w" => paint.line_width = number(0).unwrap_or(paint.line_width),
            b"d" => {
                if let Some(dash) = operands.first().and_then(Object::as_array) {
                    paint.dash = dash.iter().filter_map(Object::as_f64).collect();
                    paint.dash_phase = number(1).unwrap_or(0.0);
                }
            }
            b"Tr" => {
                if let Some(mode) = operands
                    .first()
                    .and_then(Object::as_i64)
                    .and_then(|mode| u8::try_from(mode).ok())
                    .and_then(TextRenderMode::from_pdf)
                {
                    paint.render_mode = mode;
                }
            }
            b"gs" => {
                if let Some(name) = operands.first().and_then(Object::as_name) {
                    self.graphics_state(name, resources)?;
                }
            }
            b"W" | b"W*" => {
                if let Some(geometry) = &mut self.geometry {
                    geometry.clip_pending = true;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn color_space(&mut self, operands: &[Object], resources: &Rc<Dict>) -> Result<ColorSpace> {
        let Some(name) = operands.first().and_then(Object::as_name) else {
            return Ok(ColorSpace::Other);
        };
        let direct = ColorSpace::named(name);
        if !matches!(direct, ColorSpace::Other) {
            return Ok(direct);
        }
        let spaces = self.document.lookup_dict(resources, "ColorSpace")?;
        let Some(entry) = spaces.get(name) else {
            return Ok(ColorSpace::Other);
        };
        let entry = self.document.resolve(entry)?;
        let separation = match entry.as_array() {
            Some(array) if array.first().and_then(Object::as_name) == Some("Separation") => array,
            _ => return device_space(self.document, &entry),
        };
        let alternate = match separation.get(2) {
            Some(alternate) => {
                let alternate = self.document.resolve(alternate)?;
                device_space(self.document, &alternate)?
            }
            None => ColorSpace::Other,
        };
        let function = match separation.get(3) {
            Some(function) if !matches!(alternate, ColorSpace::Other) => {
                self.cache.functions.load(self.document, function)?
            }
            _ => None,
        };
        Ok(ColorSpace::Tint(function.map(|function| {
            Rc::new(Tint {
                function,
                alternate,
            })
        })))
    }

    fn graphics_state(&mut self, name: &str, resources: &Rc<Dict>) -> Result<()> {
        let states = self.document.lookup_dict(resources, "ExtGState")?;
        let Some(entry) = states.get(name) else {
            return Ok(());
        };
        let state = self.document.resolve(entry)?;
        let Some(state) = state.as_dict() else {
            return Ok(());
        };
        let alpha = |key| {
            state
                .get(key)
                .and_then(Object::as_f64)
                .map(|value| value.clamp(0.0, 1.0) as f32)
        };
        let paint = &mut self.state.paint;
        paint.fill_alpha = alpha("ca").unwrap_or(paint.fill_alpha);
        paint.stroke_alpha = alpha("CA").unwrap_or(paint.stroke_alpha);
        paint.line_width = state
            .get("LW")
            .and_then(Object::as_f64)
            .unwrap_or(paint.line_width);
        Ok(())
    }

    fn push_segment(&mut self, segment: Segment) {
        let Some(geometry) = &self.geometry else {
            return;
        };
        let display = |(x, y): (f64, f64)| point(&geometry.page_to_display, x, y);
        let op = match segment {
            Segment::Move(to) => display(to).map(|to| PathOp::MoveTo { to }),
            Segment::Line(to) => display(to).map(|to| PathOp::LineTo { to }),
            Segment::Cubic([c1, c2, to]) => match (display(c1), display(c2), display(to)) {
                (Some(c1), Some(c2), Some(to)) => Some(PathOp::CubicTo { c1, c2, to }),
                _ => None,
            },
            Segment::Close => Some(PathOp::Close),
        };
        if let Some(op) = op
            && self.take_bytes_or_stop(OP_BYTES)
        {
            self.path.ops.push(op);
        }
    }

    /// A path that `W` or `W*` marks clips after the painting
    /// (ISO 32000-1, 8.5.4).
    fn finish_path(&mut self, painting: Option<&Painting>) {
        let Some(geometry) = &mut self.geometry else {
            return;
        };
        let clip = std::mem::take(&mut geometry.clip_pending);
        let ops = std::mem::take(&mut self.path.ops);
        let bbox = path_box(&ops);
        if let (Some(painting), Some(bbox)) = (painting, bbox) {
            self.record_path(ops, bbox, painting);
        }
        if clip {
            self.clip_to(bbox);
        }
    }

    fn record_path(&mut self, mut ops: Vec<PathOp>, bbox: Rect, painting: &Painting) {
        let Some(full) = self.to_display(&self.state.ctm) else {
            return;
        };
        let close = painting.close && !matches!(ops.last(), Some(PathOp::Close));
        if close {
            ops.push(PathOp::Close);
        }
        let paint = &self.state.paint;
        let dash_bytes = paint.dash.len() * DASH_BYTES;
        let fill = painting.fill.map(|rule| {
            let mut fill = Fill::new(paint.fill.color);
            fill.opacity = paint.fill_alpha;
            fill.rule = rule;
            fill
        });
        let pens = painting.stroke.then(|| Pens::of(&full, &ops));
        let mut lines = Vec::new();
        if let Some(Pens::Each) = pens {
            for_each_line(&ops, |from, to, first| lines.push((from, to, first)));
        }
        let pen = match pens {
            Some(Pens::One(pen)) => Some(pen),
            _ => None,
        };
        let half = paint.line_width.abs() / 2.0;
        let reach = (half * full[0].hypot(full[2]), half * full[1].hypot(full[3]));
        let painted = grow(bbox, if pen.is_some() { reach } else { (0.0, 0.0) });
        if (fill.is_some() || pen.is_some()) && self.is_visible(painted) {
            let bytes = ITEM_BYTES + usize::from(close) * OP_BYTES;
            if !self.take_bytes_or_stop(bytes + pen.map_or(0, |_| dash_bytes)) {
                return;
            }
            let stroke = pen.and_then(|pen| self.stroke(pen, 0.0));
            self.push_path(ops, bbox, fill, stroke);
        }
        let mut offset = 0.0;
        for (from, to, first) in lines {
            if first {
                offset = 0.0;
            }
            let Some((pen, length)) = Pen::of_line(&full, from, to) else {
                continue;
            };
            let start = offset;
            offset += length;
            let Some(bbox) = Rect::from_points(from, to) else {
                continue;
            };
            if !self.is_visible(grow(bbox, reach)) {
                continue;
            }
            if !self.take_bytes_or_stop(ITEM_BYTES + 2 * OP_BYTES + dash_bytes) {
                return;
            }
            let ops = vec![PathOp::MoveTo { to: from }, PathOp::LineTo { to }];
            let stroke = self.stroke(pen, start);
            self.push_path(ops, bbox, None, stroke);
        }
    }

    fn stroke(&self, pen: Pen, offset: f64) -> Option<Stroke> {
        let paint = &self.state.paint;
        let mut stroke = Stroke::new(paint.stroke.color, narrow(paint.line_width * pen.width)?);
        stroke.opacity = paint.stroke_alpha;
        stroke.dash = paint
            .dash
            .iter()
            .map(|&dash| narrow(dash * pen.dash_scale))
            .collect::<Option<_>>()?;
        stroke.dash_phase = narrow((paint.dash_phase + offset) * pen.dash_scale)?;
        Some(stroke)
    }

    fn push_path(
        &mut self,
        ops: Vec<PathOp>,
        bbox: Rect,
        fill: Option<Fill>,
        stroke: Option<Stroke>,
    ) {
        if fill.is_none() && stroke.is_none() {
            return;
        }
        let mut path = VectorPath::new(ops, bbox);
        path.fill = fill;
        path.stroke = stroke;
        path.mcid = mcid_of(self.mcid());
        self.push_item(PageItem::Path(path));
    }

    fn record_image(&mut self, key: &str, (width, height): (u32, u32)) {
        let Some(full) = self.to_display(&self.state.ctm) else {
            return;
        };
        // An image fills the unit square of user space (ISO 32000-1, 8.9.4).
        let Some(bbox) = quad_box(&full, 0.0, 0.0, 1.0, 1.0) else {
            return;
        };
        let Some(transform) = Transform2D::new(full.map(|value| value as f32)) else {
            return;
        };
        if !self.is_visible(bbox) || !self.take_bytes_or_stop(ITEM_BYTES + key.len()) {
            return;
        }
        let mut image = PageImage::new(key, width, height, bbox, transform);
        image.mcid = mcid_of(self.mcid());
        self.push_item(PageItem::Image(image));
    }

    fn start_glyphs(&self, font: &Font) -> Option<ShownGlyphs> {
        let full = self.to_display(&multiply(&self.text_matrix, &self.state.ctm))?;
        let size = self.state.font_size;
        let rise = self.state.rise;
        Some(ShownGlyphs {
            text_to_display: full,
            rise,
            bottom: rise + font.descent * size,
            top: rise + font.ascent * size,
            run_bytes: ITEM_BYTES + font.name.len(),
            glyphs: Vec::new(),
        })
    }

    fn record_text(
        &mut self,
        font: &Font,
        text: &str,
        shown: Option<ShownGlyphs>,
        from_actual_text: bool,
    ) {
        let Some(ShownGlyphs {
            text_to_display: full,
            mut glyphs,
            ..
        }) = shown
        else {
            return;
        };
        if from_actual_text {
            let Ok(end) = u32::try_from(text.len()) else {
                return;
            };
            for (index, glyph) in glyphs.iter_mut().enumerate() {
                glyph.text_range = if index == 0 { 0..end } else { end..end };
            }
        }
        let mut boxes = glyphs.iter().map(|glyph| glyph.bbox);
        let Some(bbox) = boxes
            .next()
            .and_then(|first| boxes.try_fold(first, Rect::union))
        else {
            return;
        };
        let Some(transform) = Transform2D::new(full.map(|value| value as f32)) else {
            return;
        };
        let Some(font_size) = narrow((self.state.font_size * full[2].hypot(full[3])).abs()) else {
            return;
        };
        if from_actual_text && !self.take_bytes_or_stop(text.len()) {
            return;
        }
        let paint = &self.state.paint;
        let mut run = GlyphRun::new(font.name.as_ref(), font_size, text, bbox);
        let fill = (paint.fill.color, paint.fill_alpha);
        let stroke = (paint.stroke.color, paint.stroke_alpha);
        let paints = |(color, alpha): (Color, f32)| !color.is_transparent() && alpha > 0.0;
        (run.color, run.opacity) = match paint.render_mode {
            TextRenderMode::Stroke | TextRenderMode::StrokeClip => stroke,
            TextRenderMode::FillStroke | TextRenderMode::FillStrokeClip if !paints(fill) => stroke,
            _ => fill,
        };
        run.render_mode = paint.render_mode;
        if font.is_vertical() {
            run.direction = WritingDirection::VerticalRl;
        }
        run.glyphs = glyphs;
        run.transform = transform;
        run.mcid = mcid_of(self.mcid());
        run.clipped_out = !self.is_visible(bbox);
        self.push_item(PageItem::GlyphRun(run));
    }
}
