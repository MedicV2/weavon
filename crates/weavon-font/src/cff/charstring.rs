//! Rewrites Type 2 and `CFF2` charstrings into self-contained Type 2
//! charstrings.
//!
//! The rewrite inlines all subroutine calls, so that the subset needs no
//! subroutines, and evaluates the arithmetic operators. In a `CFF2`
//! charstring it applies `blend` at the default instance and adds the
//! advance width and `endchar`, which Type 2 needs. A `seac` accented
//! glyph becomes the outlines of its base glyph and its accent. Hints stay,
//! except in a `seac` glyph.
//!
//! The format is in Adobe Technical Note 5177 and in the OpenType `CFF2`
//! chapter. Hostile charstrings stop at fixed limits: the subroutine depth,
//! the operand stack, the number of steps and the output size.

use crate::error::FontError;
use crate::face::tag;
use weavon_ast::slicing::SliceExt as _;

use super::parse::{FdSelect, Index, Kind};

/// The largest subroutine nesting depth (Type 2 limit).
const MAX_DEPTH: usize = 10;
/// The largest operand stack: 48 for Type 2, 513 for `CFF2`.
const MAX_STACK_CFF: usize = 48;
const MAX_STACK_CFF2: usize = 513;
/// The largest number of operands that one output operator takes.
const MAX_OUT_ARGS: usize = 48;
/// The largest number of bytes and operators that one glyph may read,
/// counted over all subroutine calls. A small subroutine graph can call
/// itself an exponential number of times, so this limit bounds the time.
const MAX_STEPS: usize = 1 << 18;
/// The largest charstring that the rewrite writes (Type 2 limit).
const MAX_OUTPUT: usize = 65_535;

/// The subroutines of one INDEX, with the bias of their numbers.
#[derive(Clone, Copy, Debug)]
pub(super) struct Subrs<'a> {
    index: Option<Index<'a>>,
    bias: i32,
}

impl<'a> Subrs<'a> {
    pub(super) fn new(index: Option<Index<'a>>) -> Self {
        let count = index.map_or(0, |i| i.len());
        let bias = if count < 1240 {
            107
        } else if count < 33900 {
            1131
        } else {
            32768
        };
        Self { index, bias }
    }

    fn get(&self, number: i32, kind: Kind) -> Result<&'a [u8], FontError> {
        let k = usize::try_from(i64::from(number) + i64::from(self.bias))
            .map_err(|_| kind.bad("a subroutine number is out of range"))?;
        self.index
            .ok_or(kind.bad("a charstring calls a subroutine that does not exist"))?
            .get(k, kind)
    }
}

/// The local subroutines and the `vsindex` of one Font DICT.
#[derive(Clone, Copy, Debug)]
pub(super) struct Local<'a> {
    /// The index of the Font DICT.
    pub(super) fd: usize,
    pub(super) subrs: Subrs<'a>,
    /// The `vsindex` of the Private DICT (`CFF2` only), which each
    /// charstring of the Font DICT starts with.
    pub(super) vsindex: usize,
}

/// The data that charstrings of one font refer to.
pub(super) struct Font<'a> {
    pub(super) kind: Kind,
    pub(super) table: &'a [u8],
    pub(super) char_strings: Index<'a>,
    pub(super) global: Subrs<'a>,
    /// The local data of each used Font DICT, sorted by the index of the
    /// Font DICT (one entry for a name-keyed font).
    pub(super) locals: Vec<Local<'a>>,
    /// The number of Font DICTs (1 for a name-keyed font).
    pub(super) fd_count: usize,
    pub(super) fd_select: FdSelect<'a>,
    /// The region count of each item variation data (`CFF2` only).
    pub(super) regions: Vec<u16>,
    /// The charset offset of a name-keyed font, for `seac`.
    pub(super) charset: Option<usize>,
    pub(super) num_glyphs: u16,
}

/// What the rewrite writes as the advance width of a glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Width {
    /// The width that the charstring gives.
    Keep,
    /// This width operand (the advance minus `nominalWidthX`), or no
    /// operand for `None` (the advance is `defaultWidthX`).
    Set(Option<i16>),
}

impl Font<'_> {
    /// Returns the rewritten charstring of glyph `gid`.
    pub(super) fn rewrite(&self, gid: u16, width: Width) -> Result<Vec<u8>, FontError> {
        let mut run = Run::new(self, gid, Mode::Glyph(width), (0, 0))?;
        let code = self.char_strings.get(usize::from(gid), self.kind)?;
        if run.exec(code, 0)? == Flow::Return {
            // A `CFF2` charstring ends without `endchar`. A Type 2
            // charstring needs it, but FreeType, CoreGraphics and MuPDF
            // draw a Type 2 glyph without it as if it had one.
            run.first_op(false)?;
            run.out.push(ENDCHAR);
        }
        if run.out.len() > MAX_OUTPUT {
            return Err(FontError::Overflow(tag::CFF));
        }
        Ok(run.out)
    }

    /// Returns the glyph ID of the standard encoding code `code`, for
    /// `seac`.
    fn seac_glyph(&self, code: i32) -> Result<u16, FontError> {
        let bad = || {
            self.kind
                .bad("seac names a glyph that the font does not have")
        };
        let sid = u8::try_from(code)
            .ok()
            .and_then(standard_encoding_sid)
            .ok_or_else(bad)?;
        let charset = self.charset.ok_or_else(bad)?;
        super::parse::glyph_for_sid(self.table, charset, self.num_glyphs, sid).ok_or_else(bad)
    }
}

/// Returns the string ID of standard encoding code `code` (CFF
/// specification, appendix B).
fn standard_encoding_sid(code: u8) -> Option<u16> {
    /// The codes from 161 that have a glyph, in the order of their string
    /// IDs 96 to 149.
    const HIGH: [u8; 54] = [
        161, 162, 163, 164, 165, 166, 167, 168, 169, 170, 171, 172, 173, 174, 175, 177, 178, 179,
        180, 182, 183, 184, 185, 186, 187, 188, 189, 191, 193, 194, 195, 196, 197, 198, 199, 200,
        202, 203, 205, 206, 207, 208, 225, 227, 232, 233, 234, 235, 241, 245, 248, 249, 250, 251,
    ];
    match code {
        32..=126 => Some(u16::from(code) - 31),
        _ => HIGH
            .iter()
            .position(|&c| c == code)
            .and_then(|k| u16::try_from(96 + k).ok()),
    }
}

const ENDCHAR: u8 = 14;
const RMOVETO: u8 = 21;
const RLINETO: u8 = 5;
const RRCURVETO: u8 = 8;
const VSTEMHM: u8 = 23;

/// How a run writes its glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// A whole glyph with its hints.
    Glyph(Width),
    /// The base or the accent of a `seac` glyph: no width, no hints and no
    /// `endchar`, moved by the offset (16.16 fixed).
    Component { dx: i64, dy: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Return,
    End,
}

/// A path segment, relative to the current point, in 16.16 fixed.
#[derive(Clone, Copy, Debug)]
enum Seg {
    Line([i32; 2]),
    Curve([i32; 6]),
}

/// The state of the rewrite of one glyph.
struct Run<'f, 'a> {
    font: &'f Font<'a>,
    local: Subrs<'a>,
    mode: Mode,
    out: Vec<u8>,
    /// The operand stack in 16.16 fixed.
    stack: Vec<i32>,
    max_stack: usize,
    transient: [i32; 32],
    stems: usize,
    mask_bytes: Option<usize>,
    /// The first stack-clearing operator, which can carry the width, is
    /// done.
    started: bool,
    /// The current point, in the coordinates of the output glyph.
    point: (i64, i64),
    /// A component has written its first moveto.
    moved: bool,
    /// The output has the width as an operand of the next operator.
    width_on_stack: bool,
    vsindex: usize,
    steps: usize,
    segs: Vec<Seg>,
}

impl<'f, 'a> Run<'f, 'a> {
    fn new(font: &'f Font<'a>, gid: u16, mode: Mode, point: (i64, i64)) -> Result<Self, FontError> {
        let fd = font.fd_select.fd(gid, font.fd_count, font.kind)?;
        let local = *font
            .locals
            .binary_search_by_key(&fd, |e| e.fd)
            .ok()
            .and_then(|k| font.locals.get(k))
            .ok_or(
                font.kind
                    .bad("FDSelect selects a Font DICT that does not exist"),
            )?;
        Ok(Self {
            font,
            local: local.subrs,
            mode,
            out: Vec::new(),
            stack: Vec::new(),
            max_stack: if font.kind.cff2 {
                MAX_STACK_CFF2
            } else {
                MAX_STACK_CFF
            },
            transient: [0; 32],
            stems: 0,
            mask_bytes: None,
            started: false,
            point,
            moved: false,
            width_on_stack: false,
            vsindex: local.vsindex,
            steps: 0,
            segs: Vec::new(),
        })
    }

    fn bad(&self, reason: &'static str) -> FontError {
        self.font.kind.bad(reason)
    }

    fn step(&mut self) -> Result<(), FontError> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(self.bad("a charstring takes too many steps"));
        }
        if self.out.len() > MAX_OUTPUT {
            return Err(FontError::Overflow(tag::CFF));
        }
        Ok(())
    }

    fn push(&mut self, v: i32) -> Result<(), FontError> {
        if self.stack.len() >= self.max_stack {
            return Err(self.bad("the charstring operand stack is too deep"));
        }
        self.stack.push(v);
        Ok(())
    }

    fn pop(&mut self) -> Result<i32, FontError> {
        self.stack
            .pop()
            .ok_or(self.bad("a charstring operator has too few operands"))
    }

    fn pop_int(&mut self) -> Result<i32, FontError> {
        Ok(self.pop()? >> 16)
    }

    /// Handles the width at the first stack-clearing operator. `extra`
    /// says that the stack has one operand more than the operator takes:
    /// in a Type 2 charstring, that operand is the width.
    fn first_op(&mut self, extra: bool) -> Result<(), FontError> {
        if self.started {
            return Ok(());
        }
        self.started = true;
        let found = if extra && !self.font.kind.cff2 && !self.stack.is_empty() {
            Some(self.stack.remove(0))
        } else {
            None
        };
        let width = match self.mode {
            Mode::Glyph(Width::Keep) => found,
            Mode::Glyph(Width::Set(w)) => w.map(|w| i32::from(w) << 16),
            Mode::Component { .. } => None,
        };
        if let Some(w) = width {
            put_num(&mut self.out, w);
            self.width_on_stack = true;
        }
        Ok(())
    }

    fn hints(&self) -> bool {
        matches!(self.mode, Mode::Glyph(_))
    }

    /// Returns the number of operands that the next output operator may
    /// take: one less when the width is already on the output stack.
    fn limit(&mut self) -> usize {
        let limit = MAX_OUT_ARGS - usize::from(self.width_on_stack);
        self.width_on_stack = false;
        limit
    }

    /// Runs `code` at subroutine depth `depth`.
    fn exec(&mut self, code: &[u8], depth: usize) -> Result<Flow, FontError> {
        let kind = self.font.kind;
        let mut pos = 0usize;
        while let Some(&b0) = code.get(pos) {
            self.step()?;
            pos += 1;
            let byte = |k: usize| at(code, pos + k, kind);
            match b0 {
                32..=246 => self.push((i32::from(b0) - 139) << 16)?,
                247..=250 => {
                    let v = (i32::from(b0) - 247) * 256 + i32::from(byte(0)?) + 108;
                    pos += 1;
                    self.push(v << 16)?;
                }
                251..=254 => {
                    let v = -(i32::from(b0) - 251) * 256 - i32::from(byte(0)?) - 108;
                    pos += 1;
                    self.push(v << 16)?;
                }
                28 => {
                    let v = i16::from_be_bytes([byte(0)?, byte(1)?]);
                    pos += 2;
                    self.push(i32::from(v) << 16)?;
                }
                255 => {
                    let v = i32::from_be_bytes([byte(0)?, byte(1)?, byte(2)?, byte(3)?]);
                    pos += 4;
                    self.push(v)?;
                }
                10 | 29 => {
                    let number = self.pop_int()?;
                    let subrs = if b0 == 10 {
                        self.local
                    } else {
                        self.font.global
                    };
                    let sub = subrs.get(number, kind)?;
                    if depth + 1 > MAX_DEPTH {
                        return Err(self.bad("charstring subroutines are nested too deeply"));
                    }
                    if self.exec(sub, depth + 1)? == Flow::End {
                        return Ok(Flow::End);
                    }
                }
                11 => return Ok(Flow::Return),
                ENDCHAR => {
                    let n = self.stack.len();
                    self.first_op(n == 1 || n == 5)?;
                    if self.stack.len() == 4 {
                        return self.seac();
                    }
                    if !self.stack.is_empty() {
                        return Err(self.bad("endchar has operands that are not valid"));
                    }
                    if self.hints() {
                        self.out.push(ENDCHAR);
                    }
                    return Ok(Flow::End);
                }
                15 if kind.cff2 => {
                    self.vsindex = usize::try_from(self.pop_int()?)
                        .map_err(|_| self.bad("vsindex has a negative operand"))?;
                }
                16 if kind.cff2 => self.blend()?,
                1 | 3 | 18 | 23 => {
                    let odd = self.stack.len() % 2 == 1;
                    self.first_op(odd)?;
                    self.stems += self.stack.len() / 2;
                    let args = std::mem::take(&mut self.stack);
                    if self.hints() {
                        self.emit_stems(b0, &args);
                    }
                }
                19 | 20 => {
                    if !self.stack.is_empty() {
                        let odd = self.stack.len() % 2 == 1;
                        self.first_op(odd)?;
                        self.stems += self.stack.len() / 2;
                        let args = std::mem::take(&mut self.stack);
                        if self.hints() {
                            self.emit_stems(VSTEMHM, &args);
                        }
                    } else {
                        self.first_op(false)?;
                    }
                    let len = *self.mask_bytes.get_or_insert(self.stems.div_ceil(8));
                    let mask = code.get(pos..pos + len).ok_or(kind.truncated())?;
                    pos += len;
                    if self.hints() {
                        self.out.push(b0);
                        self.out.extend_from_slice(mask);
                    }
                }
                RMOVETO | 22 | 4 => {
                    let takes = if b0 == RMOVETO { 2 } else { 1 };
                    let extra = self.stack.len() > takes;
                    self.first_op(extra)?;
                    let args = std::mem::take(&mut self.stack);
                    let (dx, dy) = match (b0, args.as_slice()) {
                        (RMOVETO, &[dx, dy]) => (dx, dy),
                        (22, &[dx]) => (dx, 0),
                        (4, &[dy]) => (0, dy),
                        _ => {
                            return Err(
                                self.bad("a moveto operator has a wrong number of operands")
                            );
                        }
                    };
                    self.moveto(b0, &args, dx, dy);
                }
                5 | 6 | 7 | 8 | 24 | 25 | 26 | 27 | 30 | 31 => {
                    self.first_op(false)?;
                    let args = std::mem::take(&mut self.stack);
                    self.path(&[b0], &args)?;
                }
                12 => {
                    let b1 = byte(0)?;
                    pos += 1;
                    self.escape(b1)?;
                }
                _ => return Err(self.bad("a charstring has an unknown operator")),
            }
        }
        Ok(Flow::Return)
    }

    /// Applies `blend` at the default instance: of `n * (k + 1)` values
    /// and the count `n`, the first `n` values stay.
    fn blend(&mut self) -> Result<(), FontError> {
        let k = usize::from(
            *self
                .font
                .regions
                .get(self.vsindex)
                .ok_or(self.bad("vsindex selects no variation data"))?,
        );
        let n =
            usize::try_from(self.pop_int()?).map_err(|_| self.bad("blend has a negative count"))?;
        let total = n
            .checked_mul(k + 1)
            .filter(|&t| t <= self.stack.len())
            .ok_or(self.bad("blend has too few operands"))?;
        let first = self.stack.len() - total;
        self.stack.truncate(first + n);
        Ok(())
    }

    /// Runs a two-byte operator `12 b1`.
    fn escape(&mut self, b1: u8) -> Result<(), FontError> {
        match b1 {
            // dotsection: obsolete, no effect.
            0 => self.stack.clear(),
            34..=37 => {
                self.first_op(false)?;
                let args = std::mem::take(&mut self.stack);
                self.path(&[12, b1], &args)?;
            }
            3 | 4 | 10 | 11 | 12 | 15 | 24 => {
                let b = self.pop()?;
                let a = self.pop()?;
                let v = match b1 {
                    3 => i32::from(a != 0 && b != 0) << 16,
                    4 => i32::from(a != 0 || b != 0) << 16,
                    10 => a.wrapping_add(b),
                    11 => a.wrapping_sub(b),
                    12 => {
                        if b == 0 {
                            return Err(self.bad("a charstring divides by zero"));
                        }
                        ((i64::from(a) << 16) / i64::from(b)) as i32
                    }
                    15 => i32::from(a == b) << 16,
                    _ => ((i64::from(a) * i64::from(b)) >> 16) as i32,
                };
                self.push(v)?;
            }
            5 | 9 | 14 | 26 | 27 => {
                let a = self.pop()?;
                match b1 {
                    5 => self.push(i32::from(a == 0) << 16)?,
                    9 => self.push(a.wrapping_abs())?,
                    14 => self.push(a.wrapping_neg())?,
                    26 => {
                        if a < 0 {
                            return Err(
                                self.bad("a charstring takes the root of a negative number")
                            );
                        }
                        let root = (f64::from(a) / 65536.0).sqrt();
                        self.push((root * 65536.0).round() as i32)?;
                    }
                    _ => {
                        self.push(a)?;
                        self.push(a)?;
                    }
                }
            }
            18 => {
                self.pop()?;
            }
            20 => {
                let i = self.pop_int()?;
                let v = self.pop()?;
                let err = self.bad("put uses an index outside the transient array");
                let slot = usize::try_from(i)
                    .ok()
                    .and_then(|i| self.transient.get_mut(i))
                    .ok_or(err)?;
                *slot = v;
            }
            21 => {
                let i = self.pop_int()?;
                let v = usize::try_from(i)
                    .ok()
                    .and_then(|i| self.transient.get(i).copied())
                    .ok_or(self.bad("get uses an index outside the transient array"))?;
                self.push(v)?;
            }
            22 => {
                let v2 = self.pop()?;
                let v1 = self.pop()?;
                let s2 = self.pop()?;
                let s1 = self.pop()?;
                self.push(if v1 <= v2 { s1 } else { s2 })?;
            }
            28 => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(b)?;
                self.push(a)?;
            }
            29 => {
                let i = self.pop_int()?;
                let len = self.stack.len();
                let k = if i < 0 { 0 } else { i as usize };
                let v = len
                    .checked_sub(k + 1)
                    .and_then(|p| self.stack.get(p).copied())
                    .ok_or(self.bad("index reads below the operand stack"))?;
                self.push(v)?;
            }
            30 => {
                let j = self.pop_int()?;
                let n = usize::try_from(self.pop_int()?)
                    .map_err(|_| self.bad("roll has a negative count"))?;
                let len = self.stack.len();
                let start = len
                    .checked_sub(n)
                    .ok_or(self.bad("roll reads below the operand stack"))?;
                if n > 0 {
                    let shift = j.rem_euclid(n as i32) as usize;
                    self.stack[start..].rotate_right(shift);
                }
            }
            _ => return Err(self.bad("a charstring has an unknown operator")),
        }
        Ok(())
    }

    /// Writes a moveto, and moves the current point.
    fn moveto(&mut self, op: u8, args: &[i32], dx: i32, dy: i32) {
        self.width_on_stack = false;
        match self.mode {
            Mode::Component { dx: ox, dy: oy } if !self.moved => {
                // The first moveto of a component goes from the current
                // point of the output glyph to the component offset.
                let target = (ox + i64::from(dx), oy + i64::from(dy));
                let rel = (target.0 - self.point.0, target.1 - self.point.1);
                put_num(&mut self.out, clamp(rel.0));
                put_num(&mut self.out, clamp(rel.1));
                self.out.push(RMOVETO);
                self.point = target;
            }
            _ => {
                for &v in args {
                    put_num(&mut self.out, v);
                }
                self.out.push(op);
                self.point.0 += i64::from(dx);
                self.point.1 += i64::from(dy);
            }
        }
        self.moved = true;
    }

    /// Writes a path operator, and moves the current point. An operator
    /// with more operands than Type 2 allows becomes `rlineto` and
    /// `rrcurveto` operators.
    fn path(&mut self, op: &[u8], args: &[i32]) -> Result<(), FontError> {
        if !self.moved && matches!(self.mode, Mode::Component { .. }) {
            return Err(self.bad("a seac component draws before its first moveto"));
        }
        let mut segs = std::mem::take(&mut self.segs);
        segs.clear();
        expand(op, args, &mut segs)
            .ok_or(self.bad("a path operator has a wrong number of operands"))?;
        for seg in &segs {
            let (dx, dy) = match *seg {
                Seg::Line([dx, dy]) => (i64::from(dx), i64::from(dy)),
                Seg::Curve(c) => (
                    i64::from(c[0]) + i64::from(c[2]) + i64::from(c[4]),
                    i64::from(c[1]) + i64::from(c[3]) + i64::from(c[5]),
                ),
            };
            self.point.0 += dx;
            self.point.1 += dy;
        }
        let limit = self.limit();
        if args.len() <= limit {
            for &v in args {
                put_num(&mut self.out, v);
            }
            self.out.extend_from_slice(op);
        } else {
            self.emit_segs(&segs, limit);
        }
        self.segs = segs;
        Ok(())
    }

    /// Writes segments as `rlineto` and `rrcurveto` operators.
    fn emit_segs(&mut self, segs: &[Seg], first_limit: usize) {
        let mut limit = first_limit;
        let mut k = 0;
        while k < segs.len() {
            let line = matches!(segs[k], Seg::Line(_));
            let per = if line { 2 } else { 6 };
            let mut n = 0;
            while k < segs.len()
                && matches!(segs[k], Seg::Line(_)) == line
                && (n + 1) * per <= limit
            {
                match segs[k] {
                    Seg::Line(v) => v.iter().for_each(|&x| put_num(&mut self.out, x)),
                    Seg::Curve(v) => v.iter().for_each(|&x| put_num(&mut self.out, x)),
                }
                n += 1;
                k += 1;
            }
            self.out.push(if line { RLINETO } else { RRCURVETO });
            limit = MAX_OUT_ARGS;
        }
    }

    /// Writes a stem operator. More stems than one operator can take go
    /// into several operators of the same kind; the first value of each
    /// operator is an absolute edge, as each operator starts at 0.
    fn emit_stems(&mut self, op: u8, args: &[i32]) {
        let mut limit = self.limit() & !1;
        let mut edge = 0i32;
        let mut rest = args;
        let mut first = true;
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(rest.len().min(limit));
            for (j, &v) in chunk.iter().enumerate() {
                put_num(
                    &mut self.out,
                    if !first && j == 0 {
                        edge.wrapping_add(v)
                    } else {
                        v
                    },
                );
            }
            edge = chunk.iter().fold(edge, |e, &v| e.wrapping_add(v));
            self.out.push(op);
            rest = tail;
            first = false;
            limit = MAX_OUT_ARGS;
        }
    }

    /// Writes the base and the accent of a `seac` glyph
    /// (`adx ady bchar achar endchar`) as one outline.
    fn seac(&mut self) -> Result<Flow, FontError> {
        if !self.hints() {
            return Err(self.bad("a seac component is itself a seac glyph"));
        }
        let achar = self.pop_int()?;
        let bchar = self.pop_int()?;
        let ady = i64::from(self.pop()?);
        let adx = i64::from(self.pop()?);
        let base = self.font.seac_glyph(bchar)?;
        let accent = self.font.seac_glyph(achar)?;
        let mut point = self.point;
        for (gid, dx, dy) in [(base, 0, 0), (accent, adx, ady)] {
            let mut part = Run::new(self.font, gid, Mode::Component { dx, dy }, point)?;
            part.steps = self.steps;
            let code = self
                .font
                .char_strings
                .get(usize::from(gid), self.font.kind)?;
            part.exec(code, 0)?;
            self.steps = part.steps;
            self.out.extend_from_slice(&part.out);
            point = part.point;
        }
        self.point = point;
        self.out.push(ENDCHAR);
        Ok(Flow::End)
    }
}

/// Reads byte `p` of a charstring.
fn at(code: &[u8], p: usize, kind: Kind) -> Result<u8, FontError> {
    code.get(p).copied().ok_or(kind.truncated())
}

/// Clamps a 16.16 fixed value to the `i32` range.
fn clamp(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Appends the Type 2 encoding of a 16.16 fixed number.
fn put_num(out: &mut Vec<u8>, v: i32) {
    if v & 0xFFFF != 0 {
        out.push(255);
        out.extend_from_slice(&v.to_be_bytes());
        return;
    }
    let i = v >> 16;
    match i {
        -107..=107 => out.push((i + 139) as u8),
        108..=1131 => {
            let w = i - 108;
            out.extend_from_slice(&[(w / 256 + 247) as u8, (w % 256) as u8]);
        }
        -1131..=-108 => {
            let w = -i - 108;
            out.extend_from_slice(&[(w / 256 + 251) as u8, (w % 256) as u8]);
        }
        _ => {
            out.push(28);
            out.extend_from_slice(&(i as i16).to_be_bytes());
        }
    }
}

/// Expands a path operator into segments. Returns `None` when the
/// operand count does not fit the operator.
fn expand(op: &[u8], a: &[i32], out: &mut Vec<Seg>) -> Option<()> {
    let n = a.len();
    let lines = |a: &[i32], out: &mut Vec<Seg>| {
        out.extend(a.as_chunks::<2>().0.iter().map(|&c| Seg::Line(c)));
    };
    let curves = |a: &[i32], out: &mut Vec<Seg>| {
        out.extend(a.as_chunks::<6>().0.iter().map(|&c| Seg::Curve(c)));
    };
    match op {
        [5] => {
            (n >= 2 && n.is_multiple_of(2)).then_some(())?;
            lines(a, out);
        }
        [6] | [7] => {
            (n >= 1).then_some(())?;
            let mut horizontal = op == [6];
            for &v in a {
                out.push(Seg::Line(if horizontal { [v, 0] } else { [0, v] }));
                horizontal = !horizontal;
            }
        }
        [8] => {
            (n >= 6 && n.is_multiple_of(6)).then_some(())?;
            curves(a, out);
        }
        [24] => {
            (n >= 8 && (n - 2).is_multiple_of(6)).then_some(())?;
            curves(&a[..n - 2], out);
            lines(a.at(n - 2..), out);
        }
        [25] => {
            (n >= 8 && (n - 6).is_multiple_of(2)).then_some(())?;
            lines(&a[..n - 6], out);
            curves(a.at(n - 6..), out);
        }
        [26] | [27] => {
            let extra = n % 4;
            (n >= 4 && extra <= 1).then_some(())?;
            let mut first = if extra == 1 { a[0] } else { 0 };
            for c in a.at(extra..).as_chunks::<4>().0 {
                out.push(Seg::Curve(if op == [26] {
                    [first, c[0], c[1], c[2], 0, c[3]]
                } else {
                    [c[0], first, c[1], c[2], c[3], 0]
                }));
                first = 0;
            }
        }
        [30] | [31] => {
            let extra = n % 4;
            (n >= 4 && extra <= 1).then_some(())?;
            let groups = a[..n - extra].as_chunks::<4>().0;
            let mut horizontal = op == [31];
            for (k, c) in groups.iter().enumerate() {
                let last = if k + 1 == groups.len() && extra == 1 {
                    a[n - 1]
                } else {
                    0
                };
                out.push(Seg::Curve(if horizontal {
                    [c[0], 0, c[1], c[2], last, c[3]]
                } else {
                    [0, c[0], c[1], c[2], c[3], last]
                }));
                horizontal = !horizontal;
            }
        }
        [12, 34] => {
            (n == 7).then_some(())?;
            out.push(Seg::Curve([a[0], 0, a[1], a[2], a[3], 0]));
            out.push(Seg::Curve([a[4], 0, a[5], a[2].wrapping_neg(), a[6], 0]));
        }
        [12, 35] => {
            (n == 13).then_some(())?;
            curves(&a[..12], out);
        }
        [12, 36] => {
            (n == 9).then_some(())?;
            let dy = a[1].wrapping_add(a[3]).wrapping_add(a[7]);
            out.push(Seg::Curve([a[0], a[1], a[2], a[3], a[4], 0]));
            out.push(Seg::Curve([a[5], 0, a[6], a[7], a[8], dy.wrapping_neg()]));
        }
        [12, 37] => {
            (n == 11).then_some(())?;
            let dx: i64 = a[..10].iter().step_by(2).map(|&v| i64::from(v)).sum();
            let dy: i64 = a[1..10].iter().step_by(2).map(|&v| i64::from(v)).sum();
            let (lx, ly) = if dx.abs() > dy.abs() {
                (a[10], clamp(-dy))
            } else {
                (clamp(-dx), a[10])
            };
            curves(&a[..6], out);
            out.push(Seg::Curve([a[6], a[7], a[8], a[9], lx, ly]));
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_encoding_gives_the_cff_string_ids() {
        assert_eq!(standard_encoding_sid(b'A'), Some(34));
        assert_eq!(standard_encoding_sid(b' '), Some(1));
        assert_eq!(standard_encoding_sid(161), Some(96));
        assert_eq!(standard_encoding_sid(200), Some(131));
        assert_eq!(standard_encoding_sid(251), Some(149));
        assert_eq!(standard_encoding_sid(176), None);
    }

    #[test]
    fn numbers_round_trip() {
        for v in [0, 107, -107, 108, 1131, -1131, 1132, -32768, 32767] {
            let mut out = Vec::new();
            put_num(&mut out, v << 16);
            assert!(out.len() <= 3, "{v}");
        }
        let mut out = Vec::new();
        put_num(&mut out, 0x0001_8000);
        assert_eq!(out, [255, 0, 1, 0x80, 0]);
    }

    #[test]
    fn hvcurveto_puts_the_last_operand_on_the_last_curve() {
        let mut segs = Vec::new();
        expand(&[31], &[1, 2, 3, 4, 5, 6, 7, 8, 9], &mut segs);
        assert!(matches!(segs[0], Seg::Curve([1, 0, 2, 3, 0, 4])));
        assert!(matches!(segs[1], Seg::Curve([0, 5, 6, 7, 8, 9])));
    }
}
