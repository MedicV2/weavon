use std::collections::{BTreeMap, HashMap};
use std::f64::consts::SQRT_2;
use std::ops::Range;
use std::rc::Rc;

use crate::content::Item;
use crate::error::Result;
use crate::font::{Font, StandardFont};
use crate::geometry::{Bounds, Matrix};
use crate::object::{Dict, Name, ObjRef, Object};
use crate::overlay::Overlay;

pub(crate) struct Glyph {
    pub(crate) item: usize,
    pub(crate) part: usize,
    pub(crate) bytes: Range<usize>,
    pub(crate) text: String,
    pub(crate) bounds: Bounds,
    pub(crate) origin: (f64, f64),
    pub(crate) height: f64,
    pub(crate) tj_advance: f64,
}

pub(crate) enum Mark {
    /// The painting operation of a path: the box of the path on the page
    /// and the index of its first operation.
    Path {
        first: usize,
        bounds: Bounds,
        clip: bool,
    },
    /// An image XObject or an inline image, with the box of its unit
    /// square on the page.
    Image(Bounds),
    /// A form XObject with the matrix from its space to the page.
    Form {
        name: Name,
        r: ObjRef,
        ctm: Matrix,
    },
    Shading {
        clip: Bounds,
    },
    /// A `BDC` operation and the glyphs before its `EMC`.
    Marked(Range<usize>),
}

pub(crate) struct Walk {
    pub(crate) glyphs: Vec<Glyph>,
    pub(crate) marks: BTreeMap<usize, Mark>,
}

#[derive(Default)]
pub(crate) struct Fonts(HashMap<ObjRef, Rc<Font>>);

#[derive(Clone)]
struct State {
    ctm: Matrix,
    font: Option<Rc<Font>>,
    size: f64,
    char_spacing: f64,
    word_spacing: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    line_width: f64,
    stroke: Stroke,
    clip: Clip,
}

#[derive(Clone, Copy)]
struct Stroke {
    cap: i64,
    join: i64,
    miter_limit: f64,
}

impl Stroke {
    /// The farthest point of the outline of a stroke from its path, in
    /// half line widths (ISO 32000-1, 8.4.3.3 to 8.4.3.5).
    fn reach(self, joins: bool) -> f64 {
        let cap = if self.cap == 2 { SQRT_2 } else { 1.0 };
        let join = if joins && self.join == 0 {
            self.miter_limit.max(1.0)
        } else {
            1.0
        };
        cap.max(join)
    }
}

#[derive(Clone, Copy)]
enum Clip {
    Page,
    Inside(Bounds),
    Nowhere,
}

struct Text {
    matrix: Matrix,
    line: Matrix,
}

pub(crate) fn walk(
    overlay: &Overlay<'_, '_>,
    items: &[Item],
    resources: &Dict,
    ctm: Matrix,
    fonts: &mut Fonts,
) -> Result<Walk> {
    let mut walker = Walker {
        overlay,
        resources,
        fonts,
        state: State {
            ctm,
            font: None,
            size: 0.0,
            char_spacing: 0.0,
            word_spacing: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            line_width: 1.0,
            stroke: Stroke {
                cap: 0,
                join: 0,
                miter_limit: 10.0,
            },
            clip: Clip::Page,
        },
        saved: Vec::new(),
        text: Text {
            matrix: Matrix::IDENTITY,
            line: Matrix::IDENTITY,
        },
        path: None,
        marked: Vec::new(),
        out: Walk {
            glyphs: Vec::new(),
            marks: BTreeMap::new(),
        },
    };
    for (index, item) in items.iter().enumerate() {
        if index % 1024 == 0 {
            overlay.limits().check()?;
        }
        match item {
            Item::Op { operands, operator } => walker.op(index, operator, operands)?,
            Item::Image { .. } => {
                let bounds = walker.state.ctm.bounds(Bounds::new(0.0, 0.0, 1.0, 1.0));
                walker.out.marks.insert(index, Mark::Image(bounds));
            }
        }
    }
    Ok(walker.out)
}

struct Walker<'w, 'o, 'd, 's> {
    overlay: &'o Overlay<'d, 's>,
    resources: &'w Dict,
    fonts: &'w mut Fonts,
    state: State,
    saved: Vec<State>,
    text: Text,
    path: Option<OpenPath>,
    marked: Vec<Option<OpenMarked>>,
    out: Walk,
}

#[derive(Clone, Copy)]
struct OpenPath {
    first: usize,
    bounds: Bounds,
    clip: bool,
    drawn: bool,
    joins: bool,
}

struct OpenMarked {
    item: usize,
    first_glyph: usize,
}

fn numbers<const N: usize>(operands: &[Object]) -> Option<[f64; N]> {
    let mut out = [0.0; N];
    if operands.len() < N {
        return None;
    }
    for (slot, operand) in out.iter_mut().zip(&operands[operands.len() - N..]) {
        *slot = operand.as_number().filter(|value| value.is_finite())?;
    }
    Some(out)
}

impl Walker<'_, '_, '_, '_> {
    fn op(&mut self, index: usize, operator: &[u8], operands: &[Object]) -> Result<()> {
        let state = &mut self.state;
        match operator {
            b"q" => self.saved.push(state.clone()),
            b"Q" => {
                if let Some(saved) = self.saved.pop() {
                    self.state = saved;
                }
            }
            b"cm" => {
                if let Some(values) = numbers::<6>(operands) {
                    state.ctm = Matrix(values).then(state.ctm);
                }
            }
            b"w" => state.line_width = numbers::<1>(operands).map_or(1.0, |[width]| width.abs()),
            b"J" => state.stroke.cap = numbers::<1>(operands).map_or(0, |[cap]| cap as i64),
            b"j" => state.stroke.join = numbers::<1>(operands).map_or(0, |[join]| join as i64),
            b"M" => {
                state.stroke.miter_limit = numbers::<1>(operands).map_or(10.0, |[limit]| limit);
            }
            b"BT" => {
                self.text.matrix = Matrix::IDENTITY;
                self.text.line = Matrix::IDENTITY;
            }
            b"Tf" => {
                if let ([Object::Name(name), ..], Some([size])) = (operands, numbers::<1>(operands))
                {
                    state.size = size;
                    let name = name.clone();
                    self.state.font = Some(self.font(&name)?);
                }
            }
            b"Tc" => state.char_spacing = numbers::<1>(operands).map_or(0.0, |[value]| value),
            b"Tw" => state.word_spacing = numbers::<1>(operands).map_or(0.0, |[value]| value),
            b"Tz" => state.scale = numbers::<1>(operands).map_or(1.0, |[value]| value / 100.0),
            b"TL" => state.leading = numbers::<1>(operands).map_or(0.0, |[value]| value),
            b"Ts" => state.rise = numbers::<1>(operands).map_or(0.0, |[value]| value),
            b"Td" | b"TD" => {
                if let Some([x, y]) = numbers::<2>(operands) {
                    if operator == b"TD" {
                        state.leading = -y;
                    }
                    self.next_line(x, y);
                }
            }
            b"Tm" => {
                if let Some(values) = numbers::<6>(operands) {
                    self.text.matrix = Matrix(values);
                    self.text.line = Matrix(values);
                }
            }
            b"T*" => self.next_line(0.0, -self.state.leading),
            b"Tj" => self.show_operand(index, operands, 0),
            b"'" => {
                self.next_line(0.0, -self.state.leading);
                self.show_operand(index, operands, 0);
            }
            b"\"" => {
                if let Some([word, char_spacing]) = numbers::<2>(&operands[..operands.len().min(2)])
                {
                    self.state.word_spacing = word;
                    self.state.char_spacing = char_spacing;
                }
                self.next_line(0.0, -self.state.leading);
                self.show_operand(index, operands, 2);
            }
            b"TJ" => {
                let Some(Object::Array(parts)) = operands.first() else {
                    return Ok(());
                };
                for (part, value) in parts.iter().enumerate() {
                    match value {
                        Object::String(string) => self.show(index, part, &string.bytes),
                        number => {
                            if let Some(adjust) =
                                number.as_number().filter(|value| value.is_finite())
                            {
                                let shift = -adjust / 1000.0 * self.state.size * self.state.scale;
                                self.text.matrix =
                                    Matrix::translate(shift, 0.0).then(self.text.matrix);
                            }
                        }
                    }
                }
            }
            b"m" => self.extend_path(index, operands, 2, false),
            b"l" => self.extend_path(index, operands, 2, true),
            b"c" => self.extend_path(index, operands, 6, true),
            b"v" | b"y" => self.extend_path(index, operands, 4, true),
            b"re" => {
                if let Some([x, y, width, height]) = numbers::<4>(operands) {
                    let corners = [
                        (x, y),
                        (x + width, y),
                        (x, y + height),
                        (x + width, y + height),
                    ];
                    for (x, y) in corners {
                        self.add_point(index, x, y);
                    }
                    self.close_subpath(true);
                }
            }
            b"h" => self.close_subpath(false),
            b"W" | b"W*" => {
                if let Some(path) = &mut self.path {
                    path.clip = true;
                }
            }
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" | b"n" => {
                if matches!(operator, b"s" | b"b" | b"b*") {
                    self.close_subpath(false);
                }
                if let Some(OpenPath {
                    first,
                    bounds,
                    clip,
                    joins,
                    ..
                }) = self.path.take()
                {
                    if clip {
                        self.state.clip = match self.state.clip {
                            Clip::Page => Clip::Inside(bounds),
                            Clip::Inside(old) => {
                                old.intersection(bounds).map_or(Clip::Nowhere, Clip::Inside)
                            }
                            Clip::Nowhere => Clip::Nowhere,
                        };
                    }
                    let [a, b, c, d, _, _] = self.state.ctm.0;
                    let mut half = self.state.line_width / 2.0;
                    if matches!(operator, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*") {
                        half *= self.state.stroke.reach(joins);
                    }
                    let (pad_x, pad_y) = (half * a.hypot(c), half * b.hypot(d));
                    let bounds = Bounds::new(
                        bounds.x0 - pad_x,
                        bounds.y0 - pad_y,
                        bounds.x1 + pad_x,
                        bounds.y1 + pad_y,
                    );
                    self.out.marks.insert(
                        index,
                        Mark::Path {
                            first,
                            bounds,
                            clip,
                        },
                    );
                }
            }
            b"sh" => {
                let clip = match self.state.clip {
                    Clip::Page => Some(Bounds::new(
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                        f64::INFINITY,
                        f64::INFINITY,
                    )),
                    Clip::Inside(clip) => Some(clip),
                    Clip::Nowhere => None,
                };
                if let Some(clip) = clip {
                    self.out.marks.insert(index, Mark::Shading { clip });
                }
            }
            b"Do" => {
                if let Some(Object::Name(name)) = operands.first() {
                    self.paint(index, name)?;
                }
            }
            b"BMC" => self.marked.push(None),
            b"BDC" => self.marked.push(Some(OpenMarked {
                item: index,
                first_glyph: self.out.glyphs.len(),
            })),
            b"EMC" => {
                if let Some(Some(open)) = self.marked.pop() {
                    let range = open.first_glyph..self.out.glyphs.len();
                    self.out.marks.insert(open.item, Mark::Marked(range));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn next_line(&mut self, x: f64, y: f64) {
        self.text.line = Matrix::translate(x, y).then(self.text.line);
        self.text.matrix = self.text.line;
    }

    fn extend_path(&mut self, index: usize, operands: &[Object], count: usize, segment: bool) {
        let values: Vec<f64> = operands
            .iter()
            .rev()
            .take(count)
            .rev()
            .filter_map(Object::as_number)
            .collect();
        for &[x, y] in values.as_chunks::<2>().0 {
            self.add_point(index, x, y);
        }
        if let Some(path) = &mut self.path {
            path.joins |= segment && path.drawn;
            path.drawn = segment;
        }
    }

    fn close_subpath(&mut self, joins: bool) {
        if let Some(path) = &mut self.path {
            path.joins |= joins || path.drawn;
            path.drawn = false;
        }
    }

    fn add_point(&mut self, index: usize, x: f64, y: f64) {
        let (x, y) = self.state.ctm.apply(x, y);
        let point = Bounds::new(x, y, x, y);
        self.path = Some(match self.path {
            Some(path) => OpenPath {
                bounds: path.bounds.union(point),
                ..path
            },
            None => OpenPath {
                first: index,
                bounds: point,
                clip: false,
                drawn: false,
                joins: false,
            },
        });
    }

    fn font(&mut self, name: &Name) -> Result<Rc<Font>> {
        let overlay = self.overlay;
        let fonts = overlay
            .dict(self.resources.get(b"Font"))?
            .unwrap_or_default();
        let value = fonts.get(name.as_bytes());
        if let Some(Object::Ref(r)) = value
            && let Some(font) = self.fonts.0.get(r)
        {
            return Ok(Rc::clone(font));
        }
        let font = match overlay.dict(value)? {
            Some(dict) => Rc::new(Font::load(overlay, &dict)?),
            None => Rc::new(Font::standard(StandardFont::Helvetica)),
        };
        if let Some(Object::Ref(r)) = value {
            self.fonts.0.insert(*r, Rc::clone(&font));
        }
        Ok(font)
    }

    fn show_operand(&mut self, index: usize, operands: &[Object], part: usize) {
        if let Some(Object::String(string)) = operands.get(part) {
            self.show(index, part, &string.bytes);
        }
    }

    fn show(&mut self, index: usize, part: usize, bytes: &[u8]) {
        let state = &self.state;
        let font = state
            .font
            .clone()
            .unwrap_or_else(|| Rc::new(Font::standard(StandardFont::Helvetica)));
        let size = state.size;
        for glyph in font.glyphs(bytes) {
            let state = &self.state;
            let render = Matrix([size * state.scale, 0.0, 0.0, size, 0.0, state.rise])
                .then(self.text.matrix)
                .then(state.ctm);
            let width = glyph.width / 1000.0;
            let shape = Bounds::new(0.0, font.descent / 1000.0, width, font.ascent / 1000.0);
            let spacing = state.char_spacing + if glyph.space { state.word_spacing } else { 0.0 };
            let tj_advance = if size == 0.0 {
                -glyph.width
            } else {
                -(glyph.width + spacing * 1000.0 / size)
            };
            let (x, y) = render.apply(0.0, 0.0);
            let (top_x, top_y) = render.apply(0.0, 1.0);
            self.out.glyphs.push(Glyph {
                item: index,
                part,
                bytes: glyph.bytes,
                text: glyph.text,
                bounds: render.bounds(shape),
                origin: (x, y),
                height: (top_x - x).hypot(top_y - y),
                tj_advance,
            });
            let advance = (width * size + spacing) * state.scale;
            self.text.matrix = Matrix::translate(advance, 0.0).then(self.text.matrix);
        }
    }

    fn paint(&mut self, index: usize, name: &Name) -> Result<()> {
        let overlay = self.overlay;
        let xobjects = overlay
            .dict(self.resources.get(b"XObject"))?
            .unwrap_or_default();
        let Some((r, stream)) = overlay.stream(xobjects.get(name.as_bytes()))? else {
            return Ok(());
        };
        let mark = if stream.dict.has_name(b"Subtype", b"Form") {
            let matrix = overlay
                .array(stream.dict.get(b"Matrix"))?
                .and_then(|values| Matrix::from_objects(&values))
                .unwrap_or(Matrix::IDENTITY);
            Mark::Form {
                name: name.clone(),
                r,
                ctm: matrix.then(self.state.ctm),
            }
        } else {
            Mark::Image(self.state.ctm.bounds(Bounds::new(0.0, 0.0, 1.0, 1.0)))
        };
        self.out.marks.insert(index, mark);
        Ok(())
    }
}

pub(crate) fn reading_order(glyphs: &[Glyph]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..glyphs.len()).collect();
    let line = |glyph: &Glyph| {
        let step = (glyph.height / 2.0).max(1.0);
        (-glyph.origin.1 / step).round()
    };
    order.sort_by(|&a, &b| {
        let (a, b) = (&glyphs[a], &glyphs[b]);
        line(a)
            .total_cmp(&line(b))
            .then(a.origin.0.total_cmp(&b.origin.0))
    });
    order
}
