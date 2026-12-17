//! The content stream interpreter.
//!
//! The interpreter runs the text operators, the graphics state operators,
//! the marked-content operators and `Do`. It gives the text runs of a page
//! in page space: one run for each shown string, with the baseline
//! position, the font size and the style. A run in a `/Artifact`
//! sequence has `is_artifact`. A run in a sequence with `/MCID` has that
//! marked-content identifier.

use std::collections::HashMap;
use std::rc::Rc;

use weavon_pages::{PageItem, PathOp, Rect, Transform2D};

use crate::PdfResult as Result;

use super::budget::{Budget, MAX_PAGE_TOKENS};
use super::cmap::Font;
use super::document::{Document, Page};
use super::parser::{Dict, Object, Parser, Token, is_delimiter, is_white};

mod bidi;
mod function;
mod graphics;
mod items;
mod text_ops;

use bidi::normalize_rtl_runs;
pub(crate) use bidi::{
    is_digit_char, is_rtl_lang, is_strong_ltr, is_strong_rtl, rtl_visual_groups,
    segment_is_rtl_base,
};
#[cfg(test)]
use bidi::{visual_rtl_to_logical_with_actual, visual_rtl_to_logical_with_base};
use function::{Function, Functions};
use graphics::matrix_of;
use items::{Geometry, Paint, Painting, Place, Recorder, Segment};

/// The largest depth of the graphics state stack.
const MAX_STATE_DEPTH: usize = 64;
/// The largest depth of nested form XObjects.
const MAX_FORM_DEPTH: usize = 8;
/// The largest number of operands of one operator.
const MAX_OPERANDS: usize = 128;
/// The largest depth of the marked-content stack.
const MAX_MARKED_DEPTH: usize = 256;
/// The largest number of vector rules kept per page.
const MAX_PAGE_RULES: usize = 4096;
/// The largest number of image or vector graphic bounding boxes kept per page.
const MAX_PAGE_GRAPHICS: usize = 512;
/// The largest number of segments or rectangles kept in one open path.
const MAX_PATH_ITEMS: usize = 1024;
const STEPS_PER_CHECK: usize = 4096;

/// A 2D affine matrix `[a b c d e f]`.
type Matrix = [f64; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Transforms a 2D point `(x, y)` through affine matrix `m`.
fn transform(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// Extends an optional bounding box `[x0, y0, x1, y1]` with point `(x, y)`.
fn extend_bbox(bbox: &mut Option<[f64; 4]>, x: f64, y: f64) {
    if !x.is_finite() || !y.is_finite() {
        return;
    }
    match bbox {
        Some([x0, y0, x1, y1]) => {
            *x0 = x0.min(x);
            *y0 = y0.min(y);
            *x1 = x1.max(x);
            *y1 = y1.max(y);
        }
        None => *bbox = Some([x, y, x, y]),
    }
}

fn take_step(steps: &mut usize, document: &Document<'_>) -> Result<()> {
    *steps += 1;
    if steps.is_multiple_of(STEPS_PER_CHECK) {
        document.check_deadline()?;
    }
    Ok(())
}

/// Returns `first × second`: the transform of `first`, then `second`.
fn multiply(first: &Matrix, second: &Matrix) -> Matrix {
    [
        first[0] * second[0] + first[1] * second[2],
        first[0] * second[1] + first[1] * second[3],
        first[2] * second[0] + first[3] * second[2],
        first[2] * second[1] + first[3] * second[3],
        first[4] * second[0] + first[5] * second[2] + second[4],
        first[4] * second[1] + first[5] * second[3] + second[5],
    ]
}

/// One shown string on a page.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextRun {
    pub(crate) text: String,
    /// The start of the baseline in page space.
    pub(crate) x: f64,
    pub(crate) y: f64,
    /// The end of the baseline in page space.
    pub(crate) end_x: f64,
    /// The font size in page space.
    pub(crate) font_size: f64,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) monospace: bool,
    /// The innermost marked-content identifier.
    pub(crate) mcid: Option<i64>,
    /// `true` inside a `/Artifact` sequence.
    pub(crate) is_artifact: bool,
    /// `true` once RTL visual-to-logical normalization has ordered this run
    /// within its baseline segment, preventing double reversal in layout.
    pub(crate) rtl_ordered: bool,
}

/// A horizontal or vertical vector rule in page space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PageRule {
    /// Left coordinate (`x0 <= x1`).
    pub(crate) x0: f64,
    /// Bottom coordinate (`y0 <= y1`).
    pub(crate) y0: f64,
    /// Right coordinate.
    pub(crate) x1: f64,
    /// Top coordinate.
    pub(crate) y1: f64,
    /// `true` for a horizontal rule, `false` for a vertical rule.
    pub(crate) horizontal: bool,
}

/// A non-artifact image or vector graphic bounding box in page space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PageGraphic {
    /// Bounding box `[x0, y0, x1, y1]` in page space (y increases upward).
    pub(crate) bbox: [f64; 4],
    /// `true` when drawn by an image XObject or inline image.
    pub(crate) is_image: bool,
}

/// The content of one page.
#[derive(Debug, Default)]
pub(crate) struct PageContent {
    pub(crate) runs: Vec<TextRun>,
    /// Horizontal and vertical vector rules in page space.
    pub(crate) rules: Vec<PageRule>,
    /// Image and vector graphic bounding boxes in page space.
    pub(crate) graphics: Vec<PageGraphic>,
    /// The number of images that are not artifacts.
    pub(crate) image_count: usize,
    /// The number of images inside `/Artifact` marked-content sequences.
    pub(crate) artifact_image_count: usize,
    /// `true` when the page has more content than a limit of the page or
    /// of the document.
    pub(crate) truncated: bool,
    /// The number of content streams that did not decode.
    pub(crate) skipped_streams: usize,
}

#[derive(Clone)]
struct GraphicsState {
    ctm: Matrix,
    font: Option<Rc<Font>>,
    font_size: f64,
    char_spacing: f64,
    word_spacing: f64,
    horizontal_scale: f64,
    leading: f64,
    rise: f64,
    paint: Paint,
    clip: Option<Rect>,
}

impl Default for GraphicsState {
    fn default() -> Self {
        GraphicsState {
            ctm: IDENTITY,
            font: None,
            font_size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            horizontal_scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            paint: Paint::default(),
            clip: None,
        }
    }
}

struct Marked {
    artifact: bool,
    mcid: Option<i64>,
    actual_text: Option<String>,
    actual_emitted: bool,
    actual_bbox: Option<[f64; 4]>,
}

#[derive(Default)]
pub(crate) struct ResourceCache {
    fonts: Vec<(u32, Rc<Font>)>,
    forms: Vec<(u32, Rc<Vec<u8>>)>,
    functions: Functions,
}

#[derive(Default)]
struct PathState {
    cur: Option<(f64, f64)>,
    start: Option<(f64, f64)>,
    segments: Vec<(f64, f64, f64, f64)>,
    /// Transformed rectangle corners in perimeter order `[p0, p1, p2, p3]`.
    rects: Vec<[(f64, f64); 4]>,
    bbox: Option<[f64; 4]>,
    has_curve: bool,
    ops: Vec<PathOp>,
}

impl PathState {
    fn clear(&mut self) {
        self.cur = None;
        self.start = None;
        self.segments.clear();
        self.rects.clear();
        self.bbox = None;
        self.has_curve = false;
        self.ops.clear();
    }
}

struct Interpreter<'d, 'a> {
    document: &'d mut Document<'a>,
    cache: &'d mut ResourceCache,
    budget: &'d mut Budget,
    out: PageContent,
    /// Per-run byte ranges whose text came from `/ActualText` rather than raw `/ToUnicode`.
    run_actual_ranges: Vec<Vec<std::ops::Range<usize>>>,
    state: GraphicsState,
    stack: Vec<GraphicsState>,
    /// The `q` operators above the stack limit, so `Q` stays balanced.
    overflow: usize,
    text_matrix: Matrix,
    line_matrix: Matrix,
    path: PathState,
    marked: Vec<Marked>,
    marked_overflow: usize,
    forms: Vec<u32>,
    /// The content tokens of the page, the operands and the forms included.
    tokens: usize,
    steps: usize,
    /// `true` after a limit stops the page.
    stopped: bool,
    geometry: Option<Geometry>,
}

/// Runs the content streams of a page. The work takes from `budget`, so
/// the work of all pages has a fixed limit.
pub(crate) fn interpret(
    document: &mut Document<'_>,
    cache: &mut ResourceCache,
    budget: &mut Budget,
    page: &Page,
) -> Result<PageContent> {
    let empty = HashMap::new();
    interpret_with_dir(document, cache, budget, page, false, 0, &empty)
}

/// Runs the content streams of a page, using explicit structure-tree
/// `/WritingMode` per `(page, mcid)` when present and falling back to
/// `doc_is_rtl` (from catalog `/Lang`) and alignment heuristics.
pub(crate) fn interpret_with_dir(
    document: &mut Document<'_>,
    cache: &mut ResourceCache,
    budget: &mut Budget,
    page: &Page,
    doc_is_rtl: bool,
    page_index: usize,
    mcid_dirs: &HashMap<(usize, i64), bool>,
) -> Result<PageContent> {
    let mut interpreter = Interpreter::new(document, cache, budget, None);
    interpreter.run_page(page)?;
    normalize_rtl_runs(
        &mut interpreter.out.runs,
        &interpreter.run_actual_ranges,
        page.media_box,
        doc_is_rtl,
        page_index,
        mcid_dirs,
    );
    Ok(interpreter.out)
}

pub(crate) fn interpret_items(
    document: &mut Document<'_>,
    cache: &mut ResourceCache,
    budget: &mut Budget,
    page: &Page,
    page_to_display: Transform2D,
    visible: Rect,
    max_output: usize,
) -> Result<(PageContent, Vec<PageItem>)> {
    let geometry = Geometry::new(page_to_display, max_output);
    let mut interpreter = Interpreter::new(document, cache, budget, Some(geometry));
    interpreter.state.clip = Some(visible);
    interpreter.run_page(page)?;
    interpreter.document.check_deadline()?;
    let items = interpreter
        .geometry
        .map(|geometry| geometry.items)
        .unwrap_or_default();
    Ok((interpreter.out, items))
}

impl<'d, 'a> Interpreter<'d, 'a> {
    fn new(
        document: &'d mut Document<'a>,
        cache: &'d mut ResourceCache,
        budget: &'d mut Budget,
        geometry: Option<Geometry>,
    ) -> Self {
        Interpreter {
            document,
            cache,
            budget,
            out: PageContent::default(),
            run_actual_ranges: Vec::new(),
            state: GraphicsState::default(),
            stack: Vec::new(),
            overflow: 0,
            text_matrix: IDENTITY,
            line_matrix: IDENTITY,
            path: PathState::default(),
            marked: Vec::new(),
            marked_overflow: 0,
            forms: Vec::new(),
            tokens: 0,
            steps: 0,
            stopped: false,
            geometry,
        }
    }

    fn run_page(&mut self, page: &Page) -> Result<()> {
        let contents = self.document.lookup(&page.dict, "Contents")?;
        let streams = match contents {
            Object::Array(items) => items,
            other => Rc::from([other]),
        };
        // The streams of a page form one stream, and an operator can start in
        // one stream and end in the next (ISO 32000-1, 7.8.2).
        let mut data = Vec::new();
        for item in streams.iter().take(10_000) {
            if let Object::Stream(stream) = self.document.resolve(item)? {
                match self.document.decode_stream(&stream)? {
                    Ok(bytes) => {
                        data.extend_from_slice(&bytes);
                        data.push(b'\n');
                    }
                    Err(_) => self.out.skipped_streams += 1,
                }
            }
        }
        self.run(&data, &page.resources, 0)
    }
}

impl Interpreter<'_, '_> {
    /// Stops the page: a limit of the page or of the document is reached.
    fn stop(&mut self) {
        self.out.truncated = true;
        self.stopped = true;
    }

    /// Returns the tokens that the page can still use.
    fn tokens_left(&self) -> usize {
        MAX_PAGE_TOKENS
            .saturating_sub(self.tokens)
            .min(self.budget.tokens_left())
    }

    /// Runs content data. Each token counts, the operands and the tokens
    /// inside arrays included, and the data counts as lexed bytes again
    /// at each run of a form.
    fn run(&mut self, data: &[u8], resources: &Rc<Dict>, depth: usize) -> Result<()> {
        if self.stopped {
            return Ok(());
        }
        if !self.budget.take_lexed(data.len()) {
            self.stop();
            return Ok(());
        }
        let max_depth = self.document.max_depth();
        let mut parser = Parser::new(data, 0, max_depth);
        let mut operands: Vec<Object> = Vec::new();
        let mut counted = 0usize;
        let mut limited = false;
        loop {
            let used = parser.lexer.tokens - counted;
            counted = parser.lexer.tokens;
            self.tokens += used;
            self.budget.take_tokens(used);
            if self.stopped {
                break;
            }
            take_step(&mut self.steps, self.document)?;
            parser.lexer.max_tokens = counted.saturating_add(self.tokens_left());
            let token = match parser.lexer.next() {
                Ok(Some(token)) => token,
                Ok(None) => break,
                Err(_) => {
                    limited = parser.lexer.at_token_limit();
                    break;
                }
            };
            let Token::Keyword(operator) = token else {
                match parser.object_from(token, 0) {
                    Ok(object) if operands.len() < MAX_OPERANDS => operands.push(object),
                    Ok(_) => {}
                    Err(_) => {
                        limited = parser.lexer.at_token_limit();
                        break;
                    }
                }
                continue;
            };
            if operator == b"BI" {
                self.inline_image(&mut parser);
            } else {
                self.operator(operator, &operands, resources, depth)?;
            }
            operands.clear();
        }
        let used = parser.lexer.tokens - counted;
        self.tokens += used;
        self.budget.take_tokens(used);
        // A token limit stops the page. Another lexer error ends this data
        // only.
        if limited {
            if self.budget.tokens_left() == 0 {
                self.budget.exhausted = true;
            }
            self.stop();
        }
        Ok(())
    }

    fn operator(
        &mut self,
        operator: &[u8],
        operands: &[Object],
        resources: &Rc<Dict>,
        depth: usize,
    ) -> Result<()> {
        let number = |index: usize| operands.get(index).and_then(Object::as_f64);
        match operator {
            b"q" => {
                if self.stack.len() < MAX_STATE_DEPTH {
                    self.stack.push(self.state.clone());
                } else {
                    self.overflow += 1;
                }
            }
            b"Q" => {
                if self.overflow > 0 {
                    self.overflow -= 1;
                } else if let Some(state) = self.stack.pop() {
                    self.state = state;
                }
            }
            b"cm" => {
                if let Some(matrix) = matrix_of(operands) {
                    self.state.ctm = multiply(&matrix, &self.state.ctm);
                }
            }
            b"BT" => {
                self.text_matrix = IDENTITY;
                self.line_matrix = IDENTITY;
            }
            b"Tf" => {
                if let (Some(name), Some(size)) =
                    (operands.first().and_then(Object::as_name), number(1))
                {
                    self.state.font = Some(self.font(resources, name)?);
                    self.state.font_size = size;
                }
            }
            b"Tc" => self.state.char_spacing = number(0).unwrap_or(0.0),
            b"Tw" => self.state.word_spacing = number(0).unwrap_or(0.0),
            b"Tz" => self.state.horizontal_scale = number(0).unwrap_or(100.0) / 100.0,
            b"TL" => self.state.leading = number(0).unwrap_or(0.0),
            b"Ts" => self.state.rise = number(0).unwrap_or(0.0),
            b"Td" => self.move_line(number(0).unwrap_or(0.0), number(1).unwrap_or(0.0)),
            b"TD" => {
                let (tx, ty) = (number(0).unwrap_or(0.0), number(1).unwrap_or(0.0));
                self.state.leading = -ty;
                self.move_line(tx, ty);
            }
            b"Tm" => {
                if let Some(matrix) = matrix_of(operands) {
                    self.text_matrix = matrix;
                    self.line_matrix = matrix;
                }
            }
            b"T*" => self.next_line(),
            b"Tj" => {
                if let Some(bytes) = operands.first().and_then(Object::as_bytes) {
                    self.show(bytes)?;
                }
            }
            b"'" => {
                self.next_line();
                if let Some(bytes) = operands.first().and_then(Object::as_bytes) {
                    self.show(bytes)?;
                }
            }
            b"\"" => {
                self.state.word_spacing = number(0).unwrap_or(0.0);
                self.state.char_spacing = number(1).unwrap_or(0.0);
                self.next_line();
                if let Some(bytes) = operands.get(2).and_then(Object::as_bytes) {
                    self.show(bytes)?;
                }
            }
            b"TJ" => self.show_array(operands)?,
            b"BMC" => self.begin_marked(operands.first().and_then(Object::as_name), None),
            b"BDC" => {
                let (mcid, actual_text) = self.marked_properties(operands, resources)?;
                self.begin_marked_with_actual(
                    operands.first().and_then(Object::as_name),
                    mcid,
                    actual_text,
                );
            }
            b"EMC" => {
                if self.marked_overflow > 0 {
                    self.marked_overflow -= 1;
                } else if let Some(frame) = self.marked.pop() {
                    self.finish_marked(frame);
                }
            }
            b"Do" => {
                if let Some(name) = operands.first().and_then(Object::as_name) {
                    self.draw_xobject(name, resources, depth)?;
                }
            }
            b"m" => {
                if let (Some(x), Some(y)) = (number(0), number(1)) {
                    let pt = transform(&self.state.ctm, x, y);
                    self.path.cur = Some(pt);
                    self.path.start = Some(pt);
                    extend_bbox(&mut self.path.bbox, pt.0, pt.1);
                    self.record_segment(Segment::Move(pt));
                }
            }
            b"l" => {
                if let (Some(x), Some(y)) = (number(0), number(1)) {
                    let pt = transform(&self.state.ctm, x, y);
                    if let Some(cur) = self.path.cur
                        && self.path.segments.len() < MAX_PATH_ITEMS
                    {
                        self.path.segments.push((cur.0, cur.1, pt.0, pt.1));
                    }
                    self.path.cur = Some(pt);
                    extend_bbox(&mut self.path.bbox, pt.0, pt.1);
                    self.record_segment(Segment::Line(pt));
                }
            }
            b"c" => self.path_curve(operands),
            b"v" | b"y" => self.path_curve_short(operands, operator == b"v"),
            b"h" => {
                if let (Some(cur), Some(start)) = (self.path.cur, self.path.start) {
                    if self.path.segments.len() < MAX_PATH_ITEMS {
                        self.path.segments.push((cur.0, cur.1, start.0, start.1));
                    }
                    self.path.cur = Some(start);
                    self.record_segment(Segment::Close);
                }
            }
            b"re" => self.path_rect(operands),
            b"n" => {
                self.end_path(None);
                self.path.clear();
            }
            _ => {
                if let Some(painting) = Painting::of(operator) {
                    self.end_path(Some(&painting));
                    self.paint_path(painting.close, painting.stroke);
                } else if let Some(recorder) = self.recorder() {
                    (recorder.paint_operator)(self, operator, operands, resources)?;
                }
            }
        }
        Ok(())
    }

    fn show_array(&mut self, operands: &[Object]) -> Result<()> {
        for item in operands
            .first()
            .and_then(Object::as_array)
            .unwrap_or_default()
        {
            if self.stopped {
                break;
            }
            match item {
                Object::Str(bytes) => self.show(bytes)?,
                other => {
                    if let Some(adjust) = other.as_f64() {
                        let shift = -adjust / 1000.0 * self.state.font_size;
                        let vertical = self.state.font.as_deref().is_some_and(Font::is_vertical);
                        self.advance(if vertical {
                            (0.0, shift)
                        } else {
                            (shift * self.state.horizontal_scale, 0.0)
                        });
                    }
                }
            }
        }
        Ok(())
    }

    /// The marked content id and the actual text of the property list of a
    /// `BDC` operator: an inline dictionary or a named resource.
    fn marked_properties(
        &mut self,
        operands: &[Object],
        resources: &Rc<Dict>,
    ) -> Result<(Option<i64>, Option<String>)> {
        Ok(match operands.get(1) {
            Some(Object::Dict(dict)) => (
                dict.get("MCID").and_then(Object::as_i64),
                dict.get("ActualText")
                    .and_then(Object::as_bytes)
                    .map(super::text::text_string),
            ),
            Some(Object::Name(name)) => {
                let properties = self.document.lookup_dict(resources, "Properties")?;
                match properties.get(name) {
                    Some(value) => {
                        let resolved = self.document.resolve(value)?;
                        let dict = resolved.as_dict();
                        (
                            dict.and_then(|d| d.get("MCID")).and_then(Object::as_i64),
                            dict.and_then(|d| d.get("ActualText"))
                                .and_then(Object::as_bytes)
                                .map(super::text::text_string),
                        )
                    }
                    None => (None, None),
                }
            }
            _ => (None, None),
        })
    }

    fn recorder(&self) -> Option<&'static Recorder> {
        self.geometry.as_ref().map(|geometry| geometry.recorder)
    }

    fn record_segment(&mut self, segment: Segment) {
        if let Some(recorder) = self.recorder() {
            (recorder.push_segment)(self, segment);
        }
    }

    fn end_path(&mut self, painting: Option<&Painting>) {
        if let Some(recorder) = self.recorder() {
            (recorder.finish_path)(self, painting);
        }
    }

    fn path_curve(&mut self, operands: &[Object]) {
        let number = |index: usize| operands.get(index).and_then(Object::as_f64);
        if let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x3), Some(y3)) = (
            number(0),
            number(1),
            number(2),
            number(3),
            number(4),
            number(5),
        ) {
            let p1 = transform(&self.state.ctm, x1, y1);
            let p2 = transform(&self.state.ctm, x2, y2);
            let p3 = transform(&self.state.ctm, x3, y3);
            extend_bbox(&mut self.path.bbox, p1.0, p1.1);
            extend_bbox(&mut self.path.bbox, p2.0, p2.1);
            extend_bbox(&mut self.path.bbox, p3.0, p3.1);
            self.path.cur = Some(p3);
            self.path.has_curve = true;
            self.record_segment(Segment::Cubic([p1, p2, p3]));
        }
    }

    /// The first control point of `v` is the current point, and the second
    /// control point of `y` is the end point (ISO 32000-1, Table 59).
    fn path_curve_short(&mut self, operands: &[Object], first_is_current: bool) {
        let number = |index: usize| operands.get(index).and_then(Object::as_f64);
        if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
            (number(0), number(1), number(2), number(3))
        {
            let p1 = transform(&self.state.ctm, x1, y1);
            let p2 = transform(&self.state.ctm, x2, y2);
            let current = self.path.cur;
            extend_bbox(&mut self.path.bbox, p1.0, p1.1);
            extend_bbox(&mut self.path.bbox, p2.0, p2.1);
            self.path.cur = Some(p2);
            self.path.has_curve = true;
            let controls = if first_is_current {
                current.map(|current| [current, p1, p2])
            } else {
                Some([p1, p2, p2])
            };
            if let Some(controls) = controls {
                self.record_segment(Segment::Cubic(controls));
            }
        }
    }

    fn path_rect(&mut self, operands: &[Object]) {
        let number = |index: usize| operands.get(index).and_then(Object::as_f64);
        if let (Some(x), Some(y), Some(w), Some(h)) = (number(0), number(1), number(2), number(3)) {
            let corners = [
                transform(&self.state.ctm, x, y),
                transform(&self.state.ctm, x + w, y),
                transform(&self.state.ctm, x + w, y + h),
                transform(&self.state.ctm, x, y + h),
            ];
            let all_finite = corners
                .iter()
                .all(|&(cx, cy)| cx.is_finite() && cy.is_finite());
            for (cx, cy) in corners {
                extend_bbox(&mut self.path.bbox, cx, cy);
            }
            if all_finite && self.path.rects.len() < MAX_PATH_ITEMS {
                self.path.rects.push(corners);
            }
            self.path.cur = Some(corners[0]);
            self.path.start = Some(corners[0]);
            let [p0, p1, p2, p3] = corners;
            self.record_segment(Segment::Move(p0));
            for corner in [p1, p2, p3] {
                self.record_segment(Segment::Line(corner));
            }
            self.record_segment(Segment::Close);
        }
    }

    fn begin_marked(&mut self, tag: Option<&str>, mcid: Option<i64>) {
        self.begin_marked_with_actual(tag, mcid, None);
    }

    fn begin_marked_with_actual(
        &mut self,
        tag: Option<&str>,
        mcid: Option<i64>,
        actual_text: Option<String>,
    ) {
        if self.marked.len() >= MAX_MARKED_DEPTH {
            self.marked_overflow += 1;
            return;
        }
        self.marked.push(Marked {
            artifact: tag == Some("Artifact"),
            mcid,
            actual_text,
            actual_emitted: false,
            actual_bbox: None,
        });
    }

    fn record_actual_path_bbox(&mut self, bbox: [f64; 4]) {
        for frame in self.marked.iter_mut().rev() {
            if frame.actual_text.is_some() {
                if !frame.actual_emitted {
                    extend_bbox(&mut frame.actual_bbox, bbox[0], bbox[1]);
                    extend_bbox(&mut frame.actual_bbox, bbox[2], bbox[3]);
                }
                break;
            }
        }
    }

    fn finish_marked(&mut self, frame: Marked) {
        if self.stopped || frame.actual_emitted {
            return;
        }
        let (Some(replacement), Some([x0, y0, x1, y1])) = (frame.actual_text, frame.actual_bbox)
        else {
            return;
        };
        let left = self
            .budget
            .text_left(self.document.source_bytes())
            .saturating_sub(1);
        let mut text = String::new();
        let mut full_budget = false;
        for c in replacement
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
        {
            if text.len() + c.len_utf8() > left {
                full_budget = true;
                break;
            }
            text.push(c);
        }
        if full_budget {
            self.budget.exhausted = true;
            self.stop();
        }
        if text.is_empty() {
            return;
        }
        let ctm_scale = self.state.ctm[2].hypot(self.state.ctm[3]);
        let font_size = if self.state.font_size > 0.0 && ctm_scale > 0.0 {
            (self.state.font_size * ctm_scale).abs()
        } else {
            (y1 - y0).max(1.0)
        };
        let run = TextRun {
            text,
            x: x0.min(x1),
            y: y0.min(y1),
            end_x: x0.max(x1),
            font_size,
            bold: false,
            italic: false,
            monospace: false,
            mcid: frame.mcid.or_else(|| self.mcid()),
            is_artifact: frame.artifact || self.is_artifact(),
            rtl_ordered: false,
        };
        self.push_run(run, true);
    }

    fn take_active_actual_text(&mut self) -> Option<Option<String>> {
        for frame in self.marked.iter_mut().rev() {
            if frame.actual_text.is_some() {
                return if frame.actual_emitted {
                    Some(None)
                } else {
                    frame.actual_emitted = true;
                    Some(frame.actual_text.clone())
                };
            }
        }
        None
    }

    fn is_artifact(&self) -> bool {
        self.marked.iter().any(|marked| marked.artifact)
    }

    fn mcid(&self) -> Option<i64> {
        self.marked.iter().rev().find_map(|marked| marked.mcid)
    }
}

/// Converts visual left-to-right RTL text extracted from a PDF content stream
/// back into logical Unicode order while keeping combining marks attached to
/// their base characters and preserving embedded LTR words and numbers.
#[cfg(test)]
fn visual_rtl_to_logical(text: &str) -> String {
    visual_rtl_to_logical_with_base(text, &[], false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_page_pdf(stream_body: &str) -> Vec<u8> {
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
        ];
        let mut s = format!("<< /Length {} >>\nstream\n", stream_body.len()).into_bytes();
        s.extend_from_slice(stream_body.as_bytes());
        s.extend_from_slice(b"\nendstream");
        objects.push(s);

        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n", i + 1).bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let start = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for off in offsets {
            pdf.extend(format!("{off:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    fn single_page_content(stream_body: &str) -> PageContent {
        let pdf = single_page_pdf(stream_body);
        let ctx = weavon_core::Context::pure();
        let mut budget = Budget::new(&ctx);
        let mut doc =
            Document::open(&pdf, &ctx, &weavon_core::Password::default()).expect("open pdf");
        let pages = doc.pages().expect("pages");
        let mut cache = ResourceCache::default();
        interpret(&mut doc, &mut cache, &mut budget, &pages[0]).expect("interpret")
    }

    #[test]
    fn cancelling_stops_a_long_string_before_it_keeps_its_text() {
        let pdf = single_page_pdf("");
        let token = weavon_core::CancelToken::new();
        let mut context = weavon_core::Context::pure();
        context.set_cancel_token(Some(token.clone()));
        let mut document =
            Document::open(&pdf, &context, &weavon_core::Password::default()).expect("open pdf");
        let pages = document.pages().expect("pages");
        let mut cache = ResourceCache::default();
        let mut budget = Budget::new(&context);
        let text_left = budget.text_left(0);
        let geometry = Geometry::new(Transform2D::IDENTITY, usize::MAX);
        let mut interpreter =
            Interpreter::new(&mut document, &mut cache, &mut budget, Some(geometry));
        let content = format!("BT /F1 10 Tf ({}) Tj ET", "x".repeat(100_000));
        token.cancel();
        let read = interpreter.run(content.as_bytes(), &pages[0].resources, 0);
        let cancelled = matches!(
            read.map_err(|error| *error.0),
            Err(weavon_core::Error::Cancelled)
        );
        assert!(cancelled, "the string ran to its end");
        assert!(interpreter.out.runs.is_empty());
        assert_eq!(budget.text_left(0), text_left, "the string kept its text");
    }

    #[test]
    fn multiplies_matrices_in_pdf_order() {
        let scale = [2.0, 0.0, 0.0, 2.0, 0.0, 0.0];
        let shift = [1.0, 0.0, 0.0, 1.0, 10.0, 20.0];
        assert_eq!(multiply(&scale, &shift), [2.0, 0.0, 0.0, 2.0, 10.0, 20.0]);
        assert_eq!(multiply(&shift, &scale), [2.0, 0.0, 0.0, 2.0, 20.0, 40.0]);
    }

    #[test]
    fn rotated_and_sheared_rects_emit_only_axis_aligned_rules() {
        // 45-degree rotated stroked rectangle: zero axis-aligned edges -> zero rules.
        let rotated =
            single_page_content("q 0.7071 0.7071 -0.7071 0.7071 200 400 cm 0 0 80 40 re S Q\n");
        assert!(
            rotated.rules.is_empty(),
            "rotated re must emit no rules: {:?}",
            rotated.rules
        );

        // Sheared thin filled bar: diagonal long edges -> zero rules.
        let sheared_bar = single_page_content("q 1 0.5 0 1 100 400 cm 0 0 100 2 re f Q\n");
        assert!(
            sheared_bar.rules.is_empty(),
            "sheared thin bar must emit no rules: {:?}",
            sheared_bar.rules
        );

        // Sheared stroked parallelogram: vertical edges stay vertical, top/bottom are sheared.
        let sheared_box = single_page_content("q 1 0.5 0 1 100 200 cm 0 0 60 40 re S Q\n");
        assert_eq!(
            sheared_box.rules.len(),
            2,
            "only the 2 vertical edges should emit rules: {:?}",
            sheared_box.rules
        );
        assert!(sheared_box.rules.iter().all(|r| !r.horizontal));

        // 90-degree rotated thin filled bar is axis-aligned -> 1 vertical rule.
        let rot90_bar = single_page_content("q 0 1 -1 0 300 400 cm 0 0 80 2 re f Q\n");
        assert_eq!(rot90_bar.rules.len(), 1, "{:?}", rot90_bar.rules);
        assert!(!rot90_bar.rules[0].horizontal);
    }

    #[test]
    fn open_two_point_segments_require_stroke_for_rules() {
        // Fill-only open 2-point segments paint nothing in PDF and must emit zero rules.
        let fill_only = single_page_content(
            "72 500 m 300 500 l f\n\
             72 480 m 300 480 l F\n\
             72 460 m 300 460 l f*\n",
        );
        assert!(
            fill_only.rules.is_empty(),
            "fill-only 2-point segments must emit no rules: {:?}",
            fill_only.rules
        );

        // All stroke painting operators emit horizontal rules for 2-point segments.
        let stroked = single_page_content(
            "72 440 m 300 440 l S\n\
             72 420 m 300 420 l s\n\
             72 400 m 300 400 l B\n\
             72 380 m 300 380 l B*\n\
             72 360 m 300 360 l b\n\
             72 340 m 300 340 l b*\n",
        );
        assert_eq!(stroked.rules.len(), 6, "{:?}", stroked.rules);
        assert!(stroked.rules.iter().all(|r| r.horizontal));
    }

    #[test]
    fn reverses_visual_rtl_runs_back_to_logical_unicode_order() {
        // Pure Hebrew word in visual LTR order -> logical order.
        assert_eq!(visual_rtl_to_logical("תירבע"), "עברית");
        // Multi-word Arabic sentence in visual LTR order -> logical order.
        assert_eq!(visual_rtl_to_logical("ملاعلاب ابحرم"), "مرحبا بالعالم");
        // Mixed LTR + RTL keeps LTR words forward and reverses RTL segment.
        assert_eq!(
            visual_rtl_to_logical("Hello תירבע world"),
            "Hello עברית world"
        );
        assert_eq!(
            visual_rtl_to_logical("Hello ملاعلاب ابحرم world"),
            "Hello مرحبا بالعالم world"
        );
        // Embedded digits inside an RTL sentence remain forward.
        assert_eq!(
            visual_rtl_to_logical("ملاعلاب 123 ابحرم"),
            "مرحبا 123 بالعالم"
        );
        // Leading visual punctuation on a pure-RTL run moves to logical end.
        assert_eq!(visual_rtl_to_logical(".ملاعلاب ابحرم"), "مرحبا بالعالم.");
        // Decimal numbers and grouped numbers inside RTL stay forward.
        assert_eq!(
            visual_rtl_to_logical("ملاعلاب 45.6 ابحرم"),
            "مرحبا 45.6 بالعالم"
        );
        assert_eq!(
            visual_rtl_to_logical("ملاعلاب 1,234.56 ابحرم"),
            "مرحبا 1,234.56 بالعالم"
        );
        // External PDFs with raw visual-glyph `/ToUnicode` brackets mirror back to logical order.
        assert_eq!(visual_rtl_to_logical("(نيسوق نيب صن)"), "(نص بين قوسين)");
        assert_eq!(visual_rtl_to_logical("[عبرم]"), "[مربع]");
        // Runs whose brackets came from `/ActualText` (such as Weavon's embedded PDF output)
        // already carry logical brackets and must not be double-mirrored.
        let actual_parens = ")نيسوق نيب صن(";
        assert_eq!(
            visual_rtl_to_logical_with_actual(
                actual_parens,
                &[0..1, actual_parens.len() - 1..actual_parens.len()]
            ),
            "(نص بين قوسين)"
        );
        // Arabic decimal (U+066B) and thousands (U+066C) separators stay numeric, not strong RTL.
        assert_eq!(visual_rtl_to_logical("١٢\u{066B}٣"), "١٢\u{066B}٣");
        assert_eq!(
            visual_rtl_to_logical("ملاعلاب ١٢\u{066B}٣ ابحرم"),
            "مرحبا ١٢\u{066B}٣ بالعالم"
        );
        assert_eq!(
            visual_rtl_to_logical("ملاعلاب ١\u{066C}٢٣٤\u{066B}٥٦ ابحرم"),
            "مرحبا ١\u{066C}٢٣٤\u{066B}٥٦ بالعالم"
        );
        // Arabic harakat and Hebrew niqqud attach to the following RTL base in visual order.
        let visual_ar_harakat: String = "الأَلِفُ مَعَ".chars().rev().collect();
        assert_eq!(visual_rtl_to_logical(&visual_ar_harakat), "الأَلِفُ مَعَ");
        let visual_he_niqqud: String = "שָׁלוֹם".chars().rev().collect();
        assert_eq!(visual_rtl_to_logical(&visual_he_niqqud), "שָׁלוֹם");
        // Multi-run RTL line reorders runs from visual left-to-right to logical order.
        let mut runs = vec![
            TextRun {
                text: "ملاعلاب".into(),
                x: 72.0,
                y: 700.0,
                end_x: 112.0,
                font_size: 11.0,
                bold: false,
                italic: false,
                monospace: false,
                mcid: Some(0),
                is_artifact: false,
                rtl_ordered: false,
            },
            TextRun {
                text: "ابحرم".into(),
                x: 118.0,
                y: 700.0,
                end_x: 150.0,
                font_size: 11.0,
                bold: true,
                italic: false,
                monospace: false,
                mcid: Some(0),
                is_artifact: false,
                rtl_ordered: false,
            },
        ];
        normalize_rtl_runs(
            &mut runs,
            &[],
            [0.0, 0.0, 612.0, 792.0],
            false,
            0,
            &HashMap::new(),
        );
        assert_eq!(runs[0].text, "مرحبا");
        assert!(runs[0].bold);
        assert_eq!(runs[1].text, "بالعالم");
        assert!(!runs[1].bold);
        assert!((runs[0].x - 72.0).abs() < 0.01);
        assert!((runs[1].end_x - 150.0).abs() < 0.01);
    }

    #[test]
    fn combining_mark_run_after_ltr_scans_linearly() {
        let marks: String = std::iter::repeat_n('\u{0301}', 10_000).collect();
        let input = format!("a{marks} תירבע");
        let expected = format!("a{marks} עברית");
        assert_eq!(visual_rtl_to_logical(&input), expected);

        // Marks immediately preceding an RTL base still attach to the RTL base.
        let rtl_marks: String = std::iter::repeat_n('\u{05B8}', 4).collect();
        let mixed = format!("a{rtl_marks}תירבע");
        let out = visual_rtl_to_logical(&mixed);
        assert!(out.starts_with('a'), "{out:?}");
        assert!(out.contains("ת\u{05B8}\u{05B8}\u{05B8}\u{05B8}"), "{out:?}");
    }

    #[test]
    fn normalize_rtl_runs_distinguishes_raw_tounicode_from_actual_text_brackets() {
        let mut raw_runs = vec![TextRun {
            text: "(نيسوق نيب صن)".into(),
            x: 72.0,
            y: 700.0,
            end_x: 150.0,
            font_size: 11.0,
            bold: false,
            italic: false,
            monospace: false,
            mcid: Some(0),
            is_artifact: false,
            rtl_ordered: false,
        }];
        normalize_rtl_runs(
            &mut raw_runs,
            &[Vec::new()],
            [0.0, 0.0, 612.0, 792.0],
            false,
            0,
            &HashMap::new(),
        );
        assert_eq!(raw_runs[0].text, "(نص بين قوسين)");

        let actual_text = ")نيسوق نيب صن(";
        let actual_ranges = vec![vec![0..1, actual_text.len() - 1..actual_text.len()]];
        let mut actual_runs = vec![TextRun {
            text: actual_text.into(),
            x: 72.0,
            y: 700.0,
            end_x: 150.0,
            font_size: 11.0,
            bold: false,
            italic: false,
            monospace: false,
            mcid: Some(0),
            is_artifact: false,
            rtl_ordered: false,
        }];
        normalize_rtl_runs(
            &mut actual_runs,
            &actual_ranges,
            [0.0, 0.0, 612.0, 792.0],
            false,
            0,
            &HashMap::new(),
        );
        assert_eq!(actual_runs[0].text, "(نص بين قوسين)");
    }

    #[test]
    fn normalize_rtl_runs_ltr_base_hebrew_number_and_english_order() {
        let mk = |text: &str, x: f64, end_x: f64| TextRun {
            text: text.into(),
            x,
            y: 660.0,
            end_x,
            font_size: 11.0,
            bold: false,
            italic: false,
            monospace: false,
            mcid: Some(1),
            is_artifact: false,
            rtl_ordered: false,
        };
        let mut mcid_dirs = HashMap::new();
        mcid_dirs.insert((0, 1), false);

        // Logical `עברית 42 English` under LTR base renders visually as
        // `["42", " תירבע", " English"]`.
        let mut heb_num_eng = vec![
            mk("42", 72.0, 84.24),
            mk(" תירבע", 84.24, 116.61),
            mk(" English", 116.61, 155.0),
        ];
        normalize_rtl_runs(
            &mut heb_num_eng,
            &[Vec::new(), Vec::new(), Vec::new()],
            [0.0, 0.0, 612.0, 792.0],
            true,
            0,
            &mcid_dirs,
        );
        let text: String = heb_num_eng.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, "עברית 42 English");

        // Logical `42 עברית English` under LTR base keeps the space on `"42 "`.
        let mut num_heb_eng = vec![
            mk("42 ", 72.0, 87.29),
            mk("תירבע", 87.29, 116.61),
            mk(" English", 116.61, 155.0),
        ];
        normalize_rtl_runs(
            &mut num_heb_eng,
            &[Vec::new(), Vec::new(), Vec::new()],
            [0.0, 0.0, 612.0, 792.0],
            true,
            0,
            &mcid_dirs,
        );
        let text: String = num_heb_eng.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, "42 עברית English");

        // Logical `English עברית 42` under LTR base.
        let mut eng_heb_num = vec![
            mk("English ", 72.0, 111.13),
            mk("42", 111.13, 123.37),
            mk(" תירבע", 123.37, 155.0),
        ];
        normalize_rtl_runs(
            &mut eng_heb_num,
            &[Vec::new(), Vec::new(), Vec::new()],
            [0.0, 0.0, 612.0, 792.0],
            true,
            0,
            &mcid_dirs,
        );
        let text: String = eng_heb_num.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, "English עברית 42");

        // Logical `עברית 42 שלום` embedded in an LTR line.
        let mut heb_num_heb = vec![
            mk("םולש ", 72.0, 100.0),
            mk("42", 100.0, 112.0),
            mk(" תירבע", 112.0, 144.0),
        ];
        normalize_rtl_runs(
            &mut heb_num_heb,
            &[Vec::new(), Vec::new(), Vec::new()],
            [0.0, 0.0, 612.0, 792.0],
            false,
            0,
            &mcid_dirs,
        );
        let text: String = heb_num_heb.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, "עברית 42 שלום");
    }
}
