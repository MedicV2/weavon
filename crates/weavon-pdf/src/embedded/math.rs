//! TeX math for the embedded engine.
//!
//! `weavon_math::layout_tex` lays out each formula with the glyph metrics of
//! the embedded fonts. The display list draws as glyphs of the embedded CID
//! fonts, filled rectangles (`re f`) and vector paths. A formula that does
//! not lay out falls back to a plain text form: symbol commands become
//! characters, `\frac{a}{b}` becomes `a/b`, and style commands keep only
//! their argument.

use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;

use weavon_font::Direction;
use weavon_math::layout::{
    DisplayList, GlyphMetrics, MathFont, MathItem, MathMetrics, MathPathSeg,
};

use super::font::{Font, Fonts, Rgb};
use super::pdf::{push_parts, push_pdf_op, push_pdf_op_sp, text_string};

/// Lays out TeX math for the embedded PDF engine, normalizing `\mathbf` so
/// bold identifiers render in upright bold roman (`Font::BOLD`) rather than
/// bold-italic while preserving `\mathbfit`, `\boldsymbol`, and `\bm`.
pub(super) fn layout_tex(
    tex: &str,
    display: bool,
    max_depth: usize,
    fonts: &Fonts,
) -> Result<DisplayList, weavon_math::MathError> {
    let normalized = normalize_mathbf(tex);
    weavon_math::layout_tex(&normalized, display, max_depth, &FaceMetrics(fonts))
}

fn normalize_mathbf(tex: &str) -> Cow<'_, str> {
    if !tex.contains(r"\mathbf") {
        return Cow::Borrowed(tex);
    }
    let bytes = tex.as_bytes();
    let mut out = String::with_capacity(tex.len());
    let mut i = 0usize;
    let mut changed = false;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && bytes.get(i + 1..i + 7) == Some(b"mathbf")
            && !bytes.get(i + 7).is_some_and(u8::is_ascii_alphabetic)
        {
            let mut j = i + 7;
            while bytes.get(j).is_some_and(u8::is_ascii_whitespace) {
                j += 1;
            }
            if bytes.get(j) == Some(&b'{') {
                let (inner, after_len) = balanced_braces(tex.at(j..));
                if !inner.is_empty()
                    && inner
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c.is_ascii_whitespace())
                {
                    out.push_str(r"\textbf{");
                    out.push_str(inner);
                    out.push('}');
                    i = j + after_len;
                    changed = true;
                    continue;
                }
            } else if let Some(&ch) = bytes.get(j)
                && ch.is_ascii_alphanumeric()
            {
                out.push_str(r"\textbf{");
                out.push(char::from(ch));
                out.push('}');
                i = j + 1;
                changed = true;
                continue;
            }
        }
        let ch = tex.at(i..).chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(tex)
    }
}

fn balanced_braces(s: &str) -> (&str, usize) {
    let mut depth = 0usize;
    let mut escaped = false;
    for (idx, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (s.get(1..idx).unwrap_or(""), idx + 1);
                }
            }
            _ => {}
        }
    }
    (s.get(1..).unwrap_or(""), s.len())
}

/// The glyph metrics of the embedded fonts for the math layout.
pub(super) struct FaceMetrics<'a>(pub(super) &'a Fonts);

impl MathMetrics for FaceMetrics<'_> {
    fn measure(&self, font: MathFont, text: &str, size_em: f64) -> GlyphMetrics {
        let style = font_for(font);
        if let Some((w, a, d)) = single_vector_symbol_metrics(self.0, text, style) {
            return GlyphMetrics {
                width: w * size_em,
                ascent: a * size_em,
                descent: d * size_em,
            };
        }
        let (text, _) = plain_math(self.0, text, style);
        let extent = self.0.extent(&text, style);
        GlyphMetrics {
            width: extent.width * size_em,
            ascent: extent.ascent * size_em,
            descent: extent.descent * size_em,
        }
    }
}

/// Returns the text style of a math font.
fn font_for(font: MathFont) -> Font {
    match font {
        MathFont::Italic => Font::OBLIQUE,
        MathFont::Bold => Font::BOLD,
        MathFont::BoldItalic => Font::BOLD_OBLIQUE,
        MathFont::Mono => Font::MONO,
        MathFont::Roman
        | MathFont::Sans
        | MathFont::Script
        | MathFont::Fraktur
        | MathFont::DoubleStruck => Font::REGULAR,
    }
}

/// Replaces each mathematical alphanumeric or operator character that no font
/// has with a visually matching fallback that the font chain covers, for
/// example `\u{211D}` with `R` and `\u{22C5}` (`\cdot`) with `\u{00B7}` (`·`).
fn plain_math<'t>(
    fonts: &Fonts,
    text: &'t str,
    font: Font,
) -> (Cow<'t, str>, Option<(char, char)>) {
    if text.chars().all(|c| c.is_ascii() || fonts.covers(c, font)) {
        return (Cow::Borrowed(text), None);
    }
    let mut out = String::with_capacity(text.len());
    let mut alphabet = None;
    for c in text.chars() {
        if fonts.covers(c, font) {
            out.push(c);
        } else if let Some(letter) = plain_letter(c).filter(|&l| fonts.covers(l, font)) {
            out.push(letter);
            alphabet.get_or_insert((c, letter));
        } else if let Some(fallback) =
            symbol_fallback(c).filter(|s| s.chars().all(|f| fonts.covers(f, font)))
        {
            out.push_str(fallback);
        } else {
            out.push(c);
        }
    }
    (Cow::Owned(out), alphabet)
}

/// Returns a visually faithful fallback string for a math symbol that the
/// bundled core fonts lack, used only when the active font chain does not
/// cover the original code point.
fn symbol_fallback(c: char) -> Option<&'static str> {
    Some(match c {
        // Centered dot operators (`\cdot`, `\centerdot`).
        '\u{22C5}' | '\u{2B1D}' => "\u{00B7}",
        // Midline ellipsis (`\cdots`, `\dotsb`, `\dotsi`, `\dotsm`).
        '\u{22EF}' => "\u{00B7}\u{00B7}\u{00B7}",
        // Tilde operator (`\sim`).
        '\u{223C}' => "~",
        // Divides (`\mid`).
        '\u{2223}' => "|",
        // Parallel (`\parallel`).
        '\u{2225}' => "\u{2016}",
        // Set minus (`\setminus`).
        '\u{2216}' => "\\",
        // Asterisk and star operators (`\ast`, `\star`).
        '\u{2217}' | '\u{22C6}' => "*",
        // Ring operator (`\circ`).
        '\u{2218}' => "\u{25E6}",
        // Triple and quadruple primes (`'''`, `''''`).
        '\u{2034}' => "\u{2032}\u{2032}\u{2032}",
        '\u{2057}' => "\u{2032}\u{2032}\u{2032}\u{2032}",
        // Medium mathematical space (`\medspace`).
        '\u{205F}' => "\u{2005}",
        // Black medium square (`\blacksquare`).
        '\u{25FC}' => "\u{25A0}",
        // Vertical / diagonal / double-stroke / misc symbol text fallbacks.
        '\u{2261}' => "\u{2261}",
        '\u{2248}' => "\u{2248}",
        _ => return None,
    })
}

fn single_vector_symbol_metrics(fonts: &Fonts, text: &str, style: Font) -> Option<(f64, f64, f64)> {
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_some() || fonts.covers(c, style) {
        return None;
    }
    vector_symbol_metrics(c)
}

fn vector_symbol_metrics(c: char) -> Option<(f64, f64, f64)> {
    Some(match c {
        '\u{2208}' | '\u{2209}' | '\u{220B}' => (0.62, 0.64, 0.04),
        '\u{2207}' => (0.70, 0.68, 0.02),
        '\u{2205}' => (0.68, 0.68, 0.02),
        '\u{2200}' | '\u{2203}' | '\u{2204}' => (0.66, 0.68, 0.02),
        '\u{222A}' | '\u{2227}' | '\u{2228}' => (0.64, 0.60, 0.02),
        '\u{2282}' | '\u{2283}' | '\u{2286}' | '\u{2287}' => (0.64, 0.60, 0.04),
        '\u{2295}' | '\u{2296}' | '\u{2297}' | '\u{2299}' => (0.72, 0.62, 0.04),
        '\u{22A5}' | '\u{27C2}' | '\u{22A4}' | '\u{22A2}' | '\u{22A3}' | '\u{22A8}' => {
            (0.68, 0.66, 0.02)
        }
        '\u{2220}' => (0.68, 0.62, 0.02),
        '\u{221D}' => (0.74, 0.56, 0.02),
        '\u{2245}' | '\u{2243}' => (0.68, 0.62, 0.02),
        '\u{21D2}' | '\u{21D0}' | '\u{21D4}' | '\u{21A6}' => (0.86, 0.58, 0.02),
        '\u{27E8}' | '\u{2329}' | '\u{27E9}' | '\u{232A}' => (0.38, 0.72, 0.14),
        '\u{2308}' | '\u{2309}' | '\u{230A}' | '\u{230B}' => (0.42, 0.72, 0.14),
        '\u{2234}' | '\u{2235}' => (0.62, 0.56, 0.02),
        '\u{22EE}' | '\u{22F1}' => (0.44, 0.66, 0.02),
        _ => return None,
    })
}

const OP_M: i16 = 10_001;
const OP_L: i16 = 10_002;
const OP_C: i16 = 10_003;
const OP_H: i16 = 10_004;
const OP_S: i16 = 10_005;
const OP_CIRC: i16 = 10_006;
const OP_DOT: i16 = 10_007;
const OP_CARC: i16 = 10_008;
const OP_SEG: i16 = 10_009; // Move(x0,y0) Line(x1,y1) Stroke

fn vector_symbol_ops(c: char) -> Option<&'static [i16]> {
    Some(match c {
        '\u{2208}' => &[OP_CARC, 520, 100, 60, 560, OP_SEG, 110, 310, 500, 310],
        '\u{2209}' => &[
            OP_CARC, 520, 100, 60, 560, OP_SEG, 110, 310, 500, 310, OP_SEG, 460, 640, 140, -20,
        ],
        '\u{220B}' => &[OP_CARC, 100, 520, 60, 560, OP_SEG, 120, 310, 510, 310],
        '\u{2207}' => &[OP_M, 80, 640, OP_L, 620, 640, OP_L, 350, 40, OP_H, OP_S],
        '\u{2205}' => &[OP_CIRC, 340, 340, 220, OP_SEG, 540, 640, 140, 40],
        '\u{2200}' => &[
            OP_M, 80, 640, OP_L, 330, 40, OP_L, 580, 640, OP_S, OP_SEG, 180, 360, 480, 360,
        ],
        '\u{2203}' => &[
            OP_M, 120, 640, OP_L, 540, 640, OP_L, 540, 40, OP_L, 120, 40, OP_S, OP_SEG, 160, 340,
            540, 340,
        ],
        '\u{2204}' => &[
            OP_M, 120, 640, OP_L, 540, 640, OP_L, 540, 40, OP_L, 120, 40, OP_S, OP_SEG, 160, 340,
            540, 340, OP_SEG, 480, 680, 160, 0,
        ],
        '\u{222A}' => &[
            OP_M, 100, 560, OP_L, 100, 240, OP_C, 100, 80, 200, 40, 320, 40, OP_C, 440, 40, 540,
            80, 540, 240, OP_L, 540, 560, OP_S,
        ],
        '\u{2227}' => &[OP_M, 100, 60, OP_L, 320, 560, OP_L, 540, 60, OP_S],
        '\u{2228}' => &[OP_M, 100, 560, OP_L, 320, 60, OP_L, 540, 560, OP_S],
        '\u{2282}' => &[OP_CARC, 540, 100, 80, 540],
        '\u{2283}' => &[OP_CARC, 100, 540, 80, 540],
        '\u{2286}' => &[OP_CARC, 540, 100, 140, 560, OP_SEG, 100, 20, 540, 20],
        '\u{2287}' => &[OP_CARC, 100, 540, 140, 560, OP_SEG, 100, 20, 540, 20],
        '\u{2295}' => &[
            OP_CIRC, 360, 320, 250, OP_SEG, 120, 320, 600, 320, OP_SEG, 360, 80, 360, 560,
        ],
        '\u{2296}' => &[OP_CIRC, 360, 320, 250, OP_SEG, 120, 320, 600, 320],
        '\u{2297}' => &[
            OP_CIRC, 360, 320, 250, OP_SEG, 190, 150, 530, 490, OP_SEG, 190, 490, 530, 150,
        ],
        '\u{2299}' => &[OP_CIRC, 360, 320, 250, OP_DOT, 360, 320, 55],
        '\u{22A5}' | '\u{27C2}' => &[OP_SEG, 80, 40, 600, 40, OP_SEG, 340, 40, 340, 620],
        '\u{22A4}' => &[OP_SEG, 80, 620, 600, 620, OP_SEG, 340, 40, 340, 620],
        '\u{22A2}' => &[OP_SEG, 140, 40, 140, 620, OP_SEG, 140, 330, 560, 330],
        '\u{22A3}' => &[OP_SEG, 540, 40, 540, 620, OP_SEG, 120, 330, 540, 330],
        '\u{22A8}' => &[
            OP_SEG, 120, 40, 120, 620, OP_SEG, 120, 440, 560, 440, OP_SEG, 120, 220, 560, 220,
        ],
        '\u{2220}' => &[OP_M, 560, 580, OP_L, 100, 40, OP_L, 580, 40, OP_S],
        '\u{221D}' => &[
            OP_M, 640, 480, OP_C, 500, 480, 420, 120, 240, 120, OP_C, 120, 120, 80, 220, 80, 300,
            OP_C, 80, 380, 120, 480, 240, 480, OP_C, 420, 480, 500, 120, 640, 120, OP_S,
        ],
        '\u{2245}' => &[
            OP_M, 100, 460, OP_C, 240, 640, 440, 320, 580, 500, OP_S, OP_SEG, 100, 280, 580, 280,
            OP_SEG, 100, 120, 580, 120,
        ],
        '\u{2243}' => &[
            OP_M, 100, 380, OP_C, 240, 560, 440, 240, 580, 420, OP_S, OP_SEG, 100, 160, 580, 160,
        ],
        '\u{21D2}' => &[
            OP_SEG, 80, 390, 680, 390, OP_SEG, 80, 210, 680, 210, OP_M, 560, 520, OP_L, 780, 300,
            OP_L, 560, 80, OP_S,
        ],
        '\u{21D0}' => &[
            OP_SEG, 180, 390, 780, 390, OP_SEG, 180, 210, 780, 210, OP_M, 300, 520, OP_L, 80, 300,
            OP_L, 300, 80, OP_S,
        ],
        '\u{21D4}' => &[
            OP_SEG, 180, 390, 680, 390, OP_SEG, 180, 210, 680, 210, OP_M, 300, 520, OP_L, 80, 300,
            OP_L, 300, 80, OP_S, OP_M, 560, 520, OP_L, 780, 300, OP_L, 560, 80, OP_S,
        ],
        '\u{21A6}' => &[
            OP_SEG, 100, 160, 100, 440, OP_SEG, 100, 300, 760, 300, OP_M, 600, 460, OP_L, 780, 300,
            OP_L, 600, 140, OP_S,
        ],
        '\u{27E8}' | '\u{2329}' => &[OP_M, 300, 700, OP_L, 80, 290, OP_L, 300, -120, OP_S],
        '\u{27E9}' | '\u{232A}' => &[OP_M, 80, 700, OP_L, 300, 290, OP_L, 80, -120, OP_S],
        '\u{2308}' => &[OP_M, 340, 680, OP_L, 120, 680, OP_L, 120, -100, OP_S],
        '\u{2309}' => &[OP_M, 80, 680, OP_L, 300, 680, OP_L, 300, -100, OP_S],
        '\u{230A}' => &[OP_M, 120, 680, OP_L, 120, -100, OP_L, 340, -100, OP_S],
        '\u{230B}' => &[OP_M, 300, 680, OP_L, 300, -100, OP_L, 80, -100, OP_S],
        '\u{2234}' => &[
            OP_DOT, 310, 480, 60, OP_DOT, 140, 140, 60, OP_DOT, 480, 140, 60,
        ],
        '\u{2235}' => &[
            OP_DOT, 140, 480, 60, OP_DOT, 480, 480, 60, OP_DOT, 310, 140, 60,
        ],
        '\u{22EE}' => &[
            OP_DOT, 220, 560, 55, OP_DOT, 220, 320, 55, OP_DOT, 220, 80, 55,
        ],
        '\u{22F1}' => &[
            OP_DOT, 80, 560, 55, OP_DOT, 220, 320, 55, OP_DOT, 360, 80, 55,
        ],
        _ => return None,
    })
}

fn emit_circle(
    out: &mut String,
    origin: (f64, f64),
    size: f64,
    center: (f64, f64),
    rad: f64,
    op: &str,
) {
    let (ox, oy) = origin;
    let (cx, cy) = center;
    let k = rad * 0.552_284_75;
    let px = |u: f64| ox + u * size;
    let py = |v: f64| oy + v * size;
    push_pdf_op_sp(out, &[px(cx + rad), py(cy)], "m");
    push_pdf_op_sp(
        out,
        &[
            px(cx + rad),
            py(cy + k),
            px(cx + k),
            py(cy + rad),
            px(cx),
            py(cy + rad),
        ],
        "c",
    );
    push_pdf_op_sp(
        out,
        &[
            px(cx - k),
            py(cy + rad),
            px(cx - rad),
            py(cy + k),
            px(cx - rad),
            py(cy),
        ],
        "c",
    );
    push_pdf_op_sp(
        out,
        &[
            px(cx - rad),
            py(cy - k),
            px(cx - k),
            py(cy - rad),
            px(cx),
            py(cy - rad),
        ],
        "c",
    );
    push_pdf_op_sp(
        out,
        &[
            px(cx + k),
            py(cy - rad),
            px(cx + rad),
            py(cy - k),
            px(cx + rad),
            py(cy),
        ],
        "c",
    );
    out.push_str(op);
    out.push(' ');
}

fn draw_vector_symbol(
    out: &mut String,
    c: char,
    (ox, oy): (f64, f64),
    size: f64,
    color: Rgb,
    artifact: bool,
) -> bool {
    let Some(ops) = vector_symbol_ops(c) else {
        return false;
    };
    let [r, g, b] = color;
    let lw = (size * 0.068).max(0.35);
    let px = |u: f64| ox + u * size;
    let py = |v: f64| oy + v * size;
    if !artifact {
        let mut buf = [0u8; 4];
        let hex = text_string(c.encode_utf8(&mut buf));
        push_parts(out, &["/Span << /ActualText ", &hex, " >> BDC "]);
    }
    out.push_str("q ");
    push_pdf_op_sp(out, &[r, g, b], "RG");
    push_pdf_op_sp(out, &[r, g, b], "rg");
    push_pdf_op_sp(out, &[lw], "w 1 J 1 j");
    let mut i = 0;
    // Divide by exact 1000.0 (not `* 0.001`) so IEEE 754 single rounding
    // reproduces exact decimal literals like `0.35_f64` with zero drift.
    let u = |idx: usize| f64::from(ops.copy_at(idx)) / 1000.0;
    while i < ops.len() {
        match ops[i] {
            OP_M => {
                push_pdf_op_sp(out, &[px(u(i + 1)), py(u(i + 2))], "m");
                i += 3;
            }
            OP_L => {
                push_pdf_op_sp(out, &[px(u(i + 1)), py(u(i + 2))], "l");
                i += 3;
            }
            OP_C => {
                push_pdf_op_sp(
                    out,
                    &[
                        px(u(i + 1)),
                        py(u(i + 2)),
                        px(u(i + 3)),
                        py(u(i + 4)),
                        px(u(i + 5)),
                        py(u(i + 6)),
                    ],
                    "c",
                );
                i += 7;
            }
            OP_H => {
                out.push_str("h ");
                i += 1;
            }
            OP_S => {
                out.push_str("S ");
                i += 1;
            }
            OP_SEG => {
                push_pdf_op_sp(out, &[px(u(i + 1)), py(u(i + 2))], "m");
                push_pdf_op_sp(out, &[px(u(i + 3)), py(u(i + 4))], "l S");
                i += 5;
            }
            OP_CIRC => {
                emit_circle(out, (ox, oy), size, (u(i + 1), u(i + 2)), u(i + 3), "S");
                i += 4;
            }
            OP_DOT => {
                emit_circle(out, (ox, oy), size, (u(i + 1), u(i + 2)), u(i + 3), "f");
                i += 4;
            }
            OP_CARC => {
                let (x_open, x_back, y_bot, y_top) = (u(i + 1), u(i + 2), u(i + 3), u(i + 4));
                let ym = 0.5 * (y_bot + y_top);
                let ry = 0.5 * (y_top - y_bot);
                let x_mid = x_back + (x_open - x_back) * 0.48;
                push_pdf_op_sp(out, &[px(x_open), py(y_top)], "m");
                push_pdf_op_sp(out, &[px(x_mid), py(y_top)], "l");
                push_pdf_op_sp(
                    out,
                    &[
                        px(x_back),
                        py(y_top),
                        px(x_back),
                        py(ym + ry * 0.55),
                        px(x_back),
                        py(ym),
                    ],
                    "c",
                );
                push_pdf_op_sp(
                    out,
                    &[
                        px(x_back),
                        py(ym - ry * 0.55),
                        px(x_back),
                        py(y_bot),
                        px(x_mid),
                        py(y_bot),
                    ],
                    "c",
                );
                push_pdf_op_sp(out, &[px(x_open), py(y_bot)], "l S");
                i += 5;
            }
            _ => break,
        }
    }
    out.push_str("Q\n");
    if !artifact {
        out.push_str("EMC\n");
    }
    true
}

fn plain_letter(c: char) -> Option<char> {
    const LETTERS: &[u8; 52] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let code = u32::from(c);
    match code {
        0x1D400..=0x1D6A3 => Some(char::from(LETTERS[((code - 0x1D400) % 52) as usize])),
        0x1D7CE..=0x1D7FF => char::from_digit((code - 0x1D7CE) % 10, 10),
        _ => {
            let letter = match c {
                '\u{2102}' | '\u{212D}' => 'C',
                '\u{210B}' | '\u{210C}' | '\u{210D}' => 'H',
                '\u{2110}' | '\u{2111}' => 'I',
                '\u{2112}' => 'L',
                '\u{2115}' => 'N',
                '\u{2119}' => 'P',
                '\u{211A}' => 'Q',
                '\u{211B}' | '\u{211C}' | '\u{211D}' => 'R',
                '\u{2124}' | '\u{2128}' => 'Z',
                '\u{212C}' => 'B',
                '\u{2130}' => 'E',
                '\u{2131}' => 'F',
                '\u{2133}' => 'M',
                '\u{210A}' => 'g',
                '\u{210E}' => 'h',
                '\u{212F}' => 'e',
                '\u{2134}' => 'o',
                _ => return None,
            };
            Some(letter)
        }
    }
}

/// Draws a display list with its origin at `(x, baseline)`. One em is
/// `size` points. When `artifact` is `false`, any substituted fallback glyph
/// preserves the original Unicode text in `/ActualText`.
#[inline(never)]
pub(super) fn draw(
    list: &DisplayList,
    fonts: &mut Fonts,
    out: &mut String,
    (x, baseline): (f64, f64),
    size: f64,
    color: Rgb,
    artifact: bool,
) -> Option<(char, char)> {
    let mut alphabet = None;
    let [r, g, b] = color;
    let at = |px: f64, py: f64| (x + px * size, baseline - py * size);
    for item in &list.items {
        match item {
            MathItem::Glyph {
                x: gx,
                y: gy,
                size: glyph_size,
                stretch_y,
                font,
                text,
            } => {
                let style = font_for(*font);
                let mut chars = text.chars();
                if let Some(c) = chars.next()
                    && chars.next().is_none()
                    && !fonts.covers(c, style)
                    && draw_vector_symbol(out, c, at(*gx, *gy), glyph_size * size, color, artifact)
                {
                    continue;
                }
                let (rendered, fallback) = plain_math(fonts, text, style);
                alphabet = alphabet.or(fallback);
                let stretch = if stretch_y.is_finite() && *stretch_y > 0.0 {
                    *stretch_y
                } else {
                    1.0
                };
                if !artifact && rendered.as_ref() != text.as_str() {
                    fonts.show_with_actual(
                        out,
                        &rendered,
                        text,
                        style,
                        glyph_size * size,
                        color,
                        at(*gx, *gy),
                        Direction::Ltr,
                        stretch,
                    );
                } else {
                    fonts.show(
                        out,
                        &rendered,
                        style,
                        glyph_size * size,
                        color,
                        at(*gx, *gy),
                        Direction::Ltr,
                        stretch,
                    );
                }
            }
            MathItem::Rule {
                x: rx,
                y: ry,
                width,
                height,
            } => {
                let (left, top) = at(*rx, *ry);
                push_pdf_op_sp(out, &[r, g, b], "rg");
                push_pdf_op(
                    out,
                    &[left, top - height * size, width * size, height * size],
                    "re f",
                );
            }
            MathItem::Path {
                x: px,
                y: py,
                scale_x,
                scale_y,
                segs,
                stroke_width,
            } => {
                let point = |sx: f64, sy: f64| at(px + sx * scale_x, py + sy * scale_y);
                match stroke_width {
                    Some(width) => {
                        push_pdf_op_sp(out, &[r, g, b], "RG");
                        push_pdf_op_sp(out, &[width * size], "w 1 J 1 j");
                    }
                    None => {
                        push_pdf_op_sp(out, &[r, g, b], "rg");
                    }
                }
                let mut current = (0.0, 0.0);
                for seg in segs {
                    match *seg {
                        MathPathSeg::MoveTo(sx, sy) => {
                            current = (sx, sy);
                            let (ex, ey) = point(sx, sy);
                            push_pdf_op_sp(out, &[ex, ey], "m");
                        }
                        MathPathSeg::LineTo(sx, sy) => {
                            current = (sx, sy);
                            let (ex, ey) = point(sx, sy);
                            push_pdf_op_sp(out, &[ex, ey], "l");
                        }
                        MathPathSeg::QuadTo(cx, cy, sx, sy) => {
                            // A quadratic curve is a cubic curve with control
                            // points two thirds of the way to the control point.
                            let (ox, oy) = current;
                            let c1 = point(ox + 2.0 / 3.0 * (cx - ox), oy + 2.0 / 3.0 * (cy - oy));
                            let c2 = point(sx + 2.0 / 3.0 * (cx - sx), sy + 2.0 / 3.0 * (cy - sy));
                            let end = point(sx, sy);
                            current = (sx, sy);
                            write_curve(out, c1, c2, end);
                        }
                        MathPathSeg::CubicTo(x1, y1, x2, y2, sx, sy) => {
                            current = (sx, sy);
                            write_curve(out, point(x1, y1), point(x2, y2), point(sx, sy));
                        }
                        MathPathSeg::Close => out.push_str("h "),
                    }
                }
                out.push_str(if stroke_width.is_some() { "S\n" } else { "f\n" });
            }
        }
    }
    alphabet
}

fn write_curve(out: &mut String, (x1, y1): (f64, f64), (x2, y2): (f64, f64), (x, y): (f64, f64)) {
    push_pdf_op_sp(out, &[x1, y1, x2, y2, x, y], "c");
}

/// The deepest group nesting that the cleanup follows. Deeper groups become
/// their text with no commands.
const MAX_DEPTH: usize = 32;

/// Returns a readable text form of TeX math source.
pub(super) fn tex_to_text(source: &str) -> String {
    let mut out = String::new();
    clean(source, 0, &mut out);
    let mut text = String::with_capacity(out.len());
    for word in out.split_whitespace() {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
    text
}

fn clean(source: &str, depth: usize, out: &mut String) {
    if depth > MAX_DEPTH {
        out.extend(source.chars().filter(|c| !matches!(c, '{' | '}' | '\\')));
        return;
    }
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        let after = rest.get(c.len_utf8()..).unwrap_or("");
        match c {
            '\\' => {
                let (name, tail) = command(after);
                rest = tail;
                apply(name, &mut rest, depth, out);
            }
            '{' => {
                let (inner, tail) = group(rest);
                clean(inner, depth + 1, out);
                rest = tail;
            }
            '}' => rest = after,
            '^' | '_' => {
                let (argument, tail) = argument(after);
                rest = tail;
                let mut text = String::new();
                clean(argument, depth + 1, &mut text);
                script(c, text.trim(), out);
            }
            '~' | '&' => {
                out.push(' ');
                rest = after;
            }
            _ => {
                out.push(c);
                rest = after;
            }
        }
    }
}

/// Splits a command name from the text after a backslash.
fn command(text: &str) -> (&str, &str) {
    let letters = text
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    if letters > 0 {
        return text.split_at(letters);
    }
    match text.chars().next() {
        Some(c) => text.split_at(c.len_utf8()),
        None => ("", ""),
    }
}

/// Splits a balanced `{...}` group from text that starts with `{`. Returns
/// the inner text and the text after the group.
fn group(text: &str) -> (&str, &str) {
    let mut depth = 0usize;
    let mut escaped = false;
    for (index, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (
                        text.get(1..index).unwrap_or(""),
                        text.get(index + 1..).unwrap_or(""),
                    );
                }
            }
            _ => {}
        }
    }
    (text.get(1..).unwrap_or(""), "")
}

/// Splits one argument: a group, a command, or one character.
fn argument(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    match text.chars().next() {
        Some('{') => group(text),
        Some('\\') => {
            let (name, _) = command(text.get(1..).unwrap_or(""));
            text.split_at_checked(1 + name.len()).unwrap_or((text, ""))
        }
        Some(c) => text.split_at_checked(c.len_utf8()).unwrap_or((text, "")),
        None => ("", ""),
    }
}

fn script(kind: char, text: &str, out: &mut String) {
    if kind == '^' {
        weavon_ast::match_name! { text,
            "1" => return out.push('\u{B9}'),
            "2" => return out.push('\u{B2}'),
            "3" => return out.push('\u{B3}'),
            "'" | "\u{2032}" => return out.push('\''),
            _ => {}
        }
    }
    out.push(kind);
    if text.chars().count() <= 1 {
        out.push_str(text);
    } else {
        out.push('(');
        out.push_str(text);
        out.push(')');
    }
}

fn apply(name: &str, rest: &mut &str, depth: usize, out: &mut String) {
    let take = |rest: &mut &str| {
        let (argument, tail) = argument(rest);
        *rest = tail;
        let mut text = String::new();
        clean(argument, depth + 1, &mut text);
        text.trim().to_owned()
    };
    weavon_ast::match_name! { name,
        "frac" | "dfrac" | "tfrac" | "cfrac" => {
            let numerator = take(rest);
            let denominator = take(rest);
            out.push_str(&wrap(&numerator));
            out.push('/');
            out.push_str(&wrap(&denominator));
        },
        "sqrt" => {
            if let Some(tail) = rest.trim_start().strip_prefix('[') {
                *rest = tail.split_once(']').map_or("", |(_, after)| after);
            }
            let radicand = take(rest);
            out.push_str("sqrt(");
            out.push_str(&radicand);
            out.push(')');
        },
        "text" | "textrm" | "textit" | "textbf" | "textsf" | "texttt" | "mathrm" | "mathit"
        | "mathbf" | "mathsf" | "mathtt" | "mathcal" | "mathbb" | "mathfrak" | "boldsymbol"
        | "bm" | "operatorname" | "mbox" | "hbox" | "emph" | "overline" | "underline" | "hat"
        | "bar" | "vec" | "tilde" | "dot" | "ddot" => out.push_str(&take(rest)),
        "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr"
        | "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits" | "!" => {},
        "," | ";" | ":" | " " | "quad" | "qquad" | "enspace" | "thinspace" | "\\" => out.push(' '),
        "{" | "}" | "%" | "$" | "&" | "#" | "_" | "|" => out.push_str(name),
        _ => match symbol(name) {
            Some(text) => out.push_str(text),
            None if name.is_empty() => {}
            None => {
                if out.chars().last().is_some_and(char::is_alphanumeric) {
                    out.push(' ');
                }
                out.push_str(name);
                if rest.chars().next().is_some_and(char::is_alphanumeric) {
                    out.push(' ');
                }
            }
        },
    }
}

fn wrap(text: &str) -> String {
    if text.chars().count() <= 1 || text.chars().all(char::is_alphanumeric) {
        text.to_owned()
    } else {
        weavon_ast::join_text!("(", text, ")")
    }
}

fn symbol(name: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { name,
        "cdot" | "cdotp" => "\u{B7}",
        "times" => "\u{D7}",
        "div" => "\u{F7}",
        "pm" => "\u{B1}",
        "mp" => "-+",
        "lt" | "less" => " < ",
        "gt" | "greater" => " > ",
        "le" | "leq" => " \u{2264} ",
        "ge" | "geq" => " \u{2265} ",
        "ne" | "neq" => " \u{2260} ",
        "approx" => " \u{2248} ",
        "sim" => " ~ ",
        "equiv" => " \u{2261} ",
        "to" | "rightarrow" | "longrightarrow" => " \u{2192} ",
        "leftarrow" | "gets" | "longleftarrow" => " \u{2190} ",
        "leftrightarrow" => " \u{2194} ",
        "Rightarrow" | "implies" => " \u{21D2} ",
        "Leftarrow" => " \u{21D0} ",
        "Leftrightarrow" | "iff" => " \u{21D4} ",
        "infty" => "\u{221E}",
        "sum" => "\u{2211}",
        "prod" => "\u{220F}",
        "int" => "\u{222B}",
        "partial" => "\u{2202}",
        "nabla" => "\u{2207}",
        "in" => "\u{2208}",
        "notin" => "\u{2209}",
        "forall" => "\u{2200}",
        "exists" => "\u{2203}",
        "emptyset" | "varnothing" => "\u{2205}",
        "ldots" | "dots" | "cdots" | "dotsc" | "dotsb" => "\u{2026}",
        "circ" | "degree" => "\u{B0}",
        "prime" => "'",
        "neg" | "lnot" => "\u{AC}",
        "langle" => "<",
        "rangle" => ">",
        "vert" | "lvert" | "rvert" | "mid" => "|",
        "Vert" | "lVert" | "rVert" => "||",
        "ast" | "star" => "*",
        "land" | "wedge" => "\u{2227}",
        "lor" | "vee" => "\u{2228}",
        "cap" => "\u{2229}",
        "cup" => "\u{222A}",
        "mu" => "\u{B5}",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_with_the_embedded_fonts_and_draws_vector_operators() {
        let mut fonts = Fonts::core().unwrap();
        let list =
            weavon_math::layout_tex(r"\frac{a}{\sqrt{b}}", true, 64, &FaceMetrics(&fonts)).unwrap();
        assert!(list.width > 0.0);
        let mut out = String::new();
        draw(
            &list,
            &mut fonts,
            &mut out,
            (10.0, 100.0),
            10.0,
            [0.0; 3],
            false,
        );
        assert!(out.contains(" re f"), "{out}");
        assert!(out.contains(" Tj") || out.contains(" TJ"), "{out}");
        assert!(out.contains(" m ") && out.contains(" l "), "{out}");
        assert_eq!(plain_letter('\u{211D}'), Some('R'));
        assert_eq!(plain_letter('\u{1D44E}'), Some('a'));
    }

    #[test]
    fn writes_common_math_as_text() {
        assert_eq!(tex_to_text(r"\frac{a+b}{2}"), "(a+b)/2");
        assert_eq!(
            tex_to_text(r"x^2 + y_{ij} \le \sqrt{z}"),
            "x\u{B2} + y_(ij) \u{2264} sqrt(z)"
        );
        assert_eq!(tex_to_text(r"\alpha \cdot \mathbf{v}"), "alpha \u{B7} v");
        assert_eq!(tex_to_text(r"a \less b"), "a < b");
        assert_eq!(tex_to_text(r"a \greater b"), "a > b");
        assert_eq!(tex_to_text(r"a \lt b"), "a < b");
        assert_eq!(tex_to_text(r"a \gt b"), "a > b");
        assert_eq!(tex_to_text(r"\sin x"), "sin x");
    }

    #[test]
    fn renders_cdot_less_greater_and_common_operators_without_missing_glyphs() {
        let mut fonts = Fonts::core().unwrap();
        let formulas = [
            r"a \less b",
            r"a \greater b",
            r"a \lt b",
            r"a \gt b",
            r"a \cdot b",
            r"a \cdotp b",
            r"a + \cdots + b",
            r"a + \ldots + b",
            r"a \times b \div c \pm d",
            r"a \le b \ge c \ne d \approx e \equiv f \sim g",
            r"a \to b \leftarrow c \leftrightarrow d",
            r"a \mid b \parallel c \setminus d \ast e \star f \circ g \bullet h",
            r"\sum \prod \int \partial \infty \cap \neg",
        ];
        let mut out = String::new();
        for tex in formulas {
            let list = weavon_math::layout_tex(tex, false, 64, &FaceMetrics(&fonts))
                .unwrap_or_else(|e| panic!("failed to layout {tex}: {e:?}"));
            assert!(list.width > 0.0, "{tex}");
            draw(
                &list,
                &mut fonts,
                &mut out,
                (10.0, 100.0),
                10.0,
                [0.0; 3],
                false,
            );
        }
        let mut context = weavon_core::Context::pure();
        fonts.report(&mut context);
        assert!(
            context.diagnostics().is_empty(),
            "expected no missing glyph diagnostics, got: {:?}",
            context.diagnostics()
        );
        // `\cdot` preserves U+22C5 in `/ActualText` while drawing U+00B7 (`·`).
        assert!(
            out.contains("/Span << /ActualText <FEFF22C5> >> BDC "),
            "{out}"
        );
        // Artifact mode omits `/Span << /ActualText ... >> BDC`.
        let list = weavon_math::layout_tex(r"a \cdot b", false, 64, &FaceMetrics(&fonts)).unwrap();
        let mut artifact_out = String::new();
        draw(
            &list,
            &mut fonts,
            &mut artifact_out,
            (10.0, 100.0),
            10.0,
            [0.0; 3],
            true,
        );
        assert!(!artifact_out.contains("/ActualText"), "{artifact_out}");
    }

    #[test]
    fn stops_at_deep_groups() {
        let deep = format!("{}x{}", "{".repeat(10_000), "}".repeat(10_000));
        assert_eq!(tex_to_text(&deep), "x");
    }

    #[test]
    fn renders_set_calculus_vector_symbols_and_upright_mathbf() {
        let mut fonts = Fonts::core().unwrap();
        let formulas = [
            r"x \in A \notin B \ni c",
            r"\nabla f = 0",
            r"A \cap B = \emptyset",
            r"\forall x \exists y (x \cup y \subseteq Z)",
            r"p \land q \lor r \Rightarrow s \Leftrightarrow t",
            r"u \oplus v \otimes w \perp n",
            r"x \mapsto f(x)",
        ];
        let mut out = String::new();
        for tex in formulas {
            let list = layout_tex(tex, false, 64, &fonts)
                .unwrap_or_else(|e| panic!("failed to layout {tex}: {e:?}"));
            assert!(list.width > 0.0, "{tex}");
            draw(
                &list,
                &mut fonts,
                &mut out,
                (10.0, 100.0),
                10.0,
                [0.0; 3],
                false,
            );
        }
        let mut ctx = weavon_core::Context::pure();
        fonts.report(&mut ctx);
        assert!(
            ctx.diagnostics().is_empty(),
            "expected no missing-glyph warnings, got: {:?}",
            ctx.diagnostics()
        );
        for hex in [
            "<FEFF2208>",
            "<FEFF2207>",
            "<FEFF2205>",
            "<FEFF2200>",
            "<FEFF2203>",
        ] {
            assert!(
                out.contains(&format!("/Span << /ActualText {hex} >> BDC ")),
                "missing ActualText {hex} in {out}"
            );
        }

        // `\mathbf{A}` renders in upright bold roman (`MathFont::Bold`), not bold-italic.
        let bold_list = layout_tex(r"\mathbf{A}", false, 64, &fonts).unwrap();
        let has_upright_bold = bold_list.items.iter().any(|item| {
            matches!(
                item,
                MathItem::Glyph {
                    font: MathFont::Bold,
                    text,
                    ..
                } if text == "A"
            )
        });
        assert!(
            has_upright_bold,
            "expected upright bold A: {:?}",
            bold_list.items
        );

        let boldit_list = layout_tex(r"\mathbfit{A}", false, 64, &fonts).unwrap();
        let has_bold_italic = boldit_list.items.iter().any(|item| {
            matches!(
                item,
                MathItem::Glyph {
                    font: MathFont::BoldItalic,
                    text,
                    ..
                } if text == "A"
            )
        });
        assert!(
            has_bold_italic,
            "expected bold-italic A for \\mathbfit: {:?}",
            boldit_list.items
        );
    }

    #[test]
    fn vector_nabla_at_4_1pt_matches_exact_decimal_rounding() {
        let mut out = String::new();
        assert!(draw_vector_symbol(
            &mut out,
            '\u{2207}',
            (0.0, 0.0),
            4.1,
            [0.0; 3],
            true,
        ));
        assert!(
            out.contains("0.33 2.62 m 2.54 2.62 l 1.43 0.16 l h S "),
            "unexpected nabla path at 4.1pt: {out}"
        );
    }
}
