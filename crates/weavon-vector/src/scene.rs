//! Pure-Rust 2D vector scene intermediate representation.
//!
//! Coordinates follow SVG convention: X grows rightward, Y grows downward, and
//! `(0, 0)` is the top-left corner of the viewport.

use std::sync::Arc;

/// A 2D affine transformation matrix `[a, b, c, d, e, f]`.
///
/// Represents the 3×3 matrix:
/// ```text
/// | a  c  e |
/// | b  d  f |
/// | 0  0  1 |
/// ```
/// Mapping `(x, y)` to `(a*x + c*y + e, b*x + d*y + f)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform(pub [f64; 6]);

impl Default for Transform {
    fn default() -> Self {
        Self::identity()
    }
}

impl Transform {
    /// Returns the identity transformation.
    #[must_use]
    pub const fn identity() -> Self {
        Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }

    /// Returns `true` if all matrix entries are finite.
    #[must_use]
    pub fn is_finite(self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }

    /// Returns `true` if this matrix is close to the identity transform.
    #[must_use]
    pub fn is_identity(self) -> bool {
        let [a, b, c, d, e, f] = self.0;
        (a - 1.0).abs() <= 1e-12
            && b.abs() <= 1e-12
            && c.abs() <= 1e-12
            && (d - 1.0).abs() <= 1e-12
            && e.abs() <= 1e-12
            && f.abs() <= 1e-12
    }

    /// Composes `self * rhs` (applying `rhs` first, then `self`).
    #[must_use]
    pub fn multiply(self, rhs: Self) -> Self {
        let [a1, b1, c1, d1, e1, f1] = self.0;
        let [a2, b2, c2, d2, e2, f2] = rhs.0;
        Self([
            a1 * a2 + c1 * b2,
            b1 * a2 + d1 * b2,
            a1 * c2 + c1 * d2,
            b1 * c2 + d1 * d2,
            a1 * e2 + c1 * f2 + e1,
            b1 * e2 + d1 * f2 + f1,
        ])
    }

    /// Returns a translation matrix by `(tx, ty)`.
    #[must_use]
    pub const fn translate(tx: f64, ty: f64) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, tx, ty])
    }

    /// Returns a scaling matrix by `(sx, sy)`.
    #[must_use]
    pub const fn scale(sx: f64, sy: f64) -> Self {
        Self([sx, 0.0, 0.0, sy, 0.0, 0.0])
    }

    /// Returns a rotation matrix by `angle_rad` radians (clockwise in Y-down space).
    #[must_use]
    pub fn rotate(angle_rad: f64) -> Self {
        let (s, c) = angle_rad.sin_cos();
        Self([c, s, -s, c, 0.0, 0.0])
    }

    /// Returns a rotation matrix by `angle_rad` radians around `(cx, cy)`.
    #[must_use]
    pub fn rotate_around(angle_rad: f64, cx: f64, cy: f64) -> Self {
        Self::translate(cx, cy)
            .multiply(Self::rotate(angle_rad))
            .multiply(Self::translate(-cx, -cy))
    }

    /// Returns a horizontal skew matrix by `angle_rad` radians.
    #[must_use]
    pub fn skew_x(angle_rad: f64) -> Self {
        Self([1.0, 0.0, angle_rad.tan(), 1.0, 0.0, 0.0])
    }

    /// Returns a vertical skew matrix by `angle_rad` radians.
    #[must_use]
    pub fn skew_y(angle_rad: f64) -> Self {
        Self([1.0, angle_rad.tan(), 0.0, 1.0, 0.0, 0.0])
    }

    /// Applies this transform to point `(x, y)`.
    #[must_use]
    pub fn apply(self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// Returns the inverse transform, or `None` if the matrix is singular.
    #[must_use]
    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() <= 1e-18 {
            return None;
        }
        let inv = 1.0 / det;
        let ia = d * inv;
        let ib = -b * inv;
        let ic = -c * inv;
        let id = a * inv;
        let ie = -(ia * e + ic * f);
        let if_ = -(ib * e + id * f);
        let out = Self([ia, ib, ic, id, ie, if_]);
        out.is_finite().then_some(out)
    }
}

/// An 8-bit-per-channel straight RGBA color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
    /// Alpha channel (`0..=255`, where `255` is fully opaque).
    pub a: u8,
}

impl Default for Color {
    fn default() -> Self {
        Self::BLACK
    }
}

impl Color {
    /// Opaque black (`#000000ff`).
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    /// Opaque white (`#ffffffff`).
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    /// Fully transparent black (`#00000000`).
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);

    /// Creates an opaque RGB color.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Creates an RGBA color.
    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Scales this color's alpha channel by `opacity` clamped to `[0.0, 1.0]`.
    #[must_use]
    pub fn with_opacity(self, opacity: f64) -> Self {
        let factor = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let a = (f64::from(self.a) * factor).round().clamp(0.0, 255.0) as u8;
        Self { a, ..self }
    }

    /// Parses a CSS/SVG color string (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`,
    /// `rgb(...)`, `rgba(...)`, `hsl(...)`, `hsla(...)`, `transparent`, or CSS
    /// named colors).
    #[must_use]
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(hex) = trimmed.strip_prefix('#') {
            return parse_hex_color(hex);
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == "transparent" {
            return Some(Self::TRANSPARENT);
        }
        if let Some(args) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
            return parse_rgb_func(args);
        }
        if let Some(args) = lower
            .strip_prefix("rgba(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return parse_rgb_func(args);
        }
        if let Some(args) = lower.strip_prefix("hsl(").and_then(|s| s.strip_suffix(')')) {
            return parse_hsl_func(args);
        }
        if let Some(args) = lower
            .strip_prefix("hsla(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return parse_hsl_func(args);
        }
        named_css_color(&lower)
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_byte(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let b = hex.as_bytes();
    match b.len() {
        3 => {
            let r = hex_nibble(b[0])?;
            let g = hex_nibble(b[1])?;
            let bl = hex_nibble(b[2])?;
            Some(Color::rgb(r * 17, g * 17, bl * 17))
        }
        4 => {
            let r = hex_nibble(b[0])?;
            let g = hex_nibble(b[1])?;
            let bl = hex_nibble(b[2])?;
            let a = hex_nibble(b[3])?;
            Some(Color::rgba(r * 17, g * 17, bl * 17, a * 17))
        }
        6 => Some(Color::rgb(
            hex_byte(b[0], b[1])?,
            hex_byte(b[2], b[3])?,
            hex_byte(b[4], b[5])?,
        )),
        8 => Some(Color::rgba(
            hex_byte(b[0], b[1])?,
            hex_byte(b[2], b[3])?,
            hex_byte(b[4], b[5])?,
            hex_byte(b[6], b[7])?,
        )),
        _ => None,
    }
}

fn split_func_args(args: &str) -> Vec<&str> {
    args.split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_channel_u8(token: &str) -> Option<u8> {
    if let Some(pct) = token.strip_suffix('%') {
        let v: f64 = pct.parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        Some((v * 255.0 / 100.0).round().clamp(0.0, 255.0) as u8)
    } else {
        let v: f64 = token.parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        Some(v.round().clamp(0.0, 255.0) as u8)
    }
}

fn parse_alpha_u8(token: &str) -> Option<u8> {
    let frac = if let Some(pct) = token.strip_suffix('%') {
        pct.parse::<f64>().ok()? / 100.0
    } else {
        token.parse::<f64>().ok()?
    };
    if !frac.is_finite() {
        return None;
    }
    Some((frac.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn parse_rgb_func(args: &str) -> Option<Color> {
    let parts = split_func_args(args);
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let r = parse_channel_u8(parts[0])?;
    let g = parse_channel_u8(parts[1])?;
    let b = parse_channel_u8(parts[2])?;
    let a = if let Some(alpha) = parts.get(3) {
        parse_alpha_u8(alpha)?
    } else {
        255
    };
    Some(Color::rgba(r, g, b, a))
}

fn parse_hsl_func(args: &str) -> Option<Color> {
    let parts = split_func_args(args);
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let h_str = parts[0].strip_suffix("deg").unwrap_or(parts[0]);
    let h: f64 = h_str.parse().ok()?;
    let s: f64 = parts[1].strip_suffix('%')?.parse().ok()?;
    let l: f64 = parts[2].strip_suffix('%')?.parse().ok()?;
    if !h.is_finite() || !s.is_finite() || !l.is_finite() {
        return None;
    }
    let a = if let Some(alpha) = parts.get(3) {
        parse_alpha_u8(alpha)?
    } else {
        255
    };
    let h = ((h % 360.0) + 360.0) % 360.0 / 360.0;
    let s = (s / 100.0).clamp(0.0, 1.0);
    let l = (l / 100.0).clamp(0.0, 1.0);
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |mut t: f64| -> u8 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        let c = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (c * 255.0).round().clamp(0.0, 255.0) as u8
    };
    Some(Color::rgba(
        hue_to_rgb(h + 1.0 / 3.0),
        hue_to_rgb(h),
        hue_to_rgb(h - 1.0 / 3.0),
        a,
    ))
}

fn rgb_hex(packed: u32) -> Color {
    Color::rgb(
        ((packed >> 16) & 0xFF) as u8,
        ((packed >> 8) & 0xFF) as u8,
        (packed & 0xFF) as u8,
    )
}

/// Resolves standard SVG / CSS3 named colors (lowercase input).
fn named_css_color(name: &str) -> Option<Color> {
    let hex: u32 = match name {
        // Neutrals and grays
        "black" => 0x000000,
        "white" => 0xFFFFFF,
        "gray" | "grey" => 0x808080,
        "silver" => 0xC0C0C0,
        "darkgray" | "darkgrey" => 0xA9A9A9,
        "dimgray" | "dimgrey" => 0x696969,
        "lightgray" | "lightgrey" => 0xD3D3D3,
        "gainsboro" => 0xDCDCDC,
        "whitesmoke" => 0xF5F5F5,
        "snow" => 0xFFFAFA,
        "ghostwhite" => 0xF8F8FF,
        "floralwhite" => 0xFFFAF0,
        "ivory" => 0xFFFFF0,
        "linen" => 0xFAF0E6,
        "oldlace" => 0xFDF5E6,
        "seashell" => 0xFFF5EE,
        "mintcream" => 0xF5FFFA,
        "azure" => 0xF0FFFF,
        "aliceblue" => 0xF0F8FF,
        "honeydew" => 0xF0FFF0,
        "lavenderblush" => 0xFFF0F5,
        "mistyrose" => 0xFFE4E1,
        "slategray" | "slategrey" => 0x708090,
        "lightslategray" | "lightslategrey" => 0x778899,
        "darkslategray" | "darkslategrey" => 0x2F4F4F,
        // Reds and pinks
        "red" => 0xFF0000,
        "darkred" => 0x8B0000,
        "maroon" => 0x800000,
        "firebrick" => 0xB22222,
        "crimson" => 0xDC143C,
        "indianred" => 0xCD5C5C,
        "lightcoral" => 0xF08080,
        "salmon" => 0xFA8072,
        "darksalmon" => 0xE9967A,
        "lightsalmon" => 0xFFA07A,
        "coral" => 0xFF7F50,
        "tomato" => 0xFF6347,
        "orangered" => 0xFF4500,
        "pink" => 0xFFC0CB,
        "lightpink" => 0xFFB6C1,
        "hotpink" => 0xFF69B4,
        "deeppink" => 0xFF1493,
        "palevioletred" => 0xDB7093,
        "mediumvioletred" => 0xC71585,
        // Oranges, yellows, and warm creams
        "orange" => 0xFFA500,
        "darkorange" => 0xFF8C00,
        "gold" => 0xFFD700,
        "yellow" => 0xFFFF00,
        "lightyellow" => 0xFFFFE0,
        "lemonchiffon" => 0xFFFACD,
        "lightgoldenrodyellow" => 0xFAFAD2,
        "papayawhip" => 0xFFEFD5,
        "moccasin" => 0xFFE4B5,
        "peachpuff" => 0xFFDAB9,
        "palegoldenrod" => 0xEEE8AA,
        "khaki" => 0xF0E68C,
        "darkkhaki" => 0xBDB76B,
        "cornsilk" => 0xFFF8DC,
        "blanchedalmond" => 0xFFEBCD,
        "bisque" => 0xFFE4C4,
        "navajowhite" => 0xFFDEAD,
        "wheat" => 0xF5DEB3,
        "antiquewhite" => 0xFAEBD7,
        "beige" => 0xF5F5DC,
        // Browns and earth tones
        "brown" => 0xA52A2A,
        "saddlebrown" => 0x8B4513,
        "sienna" => 0xA0522D,
        "chocolate" => 0xD2691E,
        "peru" => 0xCD853F,
        "sandybrown" => 0xF4A460,
        "burlywood" => 0xDEB887,
        "tan" => 0xD2B48C,
        "rosybrown" => 0xBC8F8F,
        "goldenrod" => 0xDAA520,
        "darkgoldenrod" => 0xB8860B,
        // Greens
        "green" => 0x008000,
        "lime" => 0x00FF00,
        "limegreen" => 0x32CD32,
        "darkgreen" => 0x006400,
        "forestgreen" => 0x228B22,
        "seagreen" => 0x2E8B57,
        "mediumseagreen" => 0x3CB371,
        "darkseagreen" => 0x8FBC8F,
        "lightgreen" => 0x90EE90,
        "palegreen" => 0x98FB98,
        "springgreen" => 0x00FF7F,
        "mediumspringgreen" => 0x00FA9A,
        "lawngreen" => 0x7CFC00,
        "chartreuse" => 0x7FFF00,
        "greenyellow" => 0xADFF2F,
        "yellowgreen" => 0x9ACD32,
        "olivedrab" => 0x6B8E23,
        "olive" => 0x808000,
        "darkolivegreen" => 0x556B2F,
        // Cyans, teals, and blues
        "cyan" | "aqua" => 0x00FFFF,
        "lightcyan" => 0xE0FFFF,
        "paleturquoise" => 0xAFEEEE,
        "aquamarine" => 0x7FFFD4,
        "turquoise" => 0x40E0D0,
        "mediumturquoise" => 0x48D1CC,
        "darkturquoise" => 0x00CED1,
        "mediumaquamarine" => 0x66CDAA,
        "lightseagreen" => 0x20B2AA,
        "cadetblue" => 0x5F9EA0,
        "darkcyan" => 0x008B8B,
        "teal" => 0x008080,
        "blue" => 0x0000FF,
        "mediumblue" => 0x0000CD,
        "darkblue" => 0x00008B,
        "navy" => 0x000080,
        "midnightblue" => 0x191970,
        "royalblue" => 0x4169E1,
        "cornflowerblue" => 0x6495ED,
        "dodgerblue" => 0x1E90FF,
        "deepskyblue" => 0x00BFFF,
        "skyblue" => 0x87CEEB,
        "lightskyblue" => 0x87CEFA,
        "steelblue" => 0x4682B4,
        "lightsteelblue" => 0xB0C4DE,
        "lightblue" => 0xADD8E6,
        "powderblue" => 0xB0E0E6,
        // Purples and magentas
        "purple" => 0x800080,
        "indigo" => 0x4B0082,
        "rebeccapurple" => 0x663399,
        "blueviolet" => 0x8A2BE2,
        "darkviolet" => 0x9400D3,
        "darkorchid" => 0x9932CC,
        "darkmagenta" => 0x8B008B,
        "mediumorchid" => 0xBA55D3,
        "mediumpurple" => 0x9370DB,
        "slateblue" => 0x6A5ACD,
        "darkslateblue" => 0x483D8B,
        "mediumslateblue" => 0x7B68EE,
        "magenta" | "fuchsia" => 0xFF00FF,
        "orchid" => 0xDA70D6,
        "violet" => 0xEE82EE,
        "plum" => 0xDDA0DD,
        "thistle" => 0xD8BFD8,
        "lavender" => 0xE6E6FA,
        _ => return None,
    };
    Some(rgb_hex(hex))
}

/// Coordinate system for gradient geometry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GradientUnits {
    /// Coordinates are relative to the painted shape's bounding box (`[0, 1]`).
    #[default]
    ObjectBoundingBox,
    /// Coordinates are in the painted element's local user coordinate space.
    UserSpaceOnUse,
}

/// Behavior of a gradient outside its `[0, 1]` stop range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpreadMethod {
    /// Extend the first and last stop colors indefinitely.
    #[default]
    Pad,
    /// Mirror the gradient pattern repeatedly outside `[0, 1]`.
    Reflect,
    /// Repeat the gradient pattern periodically outside `[0, 1]`.
    Repeat,
}

/// A single color stop in a gradient.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    /// Stop position in `[0.0, 1.0]`.
    pub offset: f64,
    /// Stop color (already combined with `stop-opacity`).
    pub color: Color,
}

/// A linear color gradient.
#[derive(Clone, Debug, PartialEq)]
pub struct LinearGradient {
    /// Start point X.
    pub x1: f64,
    /// Start point Y.
    pub y1: f64,
    /// End point X.
    pub x2: f64,
    /// End point Y.
    pub y2: f64,
    /// Coordinate space for `(x1, y1)` and `(x2, y2)`.
    pub units: GradientUnits,
    /// Spread behavior outside `[0, 1]`.
    pub spread: SpreadMethod,
    /// Additional gradient transform (`gradientTransform`).
    pub transform: Transform,
    /// Ordered color stops.
    pub stops: Vec<GradientStop>,
}

/// A radial color gradient.
#[derive(Clone, Debug, PartialEq)]
pub struct RadialGradient {
    /// Outer circle center X.
    pub cx: f64,
    /// Outer circle center Y.
    pub cy: f64,
    /// Outer circle radius.
    pub r: f64,
    /// Focal point X.
    pub fx: f64,
    /// Focal point Y.
    pub fy: f64,
    /// Coordinate space for center, radius, and focal point.
    pub units: GradientUnits,
    /// Spread behavior outside `[0, 1]`.
    pub spread: SpreadMethod,
    /// Additional gradient transform (`gradientTransform`).
    pub transform: Transform,
    /// Ordered color stops.
    pub stops: Vec<GradientStop>,
}

/// Interpolates a color at parameter `t` from gradient `stops` using `spread`.
#[must_use]
pub fn sample_gradient_stops(stops: &[GradientStop], t: f64, spread: SpreadMethod) -> Color {
    let Some(first) = stops.first() else {
        return Color::TRANSPARENT;
    };
    let Some(last) = stops.last() else {
        return first.color;
    };
    if stops.len() == 1 || !t.is_finite() {
        return first.color;
    }
    let u = match spread {
        SpreadMethod::Pad => t,
        SpreadMethod::Repeat => t.rem_euclid(1.0),
        SpreadMethod::Reflect => {
            let p = t.rem_euclid(2.0);
            if p <= 1.0 { p } else { 2.0 - p }
        }
    };
    if u < first.offset {
        return first.color;
    }
    if u >= last.offset {
        return last.color;
    }
    let idx = stops.partition_point(|s| s.offset <= u);
    if idx == 0 {
        return first.color;
    }
    let Some(&b) = stops.get(idx) else {
        return last.color;
    };
    let a = stops[idx - 1];
    let span = b.offset - a.offset;
    if !span.is_finite() || span <= 0.0 {
        return b.color;
    }
    let f = ((u - a.offset) / span).clamp(0.0, 1.0);
    let lerp = |c0: u8, c1: u8| -> u8 {
        (f64::from(c0) + (f64::from(c1) - f64::from(c0)) * f)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::rgba(
        lerp(a.color.r, b.color.r),
        lerp(a.color.g, b.color.g),
        lerp(a.color.b, b.color.b),
        lerp(a.color.a, b.color.a),
    )
}

/// Paint source for fills and strokes.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// Uniform solid RGBA color.
    Solid(Color),
    /// Linear color gradient.
    LinearGradient(LinearGradient),
    /// Radial color gradient.
    RadialGradient(RadialGradient),
}

/// A single segment in a 2D vector path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathSeg {
    /// Begins a new subpath at `(x, y)`.
    MoveTo(f64, f64),
    /// Draws a straight segment to `(x, y)`.
    LineTo(f64, f64),
    /// Draws a quadratic Bézier curve with control point `(x1, y1)` to `(x, y)`.
    QuadTo(f64, f64, f64, f64),
    /// Draws a cubic Bézier curve with control points `(x1, y1)` and `(x2, y2)` to `(x, y)`.
    CubicTo(f64, f64, f64, f64, f64, f64),
    /// Closes the current subpath back to its start point.
    Close,
}

/// Winding rule for path fills and clip masks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillRule {
    /// Non-zero winding rule (`nonzero`).
    #[default]
    NonZero,
    /// Even-odd parity rule (`evenodd`).
    EvenOdd,
}

/// Shape of open subpath endpoints when stroking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineCap {
    /// Flat cap flush with the endpoint.
    #[default]
    Butt,
    /// Semicircular cap extending by half the stroke width.
    Round,
    /// Rectangular cap extending by half the stroke width.
    Square,
}

/// Shape of vertices joining consecutive stroked segments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineJoin {
    /// Sharp corner extended up to `miter_limit`, then falling back to bevel.
    #[default]
    Miter,
    /// Circular arc join.
    Round,
    /// Flat beveled join.
    Bevel,
}

/// Stroke style parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    /// Paint applied to the stroke.
    pub paint: Paint,
    /// Stroke width in local user units.
    pub width: f64,
    /// Cap style for open endpoints.
    pub cap: LineCap,
    /// Join style for path corners.
    pub join: LineJoin,
    /// Maximum ratio of miter length to stroke width before bevel fallback.
    pub miter_limit: f64,
    /// Alternating dash/gap lengths (empty means solid line).
    pub dash_array: Vec<f64>,
    /// Starting offset into `dash_array`.
    pub dash_offset: f64,
    /// Additional stroke opacity multiplier in `[0.0, 1.0]`.
    pub opacity: f64,
}

impl Default for Stroke {
    fn default() -> Self {
        Self {
            paint: Paint::Solid(Color::BLACK),
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter_limit: 4.0,
            dash_array: Vec::new(),
            dash_offset: 0.0,
            opacity: 1.0,
        }
    }
}

/// Fill style parameters.
#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    /// Paint applied to the fill.
    pub paint: Paint,
    /// Fill winding rule.
    pub rule: FillRule,
    /// Additional fill opacity multiplier in `[0.0, 1.0]`.
    pub opacity: f64,
}

impl Default for Fill {
    fn default() -> Self {
        Self {
            paint: Paint::Solid(Color::BLACK),
            rule: FillRule::NonZero,
            opacity: 1.0,
        }
    }
}

/// A clipping region made of one or more vector paths.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipPath {
    /// Clipping subpaths paired with their fill rules, shared across items.
    pub paths: Arc<[(Vec<PathSeg>, FillRule)]>,
    /// Transform applied to the clipping geometry (in scene user space).
    pub transform: Transform,
}

/// Horizontal text alignment relative to `TextItem::x`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAnchor {
    /// Left-aligned at `x`.
    #[default]
    Start,
    /// Centered horizontally on `x`.
    Middle,
    /// Right-aligned at `x`.
    End,
}

/// A positioned text run inside a [`Scene`].
#[derive(Clone, Debug, PartialEq)]
pub struct TextItem {
    /// UTF-8 text content.
    pub text: String,
    /// Anchor X position in local coordinates.
    pub x: f64,
    /// Baseline Y position in local coordinates (Y grows downward).
    pub y: f64,
    /// Font family list (for example `"sans-serif"`).
    pub font_family: String,
    /// Font size in local user units.
    pub font_size: f64,
    /// Whether bold weight is requested.
    pub bold: bool,
    /// Whether italic style is requested.
    pub italic: bool,
    /// Horizontal anchor alignment.
    pub anchor: TextAnchor,
    /// Optional fill style for the text glyphs.
    pub fill: Option<Fill>,
    /// Optional stroke style for the text glyph outlines.
    pub stroke: Option<Stroke>,
    /// Local-to-scene transform.
    pub transform: Transform,
}

/// A single drawable element in a [`Scene`].
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A vector path with optional fill, optional stroke, transform, clip, and opacity.
    Path {
        /// Path segments in local coordinates.
        segs: Vec<PathSeg>,
        /// Optional interior fill.
        fill: Option<Fill>,
        /// Optional outline stroke.
        stroke: Option<Stroke>,
        /// Local-to-scene affine transform.
        transform: Transform,
        /// Optional stack of clipping regions (shared via `Arc` to avoid per-child cloning).
        clip: Option<Arc<[ClipPath]>>,
        /// Group/element opacity multiplier in `[0.0, 1.0]`.
        opacity: f64,
    },
    /// A positioned text item.
    Text(TextItem),
    /// An embedded RGBA raster image.
    Image {
        /// Destination top-left X coordinate.
        x: f64,
        /// Destination top-left Y coordinate.
        y: f64,
        /// Destination width in user units.
        width: f64,
        /// Destination height in user units.
        height: f64,
        /// Pixel width of `rgba`.
        rgba_width: u32,
        /// Pixel height of `rgba`.
        rgba_height: u32,
        /// Straight RGBA pixel buffer (`rgba_width * rgba_height * 4` bytes).
        rgba: Vec<u8>,
        /// Local-to-scene affine transform.
        transform: Transform,
        /// Opacity multiplier in `[0.0, 1.0]`.
        opacity: f64,
    },
}

/// A complete 2D vector graphic scene ready for PDF emission or rasterization.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// Viewport width in user units (CSS pixels).
    pub width: f64,
    /// Viewport height in user units (CSS pixels).
    pub height: f64,
    /// Optional `[min_x, min_y, width, height]` viewBox mapping into `[0..width, 0..height]`.
    pub view_box: Option<[f64; 4]>,
    /// Drawable items in painter's (back-to-front) order.
    pub items: Vec<Item>,
}

impl Scene {
    /// Returns the affine transform mapping `view_box` into `[0..width, 0..height]`
    /// using SVG's default `xMidYMid meet` aspect-ratio preservation.
    ///
    /// Returns [`Transform::identity`] when `view_box` is `None` or degenerate.
    #[must_use]
    pub fn view_box_transform(&self) -> Transform {
        let Some([vx, vy, vw, vh]) = self.view_box else {
            return Transform::identity();
        };
        if !(vw.is_finite()
            && vh.is_finite()
            && vx.is_finite()
            && vy.is_finite()
            && vw > 0.0
            && vh > 0.0
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0)
        {
            return Transform::identity();
        }
        let sx = self.width / vw;
        let sy = self.height / vh;
        let s = sx.min(sy);
        let tx = (self.width - vw * s) * 0.5 - vx * s;
        let ty = (self.height - vh * s) * 0.5 - vy * s;
        Transform([s, 0.0, 0.0, s, tx, ty])
    }
}

/// Computes the axis-aligned bounding box `[min_x, min_y, max_x, max_y]` of a path.
pub(crate) fn path_bounds(segs: &[PathSeg]) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut include = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    };
    for &seg in segs {
        match seg {
            PathSeg::MoveTo(x, y) | PathSeg::LineTo(x, y) => include(x, y),
            PathSeg::QuadTo(x1, y1, x, y) => {
                include(x1, y1);
                include(x, y);
            }
            PathSeg::CubicTo(x1, y1, x2, y2, x, y) => {
                include(x1, y1);
                include(x2, y2);
                include(x, y);
            }
            PathSeg::Close => {}
        }
    }
    if min_x.is_finite() && min_y.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}
