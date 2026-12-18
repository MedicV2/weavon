use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Shape of a CJK emphasis mark (`text-emphasis-style`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum EmphasisShape {
    Dot,
    Circle,
    DoubleCircle,
    Triangle,
    Sesame,
    Char(char),
}

/// Fill style of a CJK emphasis mark (`filled` or `open`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in super::super) enum EmphasisFill {
    #[default]
    Filled,
    Open,
}

/// Vertical placement of emphasis marks in horizontal text (`over` or `under`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in super::super) enum EmphasisPosition {
    #[default]
    Over,
    Under,
}

/// Resolved emphasis mark specification on a text run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct EmphasisStyle {
    pub(in super::super) shape: EmphasisShape,
    pub(in super::super) fill: EmphasisFill,
    pub(in super::super) position: EmphasisPosition,
    pub(in super::super) color: Option<Rgb>,
}

impl EmphasisStyle {
    /// Encodes this emphasis style into two `u64` words for [`super::layout::RunStyle`] interning.
    pub(in super::super) fn key_words(opt: Option<Self>) -> [u64; 4] {
        let Some(e) = opt else {
            return [0; 4];
        };
        let (shape_tag, ch) = match e.shape {
            EmphasisShape::Dot => (1u64, 0u64),
            EmphasisShape::Circle => (2, 0),
            EmphasisShape::DoubleCircle => (3, 0),
            EmphasisShape::Triangle => (4, 0),
            EmphasisShape::Sesame => (5, 0),
            EmphasisShape::Char(c) => (6, u64::from(u32::from(c))),
        };
        let fill_bit = u64::from(e.fill == EmphasisFill::Open);
        let pos_bit = u64::from(e.position == EmphasisPosition::Under);
        let has_col = u64::from(e.color.is_some());
        let header = shape_tag | (fill_bit << 4) | (pos_bit << 5) | (has_col << 6) | (ch << 8);
        match e.color {
            Some([r, g, b]) => [header, r.to_bits(), g.to_bits(), b.to_bits()],
            None => [header, 0, 0, 0],
        }
    }
}

/// Parses `text-emphasis-style` (returns `Some(None)` for explicit `none`,
/// `Some(Some((shape, fill)))` for a valid mark, or `None` if invalid).
pub(in super::super) fn parse_emphasis_style(
    value: &str,
) -> Option<Option<(EmphasisShape, EmphasisFill)>> {
    let trimmed = value.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    if ((trimmed.starts_with('"') && trimmed.ends_with('"'))
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
        && trimmed.len() >= 2
    {
        let inner = trimmed.at(1..trimmed.len() - 1);
        let ch = inner.chars().next()?;
        return Some(Some((EmphasisShape::Char(ch), EmphasisFill::Filled)));
    }
    let mut fill: Option<EmphasisFill> = None;
    let mut shape: Option<EmphasisShape> = None;
    for tok in trimmed.split_whitespace() {
        weavon_ast::match_name! { tok.to_ascii_lowercase().as_str(),
            "filled" => fill = Some(EmphasisFill::Filled),
            "open" => fill = Some(EmphasisFill::Open),
            "dot" => shape = Some(EmphasisShape::Dot),
            "circle" => shape = Some(EmphasisShape::Circle),
            "double-circle" => shape = Some(EmphasisShape::DoubleCircle),
            "triangle" => shape = Some(EmphasisShape::Triangle),
            "sesame" => shape = Some(EmphasisShape::Sesame),
            _ => return None,
        }
    }
    if fill.is_none() && shape.is_none() {
        return None;
    }
    Some(Some((
        shape.unwrap_or(EmphasisShape::Circle),
        fill.unwrap_or(EmphasisFill::Filled),
    )))
}

/// Parses `text-emphasis-position` (`over` / `under`, ignoring optional vertical `right`/`left`).
pub(in super::super) fn parse_emphasis_position(value: &str) -> Option<EmphasisPosition> {
    let mut pos = None;
    for tok in value.split_whitespace() {
        weavon_ast::match_name! { tok.to_ascii_lowercase().as_str(),
            "over" => pos = Some(EmphasisPosition::Over),
            "under" => pos = Some(EmphasisPosition::Under),
            "right" | "left" => {},
            _ => return None,
        }
    }
    pos
}

/// Returns `true` when `c` should receive a CJK emphasis mark (CSS Text
/// Decoration §3.1: skip whitespace, control characters, and punctuation).
pub(super) fn receives_emphasis_mark(c: char) -> bool {
    if c.is_whitespace() || c.is_control() {
        return false;
    }
    !matches!(
        classify_char(c),
        CjkClass::OpenPunct
            | CjkClass::ClosePunct
            | CjkClass::Stop
            | CjkClass::Comma
            | CjkClass::ColonSemi
            | CjkClass::MiddleDot
            | CjkClass::Dividing
    ) && !c.is_ascii_punctuation()
}

/// Draws CJK emphasis marks (`text-emphasis`) for each eligible character in
/// `text` starting at `(x, baseline)`.
///
/// Geometric shapes (`dot`, `circle`, `double-circle`, `triangle`, `sesame`)
/// are emitted as resolution-independent PDF vector paths so they render cleanly
/// regardless of which font is loaded. Custom character marks use `fonts.show`.
#[expect(
    clippy::too_many_arguments,
    reason = "emphasis mark drawing needs full run geometry and font state"
)]
pub(in super::super) fn draw_emphasis_marks(
    out: &mut String,
    text: &str,
    emphasis: &EmphasisStyle,
    x: f64,
    baseline: f64,
    size: f64,
    tz: f64,
    default_color: Rgb,
    font: Font,
    fonts: &mut Fonts,
) {
    let color = emphasis.color.unwrap_or(default_color);
    let [r, g, b] = color;
    let tz_scale = tz / 100.0;
    let mark_y = match emphasis.position {
        EmphasisPosition::Over => baseline + size * 0.99,
        EmphasisPosition::Under => baseline - size * 0.28,
    };
    let radius = match emphasis.shape {
        EmphasisShape::Dot => size * 0.095,
        EmphasisShape::Circle | EmphasisShape::DoubleCircle => size * 0.145,
        EmphasisShape::Triangle => size * 0.155,
        EmphasisShape::Sesame => size * 0.145,
        EmphasisShape::Char(_) => size * 0.5,
    };
    let stroke_w = (size * 0.045).max(0.35);

    let mut cx = x;
    let mut buf = [0u8; 4];
    for c in text.chars() {
        let s = c.encode_utf8(&mut buf);
        let cw = fonts.measure(s, font) * size * tz_scale;
        if receives_emphasis_mark(c) && cw > 0.01 {
            let mid_x = cx + cw * 0.5;
            match emphasis.shape {
                EmphasisShape::Dot | EmphasisShape::Circle => {
                    draw_circle_mark(
                        out,
                        mid_x,
                        mark_y,
                        radius,
                        emphasis.fill == EmphasisFill::Filled,
                        stroke_w,
                        [r, g, b],
                    );
                }
                EmphasisShape::DoubleCircle => {
                    draw_circle_mark(
                        out,
                        mid_x,
                        mark_y,
                        radius,
                        false,
                        stroke_w * 0.85,
                        [r, g, b],
                    );
                    draw_circle_mark(
                        out,
                        mid_x,
                        mark_y,
                        radius * 0.52,
                        emphasis.fill == EmphasisFill::Filled,
                        stroke_w * 0.75,
                        [r, g, b],
                    );
                }
                EmphasisShape::Triangle => {
                    draw_triangle_mark(
                        out,
                        mid_x,
                        mark_y,
                        radius,
                        emphasis.fill == EmphasisFill::Filled,
                        stroke_w,
                        [r, g, b],
                    );
                }
                EmphasisShape::Sesame => {
                    draw_sesame_mark(
                        out,
                        mid_x,
                        mark_y,
                        radius,
                        emphasis.fill == EmphasisFill::Filled,
                        stroke_w,
                        [r, g, b],
                    );
                }
                EmphasisShape::Char(mark_ch) => {
                    let mut mbuf = [0u8; 4];
                    let ms = mark_ch.encode_utf8(&mut mbuf);
                    let mark_size = size * 0.5;
                    let mw = fonts.measure(ms, font) * mark_size;
                    let draw_y = match emphasis.position {
                        EmphasisPosition::Over => baseline + size * 0.92,
                        EmphasisPosition::Under => baseline - size * 0.52,
                    };
                    fonts.show(
                        out,
                        ms,
                        font,
                        mark_size,
                        color,
                        (mid_x - mw * 0.5, draw_y),
                        Direction::Ltr,
                        1.0,
                    );
                }
            }
        }
        cx += cw;
    }
}

/// Draws a circle approximation using 4 cubic Bézier curves (κ ≈ 0.55228475).
pub(super) fn draw_circle_mark(
    out: &mut String,
    cx: f64,
    cy: f64,
    rad: f64,
    filled: bool,
    stroke_w: f64,
    [r, g, b]: Rgb,
) {
    let k = rad * 0.552_284_75;
    let _ = write!(out, "q ");
    if filled {
        let _ = write!(out, "{} {} {} rg ", Num(r), Num(g), Num(b));
    } else {
        let _ = write!(
            out,
            "{} {} {} RG {} w ",
            Num(r),
            Num(g),
            Num(b),
            Num(stroke_w)
        );
    }
    let _ = writeln!(
        out,
        "{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} Q",
        Num(cx + rad),
        Num(cy),
        Num(cx + rad),
        Num(cy + k),
        Num(cx + k),
        Num(cy + rad),
        Num(cx),
        Num(cy + rad),
        Num(cx - k),
        Num(cy + rad),
        Num(cx - rad),
        Num(cy + k),
        Num(cx - rad),
        Num(cy),
        Num(cx - rad),
        Num(cy - k),
        Num(cx - k),
        Num(cy - rad),
        Num(cx),
        Num(cy - rad),
        Num(cx + k),
        Num(cy - rad),
        Num(cx + rad),
        Num(cy - k),
        Num(cx + rad),
        Num(cy),
        if filled { "f" } else { "s" }
    );
}

pub(super) fn draw_triangle_mark(
    out: &mut String,
    cx: f64,
    cy: f64,
    rad: f64,
    filled: bool,
    stroke_w: f64,
    [r, g, b]: Rgb,
) {
    let half_w = rad * 0.95;
    let top_y = cy + rad * 0.95;
    let bot_y = cy - rad * 0.70;
    let _ = write!(out, "q ");
    if filled {
        let _ = write!(out, "{} {} {} rg ", Num(r), Num(g), Num(b));
    } else {
        let _ = write!(
            out,
            "{} {} {} RG {} w ",
            Num(r),
            Num(g),
            Num(b),
            Num(stroke_w)
        );
    }
    let _ = writeln!(
        out,
        "{} {} m {} {} l {} {} l h {} Q",
        Num(cx),
        Num(top_y),
        Num(cx - half_w),
        Num(bot_y),
        Num(cx + half_w),
        Num(bot_y),
        if filled { "f" } else { "s" }
    );
}

/// Draws a slanted sesame mark (`﹅` / `﹆`, JLReq §3.3.9) as a crisp PDF vector drop.
pub(super) fn draw_sesame_mark(
    out: &mut String,
    cx: f64,
    cy: f64,
    rad: f64,
    filled: bool,
    stroke_w: f64,
    [r, g, b]: Rgb,
) {
    let dx = rad * 0.55;
    let dy = rad * 1.10;
    let _ = write!(out, "q ");
    if filled {
        let _ = write!(out, "{} {} {} rg ", Num(r), Num(g), Num(b));
    } else {
        let _ = write!(
            out,
            "{} {} {} RG {} w ",
            Num(r),
            Num(g),
            Num(b),
            Num(stroke_w)
        );
    }
    let _ = writeln!(
        out,
        "{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c h {} Q",
        Num(cx + dx * 0.6),
        Num(cy + dy),
        Num(cx - dx * 0.3),
        Num(cy + dy * 0.3),
        Num(cx - dx),
        Num(cy - dy * 0.5),
        Num(cx - dx * 0.45),
        Num(cy - dy),
        Num(cx + dx * 0.45),
        Num(cy - dy * 0.7),
        Num(cx + dx * 0.95),
        Num(cy + dy * 0.2),
        Num(cx + dx * 0.6),
        Num(cy + dy),
        if filled { "f" } else { "s" }
    );
}
