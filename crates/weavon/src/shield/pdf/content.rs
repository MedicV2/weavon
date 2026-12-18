//! The content stream interpreter (ISO 32000-1, clauses 8 and 9). A scanner
//! writes the text that it reads in render mode 3 on the picture of the
//! page, so a person sees that text in the picture.

use std::collections::HashMap;
use std::rc::Rc;

use crate::shield::color::Rgb;
use crate::shield::markup::visible_paragraphs;
use crate::shield::rules;
use crate::shield::{Sink, Site};

use super::font::{self, Font};
use super::geometry::{
    Area, IDENTITY, Matrix, apply, contains, mostly_inside, mostly_outside, multiply, samples,
    transform_area,
};
use super::lex::{Dict, Lexer, Object, Token, get};
use super::space::{self, Base, Space};
use super::{Document, Page, check, text_string};

const RENDER_STROKE: u8 = 1;
const RENDER_INVISIBLE: u8 = 3;
const RENDER_CLIP: u8 = 7;

/// The count of area tests that one page may run to find the paint under
/// each text run and the paint over it.
const AREA_CHECKS: usize = 1 << 24;

/// The most form XObjects that one page may draw.
const MAX_PAGE_FORMS: usize = 1 << 10;

/// The smallest image, in pixels on each side, that can be the picture of a
/// scanned page.
const MIN_SCAN_PIXELS: f64 = 32.0;

#[derive(Debug, Clone)]
struct Graphics {
    ctm: Matrix,
    fill: Option<Rgb>,
    stroke: Option<Rgb>,
    fill_space: Space,
    stroke_space: Space,
    fill_alpha: f64,
    stroke_alpha: f64,
    clip: Option<Area>,
    font: Option<Rc<Font>>,
    size: f64,
    render: u8,
    char_space: f64,
    word_space: f64,
    scale: f64,
    leading: f64,
    rise: f64,
}

impl Default for Graphics {
    fn default() -> Self {
        Graphics {
            ctm: IDENTITY,
            fill: Some(Rgb::new(0.0, 0.0, 0.0)),
            stroke: Some(Rgb::new(0.0, 0.0, 0.0)),
            fill_space: Space::Device(Base::Gray),
            stroke_space: Space::Device(Base::Gray),
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            clip: None,
            font: None,
            size: 0.0,
            render: 0,
            char_space: 0.0,
            word_space: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
        }
    }
}

/// A run of visible text.
struct Run {
    points: [(f64, f64); 5],
    /// The count of paints before the run.
    paints: usize,
    range: (usize, usize),
}

#[derive(Default)]
struct Text {
    visible: String,
    invisible: String,
    outside: String,
    replacement: Vec<String>,
    comments: Vec<String>,
    runs: Vec<Run>,
}

impl Text {
    fn separate(&mut self, separator: &str) {
        for buffer in [&mut self.visible, &mut self.invisible, &mut self.outside] {
            if !buffer.is_empty() && !buffer.ends_with(separator) {
                buffer.push_str(separator);
            }
        }
    }
}

/// The text of a form XObject, such as the appearance of an annotation.
pub(super) struct FormText {
    pub(super) visible: String,
    pub(super) hidden: String,
}

#[derive(Clone, Copy)]
enum Paint {
    Color(Rgb),
    Unknown,
    /// An image. A scanned page is an image of at least
    /// [`MIN_SCAN_PIXELS`] on each side.
    Image {
        scan: bool,
    },
}

impl Paint {
    fn covers(self) -> bool {
        matches!(self, Paint::Color(_) | Paint::Image { .. })
    }
}

/// The fonts and the color spaces that one resource dictionary names. A
/// form with its own resources has its own scope, so its font `/F1` is not
/// the font `/F1` of the page.
#[derive(Default)]
struct Scope {
    fonts: HashMap<String, Rc<Font>>,
    spaces: HashMap<String, Space>,
}

struct Interpreter<'d, 'a, 's, 'o> {
    document: &'d Document<'a>,
    sink: &'s mut Sink<'o>,
    site: &'s Site,
    page: Area,
    text: Text,
    state: Graphics,
    stack: Vec<Graphics>,
    text_matrix: Matrix,
    line_matrix: Matrix,
    /// The text matrix at the end of the last text run of the text object,
    /// and whether the advance of that run is an estimate.
    last_end: Option<(Matrix, bool)>,
    paints: Vec<(Area, Paint)>,
    path: Option<Area>,
    scopes: Vec<Scope>,
    plain: Rc<Font>,
    forms: Vec<u32>,
    forms_drawn: usize,
    checks: usize,
    noted: Notes,
}

/// The notes that the interpreter gives at most once for each page.
#[derive(Default)]
struct Notes {
    checks: bool,
    forms: bool,
    nesting: bool,
}

pub(super) fn page(document: &Document<'_>, sink: &mut Sink<'_>, page: &Page, site: &Site) {
    let streams: Vec<&Object> = match page.contents().map(|contents| document.resolve(contents)) {
        Some(Object::Array(items)) => items.iter().collect(),
        Some(stream @ Object::Stream(..)) => vec![stream],
        _ => Vec::new(),
    };
    let mut data = Vec::new();
    for stream in streams {
        let Some(decoded) = document.stream_data(sink, stream, site) else {
            continue;
        };
        data.extend_from_slice(&decoded);
        data.push(b'\n');
    }
    let mut interpreter = Interpreter::new(document, sink, site, page.visible_box);
    interpreter.run(&data, page.resources.as_ref(), 0);
    interpreter.occlude();
    let text = interpreter.text;
    sink.unicode(site, &text.visible);
    visible_paragraphs(sink, site, &text.visible);
    check(sink, rules::PDF_INVISIBLE, site, &text.invisible);
    check(sink, rules::PDF_OFFPAGE, site, &text.outside);
    for replacement in &text.replacement {
        check(sink, rules::PDF_ATTR, site, replacement);
    }
    for comment in &text.comments {
        check(sink, rules::PDF_COMMENT, site, comment);
    }
}

pub(super) fn form_text(
    document: &Document<'_>,
    sink: &mut Sink<'_>,
    form: &Object,
    page: &Page,
    site: &Site,
) -> FormText {
    let Some(data) = document.stream_data(sink, form, site) else {
        return FormText {
            visible: String::new(),
            hidden: String::new(),
        };
    };
    let resources = form
        .dict()
        .and_then(|dict| document.resolve_dict(get(dict, "Resources")))
        .or(page.resources.as_ref());
    let mut interpreter = Interpreter::new(
        document,
        sink,
        site,
        [f64::MIN, f64::MIN, f64::MAX, f64::MAX],
    );
    interpreter.run(&data, resources, 0);
    interpreter.occlude();
    let text = interpreter.text;
    FormText {
        visible: text.visible,
        hidden: [text.invisible, text.outside].join("\n"),
    }
}

/// Returns all the text of a content stream, read with the resources of the
/// stream itself and no page.
pub(super) fn loose_text(
    document: &Document<'_>,
    sink: &mut Sink<'_>,
    stream: &Object,
    site: &Site,
) -> String {
    let Some(data) = document.stream_data(sink, stream, site) else {
        return String::new();
    };
    let resources = stream
        .dict()
        .and_then(|dict| document.resolve_dict(get(dict, "Resources")));
    let mut interpreter = Interpreter::new(
        document,
        sink,
        site,
        [f64::MIN, f64::MIN, f64::MAX, f64::MAX],
    );
    interpreter.run(&data, resources, 0);
    let text = interpreter.text;
    [text.visible, text.invisible, text.outside].join("\n")
}

impl<'d, 'a, 's, 'o> Interpreter<'d, 'a, 's, 'o> {
    fn new(document: &'d Document<'a>, sink: &'s mut Sink<'o>, site: &'s Site, page: Area) -> Self {
        Interpreter {
            document,
            sink,
            site,
            page,
            text: Text::default(),
            state: Graphics::default(),
            stack: Vec::new(),
            text_matrix: IDENTITY,
            line_matrix: IDENTITY,
            last_end: None,
            paints: Vec::new(),
            path: None,
            scopes: Vec::new(),
            plain: Rc::new(Font::plain()),
            forms: Vec::new(),
            forms_drawn: 0,
            checks: AREA_CHECKS,
            noted: Notes::default(),
        }
    }

    fn run(&mut self, data: &[u8], resources: Option<&Dict>, depth: usize) {
        let mut lexer = Lexer::new(data, 0, self.document.max_depth);
        let mut operands: Vec<Object> = Vec::new();
        self.scopes.push(Scope::default());
        while let Some(token) = lexer.token() {
            match token {
                Token::Object(object) => {
                    if operands.len() < 64 {
                        operands.push(object);
                    }
                }
                Token::Keyword(operator) => {
                    if operator == "BI" {
                        self.inline_image(&mut lexer);
                    } else {
                        self.operator(&operator, &operands, resources, depth);
                    }
                    operands.clear();
                }
            }
        }
        self.scopes.pop();
        if lexer.too_deep && !self.noted.nesting {
            self.noted.nesting = true;
            self.sink.incomplete(
                self.site,
                "The arrays or dictionaries of the content nest deeper than the limit, so the scan did not read the deepest ones.".to_owned(),
            );
        }
        self.text.comments.extend(
            lexer
                .comments
                .iter()
                .map(|(_, comment)| String::from_utf8_lossy(comment).into_owned()),
        );
    }

    /// Spends `checked` area tests. When `stopped` is true, the budget ran
    /// out before a test found its answer.
    fn spend(&mut self, checked: usize, stopped: bool) {
        self.checks = self.checks.saturating_sub(checked);
        if stopped && !self.noted.checks {
            self.noted.checks = true;
            self.sink.incomplete(
                self.site,
                "The page has more paints than the scan compares, so the scan did not check which paints hide the rest of the text.".to_owned(),
            );
        }
    }

    /// Returns the paint on top at `point`, and the color under the text. An
    /// image does not change the color under the text, so white text over an
    /// image on a white page stays invisible.
    fn under(&mut self, point: (f64, f64)) -> (Option<Paint>, Option<Rgb>) {
        let mut top = None;
        let mut background = Some(Rgb::WHITE);
        let mut checked = 0;
        let mut done = false;
        for &(area, paint) in self.paints.iter().rev().take(self.checks) {
            checked += 1;
            if !contains(area, point) {
                continue;
            }
            top.get_or_insert(paint);
            match paint {
                Paint::Image { .. } => {}
                Paint::Color(color) => {
                    background = Some(color);
                    done = true;
                    break;
                }
                Paint::Unknown => {
                    background = None;
                    done = true;
                    break;
                }
            }
        }
        self.spend(checked, !done && checked < self.paints.len());
        (top, background)
    }

    /// Moves each visible run that a later opaque paint mostly covers to the
    /// invisible text.
    fn occlude(&mut self) {
        let runs = std::mem::take(&mut self.text.runs);
        let mut covered = Vec::new();
        for run in &runs {
            let later = self.paints.get(run.paints..).unwrap_or(&[]);
            let mut checked = 0;
            let hit = later.iter().take(self.checks).any(|&(area, paint)| {
                checked += 1;
                paint.covers() && mostly_inside(area, &run.points)
            });
            self.spend(checked, !hit && checked < later.len());
            if hit {
                covered.push(run.range);
            }
        }
        if covered.is_empty() {
            return;
        }
        let visible = std::mem::take(&mut self.text.visible);
        let mut at = 0;
        for (start, end) in covered {
            self.text
                .visible
                .push_str(visible.get(at..start).unwrap_or(""));
            if !self.text.invisible.is_empty() {
                self.text.invisible.push(' ');
            }
            self.text
                .invisible
                .push_str(visible.get(start..end).unwrap_or(""));
            at = end;
        }
        self.text.visible.push_str(visible.get(at..).unwrap_or(""));
    }

    fn image_paint(&self, width: Option<f64>, height: Option<f64>) -> (Area, Paint) {
        let area = transform_area(self.state.ctm, [0.0, 0.0, 1.0, 1.0]);
        let pixels = |value: Option<f64>| value.is_some_and(|value| value >= MIN_SCAN_PIXELS);
        let scan = pixels(width)
            && pixels(height)
            && area[2] - area[0] >= MIN_SCAN_PIXELS / 2.0
            && area[3] - area[1] >= MIN_SCAN_PIXELS / 2.0;
        (area, Paint::Image { scan })
    }

    fn inline_image(&mut self, lexer: &mut Lexer<'_>) {
        let mut entries = Vec::new();
        loop {
            match lexer.token() {
                Some(Token::Keyword(word)) if word == "ID" => break,
                Some(Token::Object(object)) if entries.len() < 64 => entries.push(object),
                Some(_) => {}
                None => break,
            }
        }
        let value = |keys: [&str; 2]| {
            entries
                .chunks(2)
                .find(|pair| {
                    pair.first()
                        .and_then(Object::name)
                        .is_some_and(|name| keys.contains(&name))
                })
                .and_then(|pair| pair.get(1))
                .and_then(Object::number)
        };
        let paint = self.image_paint(value(["W", "Width"]), value(["H", "Height"]));
        let mut at = lexer.at + 1;
        loop {
            let Some(found) = super::find_from(lexer.bytes, at, b"EI") else {
                lexer.at = lexer.bytes.len();
                break;
            };
            let before = found
                .checked_sub(1)
                .and_then(|index| lexer.bytes.get(index))
                .copied();
            let after = lexer.bytes.get(found + 2).copied();
            if before.is_some_and(super::lex::is_white) && after.is_none_or(super::lex::is_white) {
                lexer.at = found + 2;
                break;
            }
            at = found + 2;
        }
        self.paints.push(paint);
    }

    fn operator(
        &mut self,
        operator: &str,
        operands: &[Object],
        resources: Option<&Dict>,
        depth: usize,
    ) {
        let numbers: Vec<f64> = operands.iter().filter_map(Object::number).collect();
        if self.set_color(operator, operands, &numbers, resources) {
            return;
        }
        let number = |index: usize| numbers.get(index).copied().unwrap_or(0.0);
        let matrix = || {
            [
                number(0),
                number(1),
                number(2),
                number(3),
                number(4),
                number(5),
            ]
        };
        match operator {
            "q" => {
                if self.stack.len() < 256 {
                    self.stack.push(self.state.clone());
                }
            }
            "Q" => {
                if let Some(state) = self.stack.pop() {
                    self.state = state;
                }
            }
            "cm" if numbers.len() == 6 => self.state.ctm = multiply(matrix(), self.state.ctm),
            "re" => {
                let area = [
                    number(0),
                    number(1),
                    number(0) + number(2),
                    number(1) + number(3),
                ];
                let area = [
                    area[0].min(area[2]),
                    area[1].min(area[3]),
                    area[0].max(area[2]),
                    area[1].max(area[3]),
                ];
                self.extend_path(transform_area(self.state.ctm, area));
            }
            "m" | "l" => self.extend_path(transform_area(
                self.state.ctm,
                [number(0), number(1), number(0), number(1)],
            )),
            "c" => {
                for pair in [(0, 1), (2, 3), (4, 5)] {
                    self.extend_path(transform_area(
                        self.state.ctm,
                        [
                            number(pair.0),
                            number(pair.1),
                            number(pair.0),
                            number(pair.1),
                        ],
                    ));
                }
            }
            "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                if let Some(area) = self.path.take() {
                    let paint = match self.state.fill {
                        Some(color) if self.state.fill_alpha >= 0.9 && color.alpha >= 0.9 => {
                            Paint::Color(color)
                        }
                        _ => Paint::Unknown,
                    };
                    self.paints.push((area, paint));
                }
            }
            "S" | "s" | "n" => self.path = None,
            "W" | "W*" => {
                if let Some(area) = self.path {
                    self.state.clip = Some(match self.state.clip {
                        Some(clip) => [
                            clip[0].max(area[0]),
                            clip[1].max(area[1]),
                            clip[2].min(area[2]),
                            clip[3].min(area[3]),
                        ],
                        None => area,
                    });
                }
            }
            "gs" => self.ext_state(operands, resources),
            "BT" => {
                self.text_matrix = IDENTITY;
                self.line_matrix = IDENTITY;
                self.last_end = None;
            }
            "ET" => self.text.separate("\n"),
            "Tf" => {
                self.state.size = number(0);
                self.state.font = operands
                    .first()
                    .and_then(Object::name)
                    .map(|name| self.font(name, resources));
            }
            "Tr" => {
                self.state.render =
                    u8::try_from(super::lex::whole(number(0)).unwrap_or(0).min(7)).unwrap_or(0)
            }
            "Tc" => self.state.char_space = number(0),
            "Tw" => self.state.word_space = number(0),
            "Tz" => self.state.scale = number(0) / 100.0,
            "TL" => self.state.leading = number(0),
            "Ts" => self.state.rise = number(0),
            "Td" => self.next_line(number(0), number(1)),
            "TD" => {
                self.state.leading = -number(1);
                self.next_line(number(0), number(1));
            }
            "T*" => self.next_line(0.0, -self.state.leading),
            "Tm" if numbers.len() == 6 => {
                self.text_matrix = matrix();
                self.line_matrix = self.text_matrix;
                self.reposition();
            }
            "Tj" => self.show_operand(operands.first()),
            "'" => {
                self.next_line(0.0, -self.state.leading);
                self.show_operand(operands.first());
            }
            "\"" => {
                self.state.word_space = number(0);
                self.state.char_space = number(1);
                self.next_line(0.0, -self.state.leading);
                self.show_operand(operands.get(2));
            }
            "TJ" => {
                for item in operands.first().and_then(Object::array).unwrap_or(&[]) {
                    match item {
                        Object::String(bytes) => self.show(bytes),
                        Object::Number(adjust) => {
                            if *adjust < -200.0 {
                                self.text.separate(" ");
                            }
                            let shift = -adjust / 1000.0 * self.state.size * self.state.scale;
                            self.text_matrix =
                                multiply([1.0, 0.0, 0.0, 1.0, shift, 0.0], self.text_matrix);
                        }
                        _ => {}
                    }
                }
            }
            "Do" => self.draw(operands, resources, depth),
            "BDC" | "DP" => self.marked(operands, resources),
            _ => {}
        }
    }

    fn extend_path(&mut self, area: Area) {
        self.path = Some(match self.path {
            Some(path) => [
                path[0].min(area[0]),
                path[1].min(area[1]),
                path[2].max(area[2]),
                path[3].max(area[3]),
            ],
            None => area,
        });
    }

    fn ext_state(&mut self, operands: &[Object], resources: Option<&Dict>) {
        let Some(name) = operands.first().and_then(Object::name) else {
            return;
        };
        let Some(state) = self
            .resource(resources, "ExtGState", name)
            .and_then(|state| state.dict().cloned())
        else {
            return;
        };
        if let Some(alpha) = self.document.value(&state, "ca").and_then(Object::number) {
            self.state.fill_alpha = alpha;
        }
        if let Some(alpha) = self.document.value(&state, "CA").and_then(Object::number) {
            self.state.stroke_alpha = alpha;
        }
    }

    fn resource(&self, resources: Option<&Dict>, kind: &str, name: &str) -> Option<Object> {
        let group = self.document.resolve_dict(get(resources?, kind))?;
        get(group, name).map(|value| self.document.resolve(value).clone())
    }

    fn next_line(&mut self, x: f64, y: f64) {
        self.line_matrix = multiply([1.0, 0.0, 0.0, 1.0, x, y], self.line_matrix);
        self.text_matrix = self.line_matrix;
        self.reposition();
    }

    /// Separates the next text run from the last one by the move between
    /// them. A run on the same line gets a space only when the gap is wider
    /// than the error of the glyph widths, so text that a document writes
    /// one glyph at a time stays one word.
    fn reposition(&mut self) {
        let Some((end, estimated)) = self.last_end else {
            return;
        };
        let old = multiply(end, self.state.ctm);
        let new = multiply(self.text_matrix, self.state.ctm);
        let length = old[0].hypot(old[1]);
        let em = self.state.size.abs() * length;
        let height = self.state.size.abs() * old[2].hypot(old[3]);
        let separator = if em <= 0.0 || height <= 0.0 {
            " "
        } else {
            let (dx, dy) = (new[4] - old[4], new[5] - old[5]);
            let (ux, uy) = (old[0] / length, old[1] / length);
            let along = dx * ux + dy * uy;
            let across = (dy * ux - dx * uy).abs();
            let threshold = if estimated { 0.3 } else { 0.15 };
            if across > height * 1.8 {
                "\n\n"
            } else if across > height * 0.5 {
                "\n"
            } else if along.abs() > em * threshold {
                " "
            } else {
                ""
            }
        };
        if !separator.is_empty() {
            self.text.separate(separator);
        }
    }

    fn show_operand(&mut self, operand: Option<&Object>) {
        if let Some(Object::String(bytes)) = operand {
            self.show(bytes);
        }
    }

    /// Sets the color of a color operator, or returns `false` for another
    /// operator. An operator in lowercase sets the fill color, and the same
    /// operator in uppercase sets the stroke color (ISO 32000-1, clause 8.6.8).
    fn set_color(
        &mut self,
        operator: &str,
        operands: &[Object],
        numbers: &[f64],
        resources: Option<&Dict>,
    ) -> bool {
        let stroke = operator.starts_with(|c: char| c.is_ascii_uppercase());
        let current = if stroke {
            &self.state.stroke_space
        } else {
            &self.state.fill_space
        };
        let (space, color) = weavon_ast::match_name! { operator,
            "g" | "G" => {
                let space = Space::Device(Base::Gray);
                let color = space.color(numbers);
                (space, color)
            },
            "rg" | "RG" => {
                let space = Space::Device(Base::Rgb);
                let color = space.color(numbers);
                (space, color)
            },
            "k" | "K" => {
                let space = Space::Device(Base::Cmyk);
                let color = space.color(numbers);
                (space, color)
            },
            "sc" | "scn" | "SC" | "SCN" => {
                let color = if operands
                    .iter()
                    .any(|operand| matches!(operand, Object::Name(_)))
                {
                    None
                } else {
                    current.color(numbers)
                };
                (current.clone(), color)
            },
            "cs" | "CS" => {
                let space = operands
                    .first()
                    .and_then(Object::name)
                    .map_or(Space::Other, |name| self.space(name, resources));
                let color = space.initial();
                (space, color)
            },
            _ => return false,
        };
        if stroke {
            self.state.stroke_space = space;
            self.state.stroke = color;
        } else {
            self.state.fill_space = space;
            self.state.fill = color;
        }
        true
    }

    fn space(&mut self, name: &str, resources: Option<&Dict>) -> Space {
        if let Some(space) = self.scopes.last().and_then(|scope| scope.spaces.get(name)) {
            return space.clone();
        }
        let space = space::read(self.document, self.sink, self.site, resources, name);
        if let Some(scope) = self.scopes.last_mut() {
            scope.spaces.insert(name.to_owned(), space.clone());
        }
        space
    }

    fn show(&mut self, bytes: &[u8]) {
        let font = self
            .state
            .font
            .clone()
            .unwrap_or_else(|| Rc::clone(&self.plain));
        if !font.readable {
            return;
        }
        let decoded = font.decode(bytes);
        let matrix = multiply(self.text_matrix, self.state.ctm);
        let origin = apply(matrix, 0.0, self.state.rise);
        let glyphs = (if font.wide {
            bytes.len().div_ceil(2)
        } else {
            bytes.len()
        }) as f64;
        let spaces = bytes.iter().filter(|&&byte| byte == b' ').count() as f64;
        let widths = font.advance(bytes);
        let estimated = widths.is_none();
        let advance = (widths.unwrap_or(glyphs * 0.5) * self.state.size
            + glyphs * self.state.char_space
            + spaces * self.state.word_space)
            * self.state.scale;
        let after = multiply([1.0, 0.0, 0.0, 1.0, advance, 0.0], self.text_matrix);
        let end = apply(multiply(after, self.state.ctm), 0.0, self.state.rise);
        let points = samples(origin, end);
        let height = self.state.size.abs() * matrix[2].hypot(matrix[3]);
        let width = self.state.size.abs() * matrix[0].hypot(matrix[1]) * self.state.scale.abs();
        let (color, alpha) = if self.state.render == RENDER_STROKE {
            (self.state.stroke, self.state.stroke_alpha)
        } else {
            (self.state.fill, self.state.fill_alpha)
        };
        let (top, background) = self.under(origin);
        let blends = match (color, background) {
            (Some(color), Some(background)) => color.with_alpha(alpha as f32).hides_on(background),
            _ => false,
        };
        let scanned = self.state.render == RENDER_INVISIBLE
            && matches!(top, Some(Paint::Image { scan: true }));
        let clipped = self.state.clip.is_some_and(|clip| {
            clip[2] - clip[0] < 0.5 || clip[3] - clip[1] < 0.5 || mostly_outside(clip, &points)
        });
        let invisible = (matches!(self.state.render, RENDER_INVISIBLE | RENDER_CLIP) && !scanned)
            || alpha < 0.1
            || height.min(width) <= 1.5
            || blends
            || clipped;
        if invisible {
            self.text.invisible.push_str(&decoded);
        } else if mostly_outside(self.page, &points) {
            self.text.outside.push_str(&decoded);
        } else {
            let start = self.text.visible.len();
            self.text.visible.push_str(&decoded);
            self.text.runs.push(Run {
                points,
                paints: self.paints.len(),
                range: (start, self.text.visible.len()),
            });
        }
        self.text_matrix = after;
        self.last_end = Some((after, estimated));
    }

    /// Returns the font that `name` names in the resources. A font object
    /// gets one load for the whole document, and a font that the resources
    /// hold directly gets one load for each content stream.
    fn font(&mut self, name: &str, resources: Option<&Dict>) -> Rc<Font> {
        if let Some(font) = self.scopes.last().and_then(|scope| scope.fonts.get(name)) {
            return Rc::clone(font);
        }
        let entry = resources
            .and_then(|resources| self.document.resolve_dict(get(resources, "Font")))
            .and_then(|group| get(group, name));
        let number = match entry {
            Some(Object::Ref(number)) => Some(*number),
            _ => None,
        };
        let cached = number.and_then(|number| self.document.fonts.borrow().get(&number).cloned());
        let font = match (cached, entry.map(|entry| self.document.resolve(entry))) {
            (Some(font), _) => font,
            (None, Some(Object::Dict(dict) | Object::Stream(dict, _, _))) => {
                let mut entries = self.document.entries.borrow_mut();
                let font = Rc::new(font::load(
                    self.document,
                    self.sink,
                    self.site,
                    dict,
                    &mut entries,
                ));
                drop(entries);
                if !font.readable {
                    self.sink.incomplete(
                        self.site,
                        weavon_ast::join_text!(
                            "The font ",
                            name,
                            " has no map to Unicode, so the scan could not read its text."
                        ),
                    );
                }
                if let Some(number) = number {
                    self.document
                        .fonts
                        .borrow_mut()
                        .insert(number, Rc::clone(&font));
                }
                font
            }
            (None, _) => Rc::clone(&self.plain),
        };
        if let Some(scope) = self.scopes.last_mut() {
            scope.fonts.insert(name.to_owned(), Rc::clone(&font));
        }
        font
    }

    fn draw(&mut self, operands: &[Object], resources: Option<&Dict>, depth: usize) {
        let Some(name) = operands.first().and_then(Object::name) else {
            return;
        };
        let Some(resources_dict) = resources else {
            return;
        };
        let Some(group) = self.document.resolve_dict(get(resources_dict, "XObject")) else {
            return;
        };
        let Some(reference) = get(group, name) else {
            return;
        };
        let number = match reference {
            Object::Ref(number) => *number,
            _ => 0,
        };
        let object = self.document.resolve(reference);
        let Some(dict) = object.dict() else {
            return;
        };
        if self.document.value(dict, "Subtype").and_then(Object::name) != Some("Form") {
            let size = |key: &str| self.document.value(dict, key).and_then(Object::number);
            let paint = self.image_paint(size("Width"), size("Height"));
            self.paints.push(paint);
            return;
        }
        if depth >= self.document.max_depth || self.forms.contains(&number) {
            self.sink.incomplete(
                self.site,
                "The forms of the page nest too deep, so the scan did not read the deepest form."
                    .to_owned(),
            );
            return;
        }
        let left = self.document.forms_left.get();
        if self.forms_drawn >= MAX_PAGE_FORMS || left == 0 {
            if !self.noted.forms {
                self.noted.forms = true;
                self.sink.incomplete(
                    self.site,
                    "The page draws more forms than the limit, so the scan did not read the rest of the forms.".to_owned(),
                );
            }
            return;
        }
        self.forms_drawn += 1;
        self.document.forms_left.set(left - 1);
        let Some(data) = self.document.stream_data(self.sink, object, self.site) else {
            return;
        };
        let matrix = self
            .document
            .value(dict, "Matrix")
            .and_then(Object::array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| self.document.resolve(item).number())
                    .collect::<Vec<f64>>()
            })
            .and_then(|values| <[f64; 6]>::try_from(values).ok())
            .unwrap_or(IDENTITY);
        let inner = self
            .document
            .resolve_dict(get(dict, "Resources"))
            .or(resources);
        let saved = (
            self.state.clone(),
            self.text_matrix,
            self.line_matrix,
            self.last_end,
        );
        self.state.ctm = multiply(matrix, self.state.ctm);
        self.forms.push(number);
        self.run(&data, inner, depth + 1);
        self.forms.pop();
        (
            self.state,
            self.text_matrix,
            self.line_matrix,
            self.last_end,
        ) = saved;
    }

    fn marked(&mut self, operands: &[Object], resources: Option<&Dict>) {
        let properties = match operands.get(1) {
            Some(Object::Dict(dict)) => Some(dict.clone()),
            Some(Object::Name(name)) => self
                .resource(resources, "Properties", name)
                .and_then(|properties| properties.dict().cloned()),
            _ => None,
        };
        for key in ["ActualText", "Alt", "E"] {
            if let Some(Object::String(value)) = properties
                .as_ref()
                .and_then(|dict| self.document.value(dict, key))
            {
                self.text.replacement.push(text_string(value));
            }
        }
    }
}
