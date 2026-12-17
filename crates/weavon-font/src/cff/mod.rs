//! The CFF subsetter: a subset of a `CFF ` or `CFF2` font as a CID-keyed
//! `CFF ` table without subroutines.
//!
//! All three kinds of CFF outlines give the same output form:
//!
//! - A name-keyed `CFF ` font becomes CID-keyed. Its Private DICT becomes
//!   the Private DICT of its only Font DICT.
//! - A CID-keyed `CFF ` font keeps the Font DICTs that the kept glyphs use.
//! - A `CFF2` font becomes a `CFF ` font at its default instance. Text
//!   layout uses the default advance widths of a variable font, so the
//!   outlines and the widths agree. PDF readers do not read `CFF2` font
//!   programs, so this form is also the one that a PDF needs.
//!
//! The glyph IDs of the output are the positions of the kept glyphs, and
//! the CID of each glyph is its glyph ID (`Adobe-Identity-0`).

mod charstring;
mod parse;
#[cfg(test)]
mod tests;
mod write;

use weavon_ast::SortCold as _;

use crate::error::FontError;
use crate::face::{Face, GlyphId, tag};
use crate::reader::{u8_at, u16_at};

use charstring::{Font, Local, Subrs, Width};
use parse::{Entry, FdSelect, Index, Kind, Operand, op};

/// The Private DICT operators that a Type 2 font keeps. `Subrs` does not
/// stay, as the output has no subroutines.
const PRIVATE_KEEP: [parse::Op; 16] = [
    6, 7, 8, 9, 10, 11, 0x0C09, 0x0C0A, 0x0C0B, 0x0C0C, 0x0C0D, 0x0C0E, 0x0C11, 0x0C12, 20, 21,
];
const DEFAULT_WIDTH_X: parse::Op = 20;
const NOMINAL_WIDTH_X: parse::Op = 21;

/// The parts of a `CFF ` or `CFF2` table that all glyphs share.
struct Source<'a> {
    kind: Kind,
    table: &'a [u8],
    /// The font name (`CFF ` only).
    name: Option<&'a [u8]>,
    top: Vec<Entry<'a>>,
    global: Subrs<'a>,
    char_strings: Index<'a>,
    regions: Vec<u16>,
    fd_array: Option<Index<'a>>,
    fd_select: FdSelect<'a>,
    fd_count: usize,
    num_glyphs: u16,
}

/// A Font DICT of the source and its Private DICT.
struct FontDict<'a> {
    dict: Vec<Entry<'a>>,
    private: Vec<Entry<'a>>,
    local: Local<'a>,
}

impl<'a> Source<'a> {
    fn parse(face: &Face<'a>) -> Result<Self, FontError> {
        let (table, kind) = match (face.idx.cff, face.idx.cff2) {
            (Some(span), _) => (
                face.table(span),
                Kind {
                    tag: tag::CFF,
                    cff2: false,
                },
            ),
            (None, Some(span)) => (
                face.table(span),
                Kind {
                    tag: tag::CFF2,
                    cff2: true,
                },
            ),
            (None, None) => return Err(FontError::UnsupportedOutline),
        };
        let header = usize::from(u8_at(table, 2).ok_or(kind.truncated())?);
        let major = u8_at(table, 0).ok_or(kind.truncated())?;
        if major != if kind.cff2 { 2 } else { 1 } {
            return Err(kind.bad("the table has an unknown major version"));
        }

        // The header, the Name INDEX (`CFF ` only), the Top DICT and the
        // Global Subr INDEX.
        let (name, top, global_at) = if kind.cff2 {
            let len = usize::from(u16_at(table, 3).ok_or(kind.truncated())?);
            let top = table.get(header..header + len).ok_or(kind.truncated())?;
            (None, top, header + len)
        } else {
            let names = Index::parse(table, header, kind)?;
            let tops = Index::parse(table, names.end, kind)?;
            let strings = Index::parse(table, tops.end, kind)?;
            (Some(names.get(0, kind)?), tops.get(0, kind)?, strings.end)
        };
        let global = Subrs::new(non_empty(Index::parse(table, global_at, kind)?));
        let top = parse::dict(top, kind, &[])?;
        if parse::find_usize(&top, op::CHARSTRING_TYPE).is_some_and(|t| t != 2) {
            return Err(kind.bad("the charstrings are not Type 2"));
        }
        let char_strings_at = parse::find_usize(&top, op::CHAR_STRINGS)
            .ok_or(kind.bad("the Top DICT has no CharStrings"))?;
        let char_strings = Index::parse(table, char_strings_at, kind)?;
        let regions = match parse::find_usize(&top, op::VSTORE) {
            Some(at) if kind.cff2 => parse::region_counts(table, at, kind)?,
            _ => Vec::new(),
        };

        // The Font DICTs: from the FDArray of a CID-keyed or `CFF2` font,
        // or one from the Top DICT of a name-keyed font.
        let fd_array = parse::find_usize(&top, op::FD_ARRAY)
            .map(|at| Index::parse(table, at, kind))
            .transpose()?;
        let num_glyphs = u16::try_from(char_strings.len()).unwrap_or(u16::MAX);
        let (fd_select, fd_count) = match fd_array {
            Some(fds) => {
                let select = match parse::find_usize(&top, op::FD_SELECT) {
                    Some(at) => FdSelect::parse(table, at, num_glyphs, kind)?,
                    None if fds.len() == 1 => FdSelect::Single,
                    None => {
                        return Err(kind.bad("the font has several Font DICTs and no FDSelect"));
                    }
                };
                (select, fds.len())
            }
            None if kind.cff2 => return Err(kind.bad("the Top DICT has no FDArray")),
            None => (FdSelect::Single, 1),
        };
        Ok(Self {
            kind,
            table,
            name,
            top,
            global,
            char_strings,
            regions,
            fd_array,
            fd_select,
            fd_count,
            num_glyphs,
        })
    }

    /// Reads Font DICT `fd` and its Private DICT.
    fn font_dict(&self, fd: usize) -> Result<FontDict<'a>, FontError> {
        let kind = self.kind;
        let dict = match self.fd_array {
            Some(fds) => parse::dict(fds.get(fd, kind)?, kind, &self.regions)?,
            None => self.top.clone(),
        };
        let (size, at) = parse::private_range(&dict, kind)?;
        let bytes = self
            .table
            .get(at..at.checked_add(size).ok_or(kind.truncated())?)
            .ok_or(kind.truncated())?;
        let private = parse::dict(bytes, kind, &self.regions)?;
        let subrs = parse::find_usize(&private, op::SUBRS)
            .map(|rel| {
                let pos = at.checked_add(rel).ok_or(kind.truncated())?;
                Index::parse(self.table, pos, kind)
            })
            .transpose()?;
        // A `CFF2` charstring starts with the `vsindex` of its Private
        // DICT.
        let vsindex = parse::find_usize(&private, op::VSINDEX).unwrap_or(0);
        Ok(FontDict {
            dict,
            private,
            local: Local {
                fd,
                subrs: Subrs::new(subrs.and_then(non_empty)),
                vsindex,
            },
        })
    }

    fn font(&self, locals: Vec<Local<'a>>) -> Font<'a> {
        Font {
            kind: self.kind,
            table: self.table,
            char_strings: self.char_strings,
            global: self.global,
            locals,
            fd_count: self.fd_count,
            fd_select: self.fd_select,
            regions: self.regions.clone(),
            charset: if self.fd_array.is_none() {
                Some(parse::find_usize(&self.top, op::CHARSET).unwrap_or(0))
            } else {
                None
            },
            num_glyphs: self.num_glyphs,
        }
    }
}

/// Returns the `CFF ` table of a subset of `face` with the glyphs `keep`,
/// in that order. `keep` starts with glyph 0.
pub(crate) fn subset(face: &Face<'_>, keep: &[u16]) -> Result<Vec<u8>, FontError> {
    let source = Source::parse(face)?;
    let kind = source.kind;
    if let Some(&g) = keep
        .iter()
        .find(|&&g| usize::from(g) >= source.char_strings.len())
    {
        return Err(FontError::GlyphOutOfRange(g));
    }
    let mut fd_of = Vec::with_capacity(keep.len());
    for &g in keep {
        fd_of.push(source.fd_select.fd(g, source.fd_count, kind)?);
    }
    let mut used: Vec<usize> = fd_of.clone();
    used.sort_cold();
    used.dedup();
    if used.len() > 256 {
        return Err(FontError::Overflow(tag::CFF));
    }
    let mut dicts = Vec::with_capacity(used.len());
    for &fd in &used {
        dicts.push(source.font_dict(fd)?);
    }
    let advances: Vec<u16> = keep.iter().map(|&g| face.advance(GlyphId(g))).collect();
    let fd_index = |fd: &usize| used.binary_search(fd).unwrap_or(0);

    // The widths. Each charstring states the `hmtx` advance, which is also
    // the width that a PDF gives in `/W`. A PDF/A file needs the two to
    // agree, and some fonts have charstring widths that differ from
    // `hmtx`.
    let mut bases = Vec::with_capacity(dicts.len());
    for (k, fd) in dicts.iter().enumerate() {
        let in_fd = advances
            .iter()
            .zip(&fd_of)
            .filter(|&(_, f)| fd_index(f) == k)
            .map(|(&a, _)| a);
        bases.push(width_bases(&fd.private, in_fd)?);
    }

    // The matrices. A font program in an OpenType font without a
    // `FontMatrix` has the matrix [1/unitsPerEm 0 0 1/unitsPerEm 0 0]
    // (the `CFF2` chapter states it, and readers do the same for `CFF `). A
    // bare `CFF ` table without one has [0.001 0 0 0.001 0 0], so the
    // output states the matrix when `unitsPerEm` is not 1000.
    let upem = face.units_per_em();
    let top_matrix = parse::find(&source.top, op::FONT_MATRIX);
    let implied = (top_matrix.is_none() && upem != 1000).then(|| {
        let scale = 1.0 / f64::from(upem);
        matrix_entry([scale, 0.0, 0.0, scale, 0.0, 0.0])
    });
    let top_out_matrix = top_matrix
        .map(|m| encode_entry(m, op::FONT_MATRIX))
        .or(implied.clone());

    let mut fds = Vec::with_capacity(dicts.len());
    for (fd, base) in dicts.iter().zip(&bases) {
        // The Top DICT matrix and a Font DICT matrix multiply. When the
        // output Top DICT has a matrix, each Font DICT states its own, so
        // that each reader gets the same product.
        let own = source
            .fd_array
            .and(parse::find(&fd.dict, op::FONT_MATRIX))
            .map(|m| match &implied {
                // The source Top DICT has no matrix, so the Font DICT
                // matrix alone applied. The output Top DICT has
                // 1/unitsPerEm, so the Font DICT gets unitsPerEm times its
                // matrix.
                Some(_) => scaled_matrix(m, f64::from(upem)),
                None => encode_entry(m, op::FONT_MATRIX),
            });
        let matrix = own.or_else(|| {
            top_out_matrix
                .is_some()
                .then(|| matrix_entry([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]))
        });
        fds.push(write::FontDict {
            matrix,
            private: encode_private(&fd.private, base.filter(|b| b.changed).map(|b| b.nominal)),
        });
    }

    let font = source.font(dicts.into_iter().map(|d| d.local).collect());
    let mut char_strings = Vec::with_capacity(keep.len());
    for ((&g, fd), &advance) in keep.iter().zip(&fd_of).zip(&advances) {
        let width = match bases.get(fd_index(fd)).copied().flatten() {
            Some(b) => {
                let advance = i32::from(advance);
                let operand = (advance != b.default)
                    .then(|| width_operand(advance, b.nominal))
                    .transpose()?;
                Width::Set(operand)
            }
            None => Width::Keep,
        };
        char_strings.push(font.rewrite(g, width)?);
    }

    let mut top_out = top_out_matrix.unwrap_or_default();
    if let Some(b) = parse::find(&source.top, op::FONT_BBOX) {
        top_out.extend_from_slice(&encode_entry(b, op::FONT_BBOX));
    }
    let fallback_name = face.postscript_name();
    let name = source
        .name
        .or(fallback_name.as_deref().map(str::as_bytes))
        .unwrap_or(b"Font");
    write::Table {
        name,
        top: top_out,
        fds,
        fd_of: fd_of.iter().map(|fd| fd_index(fd) as u8).collect(),
        char_strings,
    }
    .write()
}

/// The width values of a Font DICT of the output, when both are integers.
#[derive(Clone, Copy)]
struct Bases {
    default: i32,
    nominal: i32,
    /// The output `nominalWidthX` differs from the source value.
    changed: bool,
}

/// Returns the width values of a Private DICT for the advances of the
/// kept glyphs of its Font DICT. The result is `None` when one of the two
/// values is a real number: the charstrings then keep their own widths.
///
/// A charstring width is a 16-bit operand: the advance minus
/// `nominalWidthX`. When an advance is too far from the source value, the
/// output uses the middle of the advances. The advances are 16-bit, so
/// each one is then at most 32,768 below and 32,767 above the middle.
fn width_bases(
    private: &[Entry<'_>],
    advances: impl Iterator<Item = u16> + Clone,
) -> Result<Option<Bases>, FontError> {
    let int_of = |o: parse::Op| match parse::find(private, o) {
        None => Some(0),
        Some(v) => v.last().and_then(|v| v.int()),
    };
    let (Some(default), Some(nominal)) = (int_of(DEFAULT_WIDTH_X), int_of(NOMINAL_WIDTH_X)) else {
        return Ok(None);
    };
    let widths = advances.map(i32::from).filter(|&a| a != default);
    let fits = |n: i32| widths.clone().all(|a| width_operand(a, n).is_ok());
    if fits(nominal) {
        return Ok(Some(Bases {
            default,
            nominal,
            changed: false,
        }));
    }
    let (lo, hi) = widths
        .clone()
        .fold((i32::MAX, i32::MIN), |(lo, hi), a| (lo.min(a), hi.max(a)));
    let middle = lo + (hi - lo + 1) / 2;
    if !fits(middle) {
        return Err(FontError::Overflow(tag::CFF));
    }
    Ok(Some(Bases {
        default,
        nominal: middle,
        changed: true,
    }))
}

/// Returns the charstring width operand of `advance`.
fn width_operand(advance: i32, nominal: i32) -> Result<i16, FontError> {
    i16::try_from(i64::from(advance) - i64::from(nominal))
        .map_err(|_| FontError::Overflow(tag::CFF))
}

fn non_empty(index: Index<'_>) -> Option<Index<'_>> {
    (index.len() > 0).then_some(index)
}

/// Encodes one DICT entry.
fn encode_entry(operands: &[Operand<'_>], operator: parse::Op) -> Vec<u8> {
    let mut out = Vec::new();
    for o in operands {
        o.encode(&mut out);
    }
    parse::encode_op(&mut out, operator);
    out
}

/// Encodes a `FontMatrix` entry with the values `m`.
fn matrix_entry(m: [f64; 6]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in m {
        encode_number(&mut out, v);
    }
    parse::encode_op(&mut out, op::FONT_MATRIX);
    out
}

/// Encodes a `FontMatrix` entry with the values of `m` times `factor`.
fn scaled_matrix(m: &[Operand<'_>], factor: f64) -> Vec<u8> {
    let mut out = Vec::new();
    for o in m {
        encode_number(&mut out, o.value() * factor);
    }
    parse::encode_op(&mut out, op::FONT_MATRIX);
    out
}

/// Encodes a number as a DICT integer when it is one, else as a real.
fn encode_number(out: &mut Vec<u8>, v: f64) {
    if v.fract() == 0.0 && v.abs() <= 32767.0 {
        parse::encode_dict_int(out, v as i32);
    } else {
        parse::encode_real(out, v);
    }
}

/// Encodes the Private DICT entries that a Type 2 font without
/// subroutines keeps, with `nominal` as the `nominalWidthX` when it is
/// set.
fn encode_private(entries: &[Entry<'_>], nominal: Option<i32>) -> Vec<u8> {
    let mut out: Vec<u8> = entries
        .iter()
        .filter(|e| PRIVATE_KEEP.contains(&e.op))
        .filter(|e| nominal.is_none() || e.op != NOMINAL_WIDTH_X)
        .flat_map(|e| encode_entry(&e.operands, e.op))
        .collect();
    if let Some(n) = nominal {
        out.extend(encode_entry(&[Operand::Int(n)], NOMINAL_WIDTH_X));
    }
    out
}
