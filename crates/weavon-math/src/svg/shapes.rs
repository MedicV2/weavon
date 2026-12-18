//! Vector shapes: stretched delimiters, accents, and the radical sign.
//!
//! Each function takes the font scale `s` and gives a box in em.

use super::boxes::{Elem, LayoutBox, Seg};

/// The stroke width of a rule at scale `s`.
pub(super) fn rule(s: f64) -> f64 {
    0.05 * s
}

fn path(segs: Vec<Seg>, stroke: f64) -> Elem {
    Elem::Path { segs, stroke }
}

fn vline(x: f64, top: f64, bottom: f64, stroke: f64) -> Elem {
    Elem::Line {
        x1: x,
        y1: top,
        x2: x,
        y2: bottom,
        stroke,
    }
}

/// A delimiter drawn from `top` to `bottom` (y grows downward). `None`: the
/// delimiter has no vector form, and the caller stretches its glyph.
pub(super) fn delimiter(text: &str, top: f64, bottom: f64, s: f64) -> Option<LayoutBox> {
    use Seg::{Cubic, Line, Move, Quad};
    let h = (bottom - top).max(0.0);
    let mid = (top + bottom) / 2.0;
    let stroke = (0.05 * s + 0.01 * h).min(0.09 * s);
    let left = weavon_ast::is_name!(
        text,
        "(" | "[" | "{" | "\u{230a}" | "\u{2308}" | "\u{27e8}" | "\u{2329}" | "\u{27e6}" | "/"
    );
    let width = weavon_ast::match_name! { text,
        "(" | ")" | "\u{27e8}" | "\u{27e9}" | "\u{2329}" | "\u{232a}" => {
            (0.35 * s + 0.05 * h).min(0.8 * s)
        },
        "[" | "]" | "\u{230a}" | "\u{230b}" | "\u{2308}" | "\u{2309}" => 0.42 * s,
        "{" | "}" => 0.55 * s,
        "|" | "\u{2223}" => 0.28 * s,
        "\u{2016}" | "\u{2225}" | "\u{27e6}" | "\u{27e7}" => 0.5 * s,
        "/" | "\\" => (0.3 * s + 0.25 * h).min(1.5 * s),
        _ => return None,
    };
    // `x(f)` is the point at the fraction `f` of the width from the outer
    // side of the delimiter.
    let x = |f: f64| if left { f * width } else { (1.0 - f) * width };
    let elems = weavon_ast::match_name! { text,
        "(" | ")" => vec![path(
            vec![
                Move(x(0.85), top),
                Cubic(
                    x(0.0),
                    top + 0.3 * h,
                    x(0.0),
                    bottom - 0.3 * h,
                    x(0.85),
                    bottom,
                ),
            ],
            stroke,
        )],
        "[" | "]" => vec![path(
            vec![
                Move(x(0.8), top),
                Line(x(0.3), top),
                Line(x(0.3), bottom),
                Line(x(0.8), bottom),
            ],
            stroke,
        )],
        "{" | "}" => {
            let q = (0.2 * s).min(h / 4.0);
            vec![path(
                vec![
                    Move(x(0.9), top),
                    Quad(x(0.5), top, x(0.5), top + q),
                    Line(x(0.5), mid - q),
                    Quad(x(0.5), mid, x(0.1), mid),
                    Quad(x(0.5), mid, x(0.5), mid + q),
                    Line(x(0.5), bottom - q),
                    Quad(x(0.5), bottom, x(0.9), bottom),
                ],
                stroke,
            )]
        },
        "|" | "\u{2223}" => vec![vline(width / 2.0, top, bottom, stroke)],
        "\u{2016}" | "\u{2225}" => vec![
            vline(0.3 * width, top, bottom, stroke),
            vline(0.7 * width, top, bottom, stroke),
        ],
        "\u{27e6}" | "\u{27e7}" => vec![
            path(
                vec![
                    Move(x(0.85), top),
                    Line(x(0.2), top),
                    Line(x(0.2), bottom),
                    Line(x(0.85), bottom),
                ],
                stroke,
            ),
            vline(x(0.5), top, bottom, stroke),
        ],
        "\u{230a}" | "\u{230b}" => vec![path(
            vec![
                Move(x(0.35), top),
                Line(x(0.35), bottom),
                Line(x(0.85), bottom),
            ],
            stroke,
        )],
        "\u{2308}" | "\u{2309}" => vec![path(
            vec![
                Move(x(0.85), top),
                Line(x(0.35), top),
                Line(x(0.35), bottom),
            ],
            stroke,
        )],
        "/" | "\\" => vec![path(vec![Move(x(0.9), top), Line(x(0.1), bottom)], stroke)],
        _ => vec![path(
            vec![Move(x(0.85), top), Line(x(0.2), mid), Line(x(0.85), bottom)],
            stroke,
        )],
    };
    // A gap on the inner side keeps the content clear of the stroke.
    let gap = 0.12 * s;
    let mut shape = LayoutBox {
        width: width + gap,
        ascent: -top,
        descent: bottom,
        elems: Vec::new(),
    };
    let dx = if left { 0.0 } else { gap };
    shape.put(
        LayoutBox {
            elems,
            ..LayoutBox::default()
        },
        dx,
        0.0,
    );
    Some(shape)
}

/// An accent mark for a body of `width`, drawn above the baseline (an over
/// mark). `None`: the mark has no vector form.
pub(super) fn accent(mark: &str, width: f64, s: f64) -> Option<LayoutBox> {
    use Seg::{Cubic, Line, Move, Quad};
    let stroke = rule(s);
    let (w, h, elems) = weavon_ast::match_name! { mark,
        "\u{302}" | "^" | "\u{2c6}" => {
            let w = width.max(0.3 * s);
            let h = (0.16 * s + 0.05 * w).min(0.3 * s);
            let segs = vec![Move(0.0, 0.0), Line(w / 2.0, -h), Line(w, 0.0)];
            (w, h, vec![path(segs, stroke)])
        },
        "\u{30c}" | "\u{2c7}" => {
            let w = width.max(0.3 * s).min(0.6 * s);
            let h = 0.18 * s;
            let segs = vec![Move(0.0, -h), Line(w / 2.0, 0.0), Line(w, -h)];
            (w, h, vec![path(segs, stroke)])
        },
        "\u{303}" | "\u{330}" | "\u{2dc}" | "~" => {
            let w = width.max(0.3 * s);
            let h = 0.15 * s;
            let segs = vec![
                Move(0.0, -0.2 * h),
                Cubic(0.35 * w, -1.3 * h, 0.65 * w, 0.3 * h, w, -0.8 * h),
            ];
            (w, h, vec![path(segs, stroke)])
        },
        "\u{203e}" | "\u{af}" | "_" | "\u{304}" | "\u{305}" | "\u{332}" => {
            let w = width.max(0.2 * s);
            let line = Elem::Line {
                x1: 0.0,
                y1: 0.0,
                x2: w,
                y2: 0.0,
                stroke,
            };
            (w, 0.0, vec![line])
        },
        "\u{2192}" | "\u{20d7}" | "\u{20ef}" | "\u{2190}" | "\u{20d6}" | "\u{20ee}"
        | "\u{20e1}" | "\u{2194}" => {
            let w = width.max(0.45 * s);
            let h = 0.2 * s;
            let a = (0.15 * s).min(w / 3.0);
            let right = !weavon_ast::is_name!(mark, "\u{2190}" | "\u{20d6}" | "\u{20ee}");
            let left = weavon_ast::is_name!(
                mark,
                "\u{2190}" | "\u{20d6}" | "\u{20ee}" | "\u{20e1}" | "\u{2194}"
            );
            let mut segs = vec![Move(0.0, -h / 2.0), Line(w, -h / 2.0)];
            if right {
                segs.extend([Move(w - a, -h), Line(w, -h / 2.0), Line(w - a, 0.0)]);
            }
            if left {
                segs.extend([Move(a, -h), Line(0.0, -h / 2.0), Line(a, 0.0)]);
            }
            (w, h, vec![path(segs, stroke)])
        },
        "\u{307}" | "\u{308}" | "\u{20db}" | "\u{20dc}" | "\u{2d9}" | "\u{a8}" => {
            let n: u32 = weavon_ast::match_name! { mark,
                "\u{307}" | "\u{2d9}" => 1,
                "\u{308}" | "\u{a8}" => 2,
                "\u{20db}" => 3,
                _ => 4,
            };
            let (r, pitch) = (0.05 * s, 0.16 * s);
            let dots = (0..n)
                .map(|i| Elem::Dot {
                    cx: pitch * (f64::from(i) + 0.5),
                    cy: -r,
                    r,
                })
                .collect();
            (pitch * f64::from(n), 2.0 * r, dots)
        },
        "\u{23de}" | "\u{23df}" => {
            let w = width.max(0.4 * s);
            let h = 0.28 * s;
            let q = (0.15 * s).min(w / 4.0);
            let m = -h / 2.0;
            let segs = vec![
                Move(0.0, 0.0),
                Quad(0.0, m, q, m),
                Line(w / 2.0 - q, m),
                Quad(w / 2.0, m, w / 2.0, -h),
                Quad(w / 2.0, m, w / 2.0 + q, m),
                Line(w - q, m),
                Quad(w, m, w, 0.0),
            ];
            (w, h, vec![path(segs, stroke)])
        },
        "\u{23b4}" | "\u{23b5}" => {
            let w = width.max(0.3 * s);
            let h = 0.15 * s;
            let segs = vec![Move(0.0, 0.0), Line(0.0, -h), Line(w, -h), Line(w, 0.0)];
            (w, h, vec![path(segs, stroke)])
        },
        "\u{23dc}" | "\u{23dd}" | "\u{2322}" | "\u{2323}" => {
            let w = width.max(0.3 * s);
            let h = 0.18 * s;
            let segs = vec![
                Move(0.0, 0.0),
                Cubic(0.2 * w, -1.33 * h, 0.8 * w, -1.33 * h, w, 0.0),
            ];
            (w, h, vec![path(segs, stroke)])
        },
        "\u{301}" | "\u{b4}" | "\u{300}" | "`" => {
            let (w, h) = (0.3 * s, 0.2 * s);
            let lean = if matches!(mark, "\u{301}" | "\u{b4}") {
                1.0
            } else {
                -1.0
            };
            let line = Elem::Line {
                x1: w / 2.0 - lean * 0.04 * s,
                y1: 0.0,
                x2: w / 2.0 + lean * 0.08 * s,
                y2: -h,
                stroke,
            };
            (w, h, vec![line])
        },
        "\u{306}" | "\u{2d8}" => {
            let (w, h) = (0.3 * s, 0.15 * s);
            let segs = vec![Move(0.02 * s, -h), Quad(w / 2.0, 0.6 * h, w - 0.02 * s, -h)];
            (w, h, vec![path(segs, stroke)])
        },
        "\u{30a}" | "\u{2da}" => {
            let r = 0.07 * s;
            let ring = Elem::Ring {
                cx: 0.15 * s,
                cy: -r,
                r,
                stroke,
            };
            (0.3 * s, 2.0 * r, vec![ring])
        },
        _ => return None,
    };
    // The stroke extends half its width past each point.
    let mut shape = LayoutBox {
        width: w,
        ascent: h + stroke,
        descent: 0.0,
        elems: Vec::new(),
    };
    shape.put(
        LayoutBox {
            elems,
            ..LayoutBox::default()
        },
        0.0,
        -stroke / 2.0,
    );
    Some(shape)
}

/// The radical sign for a body of `width` with the vinculum centred on
/// `top` and the foot on `bottom`. The box starts at the sign and ends at
/// the end of the vinculum. `sign` is the width of the sign itself.
pub(super) fn radical(sign: f64, width: f64, top: f64, bottom: f64, s: f64) -> Elem {
    use Seg::{Line, Move};
    let tick = bottom - 0.4 * (bottom - top);
    path(
        vec![
            Move(0.08 * sign, tick + 0.06 * s),
            Line(0.25 * sign, tick),
            Line(0.55 * sign, bottom),
            Line(sign, top),
            Line(sign + width, top),
        ],
        rule(s),
    )
}

/// The sign of a horizontal arrow over `width`, for `\xrightarrow`.
pub(super) fn arrow(width: f64, right: bool, s: f64) -> LayoutBox {
    let mark = if right { "\u{2192}" } else { "\u{2190}" };
    let mut shape = accent(mark, width, s).unwrap_or_default();
    // Centre the arrow on the math axis.
    let lift = 0.25 * s - shape.ascent / 2.0;
    let elems = std::mem::take(&mut shape.elems);
    let ascent = shape.ascent + lift;
    let mut out = LayoutBox {
        width: shape.width,
        ascent,
        descent: (-lift).max(0.0),
        elems: Vec::new(),
    };
    out.put(
        LayoutBox {
            elems,
            ..LayoutBox::default()
        },
        0.0,
        -lift,
    );
    out
}
