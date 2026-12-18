//! A small SVG builder with a bounding box, text metrics and XML escapes.
//!
//! Each shape updates the bounding box, so the `viewBox` of the result
//! holds each shape. The numbers have at most one decimal place, so the
//! output bytes are the same on each platform.

mod text;

use crate::util::{cat3, push_parts, push_u64};
use weavon_ast::slicing::SliceExt as _;

pub(crate) use text::{label_lines, label_size, text_width};

use super::theme::Theme;

/// The font size of the text, in pixels.
pub(crate) const FONT_SIZE: f64 = 14.0;
/// The height of one line of text, in pixels.
pub(crate) const LINE_HEIGHT: f64 = 18.0;
/// The space around the drawing, in pixels.
const MARGIN: f64 = 16.0;
/// The largest width and height of a drawing, in pixels.
const MAX_CANVAS: f64 = 16_384.0;
/// The font size of a diagram title, in pixels.
const TITLE_FONT: f64 = 16.0;
/// The distance from the top of the content to the middle of a diagram
/// title, in pixels.
const TITLE_GAP: f64 = 12.0;

#[derive(Clone, Copy, Default)]
pub(crate) struct Paint<'a> {
    pub(crate) stroke: Option<&'a str>,
    pub(crate) stroke_width: Option<&'a str>,
    pub(crate) dasharray: Option<&'a str>,
    pub(crate) opacity: Option<&'a str>,
}

impl Paint<'_> {
    fn push(&self, out: &mut String, default_stroke: &str) {
        push_attr_str(out, "stroke", self.stroke.unwrap_or(default_stroke));
        if let Some(width) = self.stroke_width {
            push_attr_str(out, "stroke-width", width);
        }
        if let Some(dasharray) = self.dasharray {
            push_attr_str(out, "stroke-dasharray", dasharray);
        }
        if let Some(opacity) = self.opacity {
            push_attr_str(out, "opacity", opacity);
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TextPaint<'a> {
    pub(crate) fill: Option<&'a str>,
    pub(crate) font_size: Option<f64>,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) opacity: Option<&'a str>,
}

/// Appends XML-escaped text (including braces for MDX safety) without `core::fmt`.
#[inline(never)]
pub(crate) fn push_esc(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '{' => out.push_str("&#123;"),
            '}' => out.push_str("&#125;"),
            c if (c.is_control() && c != '\t') || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => out.push(c),
        }
    }
}

/// Escapes text for XML content and attribute values. The braces get
/// character references too, so MDX does not read them as expressions.
#[cfg(test)]
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    push_esc(&mut out, text);
    out
}

/// Appends a number with at most one decimal place (`12`, `12.5`, `-3`, non-finite -> `0`).
#[inline(never)]
pub(crate) fn push_num(out: &mut String, value: f64) {
    if !value.is_finite() {
        out.push('0');
        return;
    }
    let tenths = (value * 10.0).round();
    if tenths == 0.0 || !tenths.is_finite() {
        out.push('0');
        return;
    }
    let scaled = tenths as i64;
    if scaled < 0 {
        out.push('-');
    }
    let abs = scaled.unsigned_abs();
    push_u64(out, abs / 10);
    let frac = (abs % 10) as u8;
    if frac != 0 {
        out.push('.');
        out.push(char::from(b'0' + frac));
    }
}

/// Appends ` {name}="{val}"` for a numeric attribute.
#[inline(never)]
pub(crate) fn push_attr_num(out: &mut String, name: &str, val: f64) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    push_num(out, val);
    out.push('"');
}

/// Appends ` {name}="{val}"` for a string attribute.
#[inline(never)]
pub(crate) fn push_attr_str(out: &mut String, name: &str, val: &str) {
    push_parts(out, &[" ", name, "=\"", val, "\""]);
}

/// Appends the standard `<svg ...>` opening tag. `ink` is the color of text
/// that has no color of its own; `None` keeps the SVG default.
#[inline(never)]
pub(crate) fn push_svg_header(
    out: &mut String,
    vx: f64,
    vy: f64,
    width: f64,
    height: f64,
    label: &str,
    ink: Option<&str>,
) {
    out.push_str("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"");
    push_num(out, vx);
    out.push(' ');
    push_num(out, vy);
    out.push(' ');
    push_num(out, width);
    out.push(' ');
    push_num(out, height);
    out.push('"');
    push_attr_num(out, "width", width);
    push_attr_num(out, "height", height);
    out.push_str(" role=\"img\" aria-label=\"");
    push_esc(out, label);
    out.push_str("\" font-family=\"sans-serif\"");
    push_attr_num(out, "font-size", FONT_SIZE);
    if let Some(ink) = ink {
        push_attr_str(out, "fill", ink);
    }
    out.push_str(">\n");
}

/// Writes a number with at most one decimal place: `12`, `12.5`, `-3`.
/// A value that is not finite gives `0`.
pub(crate) fn num(value: f64) -> String {
    let mut out = String::new();
    push_num(&mut out, value);
    out
}

/// The text anchor of a label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Anchor {
    Start,
    Middle,
    End,
}

/// The line style of a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Stroke {
    #[default]
    Solid,
    Dashed,
    Thick,
}

/// The marker at the end of a path. The identifier of a marker starts
/// with `rd-` and the identifier prefix of the drawing, for example
/// `rd-1a2b3c4d-arrow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Marker {
    /// A filled arrowhead (`rd-{ids}-arrow`).
    Arrow,
    /// An open arrowhead (`rd-{ids}-arrow-open`).
    Open,
    /// A cross (`rd-{ids}-cross`).
    Cross,
    /// A hollow circle (`rd-{ids}-circle`).
    Circle,
    /// A hollow inheritance triangle (`rd-{ids}-inherit`).
    HollowTriangle,
    /// A filled composition diamond (`rd-{ids}-compose`).
    FilledDiamond,
    /// A hollow aggregation diamond (`rd-{ids}-agg`).
    HollowDiamond,
    /// ER cardinality: exactly one (`||`).
    ErOnlyOne,
    /// ER cardinality: zero or one (`o|` / `|o`).
    ErZeroOrOne,
    /// ER cardinality: one or many (`|{` / `}|`).
    ErOneOrMany,
    /// ER cardinality: zero or many (`o{` / `}o`).
    ErZeroOrMany,
}

impl Marker {
    const COUNT: usize = 11;

    fn name(self) -> &'static str {
        match self {
            Marker::Arrow => "arrow",
            Marker::Open => "arrow-open",
            Marker::Cross => "cross",
            Marker::Circle => "circle",
            Marker::HollowTriangle => "inherit",
            Marker::FilledDiamond => "compose",
            Marker::HollowDiamond => "agg",
            Marker::ErOnlyOne => "er-one",
            Marker::ErZeroOrOne => "er-zero-one",
            Marker::ErOneOrMany => "er-one-many",
            Marker::ErZeroOrMany => "er-zero-many",
        }
    }
}

/// An SVG drawing in progress.
pub(crate) struct Svg {
    body: String,
    min: (f64, f64),
    max: (f64, f64),
    markers: [bool; Marker::COUNT],
    /// The identifier prefix of the drawing.
    ids: String,
    /// The colors of the drawing.
    theme: Theme,
}

impl Svg {
    /// Starts a drawing. `ids` is the identifier prefix of its markers and
    /// `theme` gives its colors.
    pub(crate) fn new(ids: &str, theme: Theme) -> Svg {
        Svg {
            body: String::new(),
            min: (f64::INFINITY, f64::INFINITY),
            max: (f64::NEG_INFINITY, f64::NEG_INFINITY),
            markers: [false; Marker::COUNT],
            ids: ids.to_owned(),
            theme,
        }
    }

    /// Returns the colors of the drawing.
    pub(crate) fn theme(&self) -> Theme {
        self.theme
    }

    fn marker_id(&self, marker: Marker) -> String {
        cat3("rd-", &self.ids, &cat3("-", marker.name(), ""))
    }

    fn include(&mut self, x: f64, y: f64) {
        self.min = (self.min.0.min(x), self.min.1.min(y));
        self.max = (self.max.0.max(x), self.max.1.max(y));
    }

    fn include_box(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.include(x, y);
        self.include(x + width, y + height);
    }

    /// Adds a rectangle. `dashed` gives a dashed border.
    #[allow(
        clippy::too_many_arguments,
        reason = "each rectangle attribute is a separate argument"
    )]
    pub(crate) fn rect(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        radius: f64,
        fill: &str,
        dashed: bool,
    ) {
        self.rect_styled(x, y, width, height, radius, fill, self.theme.ink, dashed);
    }

    /// Adds a rectangle with custom stroke and fill.
    #[allow(
        clippy::too_many_arguments,
        reason = "each rectangle attribute is a separate argument"
    )]
    #[inline(never)]
    pub(crate) fn rect_styled(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        radius: f64,
        fill: &str,
        stroke: &str,
        dashed: bool,
    ) {
        self.rect_painted(
            x,
            y,
            width,
            height,
            radius,
            fill,
            Paint {
                stroke: Some(stroke),
                ..Paint::default()
            },
            dashed,
        );
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "each rectangle attribute is a separate argument"
    )]
    #[inline(never)]
    pub(crate) fn rect_painted(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        radius: f64,
        fill: &str,
        paint: Paint<'_>,
        dashed: bool,
    ) {
        self.include_box(x, y, width, height);
        self.body.push_str("<rect");
        push_attr_num(&mut self.body, "x", x);
        push_attr_num(&mut self.body, "y", y);
        push_attr_num(&mut self.body, "width", width);
        push_attr_num(&mut self.body, "height", height);
        if radius > 0.0 {
            push_attr_num(&mut self.body, "rx", radius);
        }
        push_attr_str(&mut self.body, "fill", fill);
        paint.push(&mut self.body, self.theme.ink);
        if dashed && paint.dasharray.is_none() {
            self.body.push_str(" stroke-dasharray=\"4 3\"");
        }
        self.body.push_str("/>\n");
    }

    /// Adds a circle with center `(cx, cy)` and radius `r`.
    #[inline(never)]
    pub(crate) fn circle(&mut self, cx: f64, cy: f64, r: f64, fill: &str, stroke: &str) {
        self.include_box(cx - r, cy - r, 2.0 * r, 2.0 * r);
        self.body.push_str("<circle");
        push_attr_num(&mut self.body, "cx", cx);
        push_attr_num(&mut self.body, "cy", cy);
        push_attr_num(&mut self.body, "r", r);
        push_attr_str(&mut self.body, "fill", fill);
        push_attr_str(&mut self.body, "stroke", stroke);
        self.body.push_str("/>\n");
    }

    /// Adds an ellipse with center `(cx, cy)`.
    #[inline(never)]
    pub(crate) fn ellipse(&mut self, cx: f64, cy: f64, rx: f64, ry: f64, fill: &str) {
        self.ellipse_painted(cx, cy, rx, ry, fill, Paint::default());
    }

    #[inline(never)]
    pub(crate) fn ellipse_painted(
        &mut self,
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
        fill: &str,
        paint: Paint<'_>,
    ) {
        self.include_box(cx - rx, cy - ry, 2.0 * rx, 2.0 * ry);
        self.body.push_str("<ellipse");
        push_attr_num(&mut self.body, "cx", cx);
        push_attr_num(&mut self.body, "cy", cy);
        push_attr_num(&mut self.body, "rx", rx);
        push_attr_num(&mut self.body, "ry", ry);
        push_attr_str(&mut self.body, "fill", fill);
        paint.push(&mut self.body, self.theme.ink);
        self.body.push_str("/>\n");
    }

    /// Adds a closed polygon.
    pub(crate) fn polygon(&mut self, points: &[(f64, f64)], fill: &str) {
        self.polygon_styled(points, fill, self.theme.ink);
    }

    /// Adds a closed polygon with custom stroke color.
    #[inline(never)]
    pub(crate) fn polygon_styled(&mut self, points: &[(f64, f64)], fill: &str, stroke: &str) {
        self.polygon_painted(
            points,
            fill,
            Paint {
                stroke: Some(stroke),
                ..Paint::default()
            },
        );
    }

    #[inline(never)]
    pub(crate) fn polygon_painted(&mut self, points: &[(f64, f64)], fill: &str, paint: Paint<'_>) {
        for &(x, y) in points {
            self.include(x, y);
        }
        self.body.push_str("<polygon points=\"");
        push_point_list(&mut self.body, points);
        self.body.push('"');
        push_attr_str(&mut self.body, "fill", fill);
        paint.push(&mut self.body, self.theme.ink);
        self.body.push_str("/>\n");
    }

    /// Adds a path with SVG path data. `bounds` gives the box that the
    /// path covers.
    pub(crate) fn raw_path(
        &mut self,
        data: &str,
        fill: &str,
        paint: Paint<'_>,
        bounds: (f64, f64, f64, f64),
    ) {
        self.include_box(bounds.0, bounds.1, bounds.2, bounds.3);
        push_parts(
            &mut self.body,
            &["<path d=\"", data, "\" fill=\"", fill, "\""],
        );
        paint.push(&mut self.body, self.theme.ink);
        self.body.push_str("/>\n");
    }

    /// Adds an open polyline with optional markers at the start and the end.
    pub(crate) fn polyline(
        &mut self,
        points: &[(f64, f64)],
        stroke: Stroke,
        start: Option<Marker>,
        end: Option<Marker>,
    ) {
        self.polyline_painted(points, Paint::default(), stroke, start, end);
    }

    pub(crate) fn polyline_painted(
        &mut self,
        points: &[(f64, f64)],
        paint: Paint<'_>,
        stroke: Stroke,
        start: Option<Marker>,
        end: Option<Marker>,
    ) {
        if points.len() < 2 {
            return;
        }
        for &(x, y) in points {
            self.include(x, y);
        }
        self.body.push_str("<path d=\"");
        for (index, &(x, y)) in points.iter().enumerate() {
            if index > 0 {
                self.body.push(' ');
            }
            self.body.push(if index == 0 { 'M' } else { 'L' });
            push_num(&mut self.body, x);
            self.body.push(' ');
            push_num(&mut self.body, y);
        }
        self.body.push_str("\" fill=\"none\"");
        paint.push(&mut self.body, self.theme.ink);
        match stroke {
            Stroke::Solid => {
                if paint.stroke_width.is_none() {
                    self.body.push_str(" stroke-width=\"1.5\"");
                }
            }
            Stroke::Dashed => {
                if paint.stroke_width.is_none() {
                    self.body.push_str(" stroke-width=\"1.5\"");
                }
                if paint.dasharray.is_none() {
                    self.body.push_str(" stroke-dasharray=\"5 4\"");
                }
            }
            Stroke::Thick => {
                if paint.stroke_width.is_none() {
                    self.body.push_str(" stroke-width=\"3\"");
                }
            }
        }
        for (marker, attribute) in [(start, "marker-start"), (end, "marker-end")] {
            if let Some(marker) = marker {
                *self.markers.at_mut(marker as usize) = true;
                let id = self.marker_id(marker);
                push_parts(&mut self.body, &[" ", attribute, "=\"url(#", &id, ")\""]);
            }
        }
        self.body.push_str("/>\n");
    }

    /// Adds a plain line.
    pub(crate) fn line(&mut self, from: (f64, f64), to: (f64, f64), dashed: bool) {
        self.line_styled(from, to, self.theme.ink, dashed);
    }

    /// Adds a line with a custom stroke color.
    #[inline(never)]
    pub(crate) fn line_styled(
        &mut self,
        from: (f64, f64),
        to: (f64, f64),
        stroke: &str,
        dashed: bool,
    ) {
        self.include(from.0, from.1);
        self.include(to.0, to.1);
        self.body.push_str("<line");
        push_attr_num(&mut self.body, "x1", from.0);
        push_attr_num(&mut self.body, "y1", from.1);
        push_attr_num(&mut self.body, "x2", to.0);
        push_attr_num(&mut self.body, "y2", to.1);
        push_attr_str(&mut self.body, "stroke", stroke);
        if dashed {
            self.body.push_str(" stroke-dasharray=\"4 4\"");
        }
        self.body.push_str("/>\n");
    }

    /// Adds text. The lines are centered vertically on `y`. `anchor` tells
    /// whether `x` is the left edge or the middle of each line.
    pub(crate) fn text(&mut self, x: f64, y: f64, lines: &[String], anchor: Anchor, bold: bool) {
        self.text_painted(
            x,
            y,
            lines,
            anchor,
            TextPaint {
                bold,
                ..TextPaint::default()
            },
        );
    }

    pub(crate) fn text_painted(
        &mut self,
        x: f64,
        y: f64,
        lines: &[String],
        anchor: Anchor,
        paint: TextPaint<'_>,
    ) {
        let scale = paint.font_size.map_or(1.0, |size| size / FONT_SIZE);
        let (width, height) = label_size(lines);
        let (width, height) = (width * scale, height * scale);
        let left = match anchor {
            Anchor::Start => x,
            Anchor::Middle => x - width / 2.0,
            Anchor::End => x - width,
        };
        self.include_box(left, y - height / 2.0, width, height);
        let first = y - height / 2.0 + LINE_HEIGHT * scale / 2.0;
        let anchor = match anchor {
            Anchor::Start => "start",
            Anchor::Middle => "middle",
            Anchor::End => "end",
        };
        self.body.push_str("<text");
        push_attr_num(&mut self.body, "x", x);
        push_attr_num(&mut self.body, "y", first);
        push_attr_str(&mut self.body, "text-anchor", anchor);
        self.body.push_str(" dominant-baseline=\"central\"");
        if let Some(size) = paint.font_size {
            push_attr_num(&mut self.body, "font-size", size);
        }
        if let Some(fill) = paint.fill {
            push_attr_str(&mut self.body, "fill", fill);
        }
        if paint.bold {
            self.body.push_str(" font-weight=\"bold\"");
        }
        if paint.italic {
            self.body.push_str(" font-style=\"italic\"");
        }
        if let Some(opacity) = paint.opacity {
            push_attr_str(&mut self.body, "opacity", opacity);
        }
        self.body.push('>');
        if lines.len() <= 1 {
            push_esc(&mut self.body, lines.first().map_or("", String::as_str));
        } else {
            for (index, line) in lines.iter().enumerate() {
                let dy = if index == 0 { 0.0 } else { LINE_HEIGHT * scale };
                self.body.push_str("<tspan");
                push_attr_num(&mut self.body, "x", x);
                push_attr_num(&mut self.body, "dy", dy);
                self.body.push('>');
                push_esc(&mut self.body, line);
                self.body.push_str("</tspan>");
            }
        }
        self.body.push_str("</text>\n");
    }

    /// Adds a single line of text with custom font size, fill and weight/italic.
    #[allow(
        clippy::too_many_arguments,
        reason = "each text attribute is a separate argument"
    )]
    #[inline(never)]
    pub(crate) fn text_styled(
        &mut self,
        x: f64,
        y: f64,
        text: &str,
        anchor: Anchor,
        font_size: f64,
        fill: &str,
        bold: bool,
        italic: bool,
    ) {
        let scale = font_size / FONT_SIZE;
        let width = text_width(text) * scale;
        let height = LINE_HEIGHT * scale;
        let left = match anchor {
            Anchor::Start => x,
            Anchor::Middle => x - width / 2.0,
            Anchor::End => x - width,
        };
        self.include_box(left, y - height / 2.0, width, height);
        let anchor = match anchor {
            Anchor::Start => "start",
            Anchor::Middle => "middle",
            Anchor::End => "end",
        };
        self.body.push_str("<text");
        push_attr_num(&mut self.body, "x", x);
        push_attr_num(&mut self.body, "y", y);
        push_attr_str(&mut self.body, "text-anchor", anchor);
        self.body.push_str(" dominant-baseline=\"central\"");
        push_attr_num(&mut self.body, "font-size", font_size);
        push_attr_str(&mut self.body, "fill", fill);
        if bold {
            self.body.push_str(" font-weight=\"bold\"");
        }
        if italic {
            self.body.push_str(" font-style=\"italic\"");
        }
        self.body.push('>');
        push_esc(&mut self.body, text);
        self.body.push_str("</text>\n");
    }

    /// Adds the shapes of another drawing after the shapes of this one.
    pub(crate) fn append(&mut self, other: Svg) {
        self.body.push_str(&other.body);
        if other.min.0.is_finite() {
            self.include(other.min.0, other.min.1);
            self.include(other.max.0, other.max.1);
        }
        for (used, other) in self.markers.iter_mut().zip(other.markers) {
            *used |= other;
        }
    }

    /// Returns the SVG document, with `title` drawn above the content when
    /// it is given. `title` is also the accessible name; `label` is used
    /// when there is no title.
    pub(crate) fn finish_titled(
        mut self,
        label: &str,
        title: Option<&str>,
    ) -> crate::StrResult<String> {
        let Some(title) = title else {
            return self.finish(label);
        };
        let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let (min, max) = if self.min.0.is_finite() {
            (self.min, self.max)
        } else {
            ((0.0, 0.0), (0.0, 0.0))
        };
        let ink = self.theme.ink;
        self.text_styled(
            (min.0 + max.0) / 2.0,
            min.1 - TITLE_GAP,
            &title,
            Anchor::Middle,
            TITLE_FONT,
            ink,
            true,
            false,
        );
        self.finish(&title)
    }

    /// Returns the SVG document. `label` is the accessible name.
    ///
    /// A drawing that is wider or higher than 16,384 pixels gives an error,
    /// because a browser can run out of memory when it draws it.
    pub(crate) fn finish(self, label: &str) -> crate::StrResult<String> {
        let (min, max) = if self.min.0.is_finite() {
            (self.min, self.max)
        } else {
            ((0.0, 0.0), (0.0, 0.0))
        };
        let x = (min.0 - MARGIN).floor();
        let y = (min.1 - MARGIN).floor();
        let width = (max.0 + MARGIN).ceil() - x;
        let height = (max.1 + MARGIN).ceil() - y;
        if !(width <= MAX_CANVAS && height <= MAX_CANVAS) {
            return Err("the drawing is larger than 16384 pixels (the size limit)".into());
        }
        let mut out = String::with_capacity(self.body.len() + 1024);
        push_svg_header(&mut out, x, y, width, height, label, Some(self.theme.ink));
        if self.markers.iter().any(|used| *used) {
            const ALL_MARKERS: [Marker; Marker::COUNT] = [
                Marker::Arrow,
                Marker::Open,
                Marker::Cross,
                Marker::Circle,
                Marker::HollowTriangle,
                Marker::FilledDiamond,
                Marker::HollowDiamond,
                Marker::ErOnlyOne,
                Marker::ErZeroOrOne,
                Marker::ErOneOrMany,
                Marker::ErZeroOrMany,
            ];
            out.push_str("<defs>\n");
            for marker in ALL_MARKERS {
                if self.markers[marker as usize] {
                    let body = marker_body(marker, self.theme);
                    push_parts(
                        &mut out,
                        &[
                            "<marker id=\"rd-",
                            &self.ids,
                            "-",
                            marker.name(),
                            "\" ",
                            &body,
                            "</marker>\n",
                        ],
                    );
                }
            }
            out.push_str("</defs>\n");
        }
        out.push_str(&self.body);
        out.push_str("</svg>");
        Ok(out)
    }
}

/// Builds the body of a marker definition with the colors of `theme`.
fn marker_body(marker: Marker, theme: Theme) -> String {
    let mut out = String::new();
    let ink = theme.ink;
    let background = theme.background;
    match marker {
        Marker::Arrow => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 10 10\" refX=\"10\" refY=\"5\" markerWidth=\"8\" markerHeight=\"8\" orient=\"auto-start-reverse\"><path d=\"M0 0 L10 5 L0 10 z\" fill=\"",
                ink,
                "\"/>",
            ],
        ),
        Marker::Open => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 10 10\" refX=\"10\" refY=\"5\" markerWidth=\"8\" markerHeight=\"8\" orient=\"auto-start-reverse\"><path d=\"M0 0 L10 5 L0 10\" fill=\"none\" stroke=\"",
                ink,
                "\"/>",
            ],
        ),
        Marker::Cross => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 10 10\" refX=\"5\" refY=\"5\" markerWidth=\"8\" markerHeight=\"8\" orient=\"auto\"><path d=\"M0 0 L10 10 M10 0 L0 10\" stroke=\"",
                ink,
                "\" stroke-width=\"2\"/>",
            ],
        ),
        Marker::Circle => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 10 10\" refX=\"5\" refY=\"5\" markerWidth=\"8\" markerHeight=\"8\" orient=\"auto\"><circle cx=\"5\" cy=\"5\" r=\"4\" fill=\"",
                background,
                "\" stroke=\"",
                ink,
                "\" stroke-width=\"1.5\"/>",
            ],
        ),
        Marker::HollowTriangle => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 12 12\" refX=\"11\" refY=\"6\" markerWidth=\"10\" markerHeight=\"10\" orient=\"auto-start-reverse\"><path d=\"M1 1 L11 6 L1 11 z\" fill=\"",
                background,
                "\" stroke=\"",
                ink,
                "\" stroke-width=\"1.3\"/>",
            ],
        ),
        Marker::FilledDiamond => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 14 10\" refX=\"13\" refY=\"5\" markerWidth=\"12\" markerHeight=\"9\" orient=\"auto-start-reverse\"><path d=\"M1 5 L7 1 L13 5 L7 9 z\" fill=\"",
                ink,
                "\" stroke=\"",
                ink,
                "\" stroke-width=\"1\"/>",
            ],
        ),
        Marker::HollowDiamond => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 14 10\" refX=\"13\" refY=\"5\" markerWidth=\"12\" markerHeight=\"9\" orient=\"auto-start-reverse\"><path d=\"M1 5 L7 1 L13 5 L7 9 z\" fill=\"",
                background,
                "\" stroke=\"",
                ink,
                "\" stroke-width=\"1.2\"/>",
            ],
        ),
        Marker::ErOnlyOne => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 18 14\" refX=\"18\" refY=\"7\" markerWidth=\"14\" markerHeight=\"11\" orient=\"auto-start-reverse\"><path d=\"M10 2 L10 12 M14 2 L14 12\" fill=\"none\" stroke=\"",
                ink,
                "\" stroke-width=\"1.4\"/>",
            ],
        ),
        Marker::ErZeroOrOne => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 18 14\" refX=\"18\" refY=\"7\" markerWidth=\"14\" markerHeight=\"11\" orient=\"auto-start-reverse\"><circle cx=\"6\" cy=\"7\" r=\"3.2\" fill=\"",
                background,
                "\" stroke=\"",
                ink,
                "\" stroke-width=\"1.4\"/><path d=\"M13 2 L13 12\" fill=\"none\" stroke=\"",
                ink,
                "\" stroke-width=\"1.4\"/>",
            ],
        ),
        Marker::ErOneOrMany => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 18 14\" refX=\"18\" refY=\"7\" markerWidth=\"14\" markerHeight=\"11\" orient=\"auto-start-reverse\"><path d=\"M6 2 L6 12 M8 7 L18 2 M8 7 L18 7 M8 7 L18 12\" fill=\"none\" stroke=\"",
                ink,
                "\" stroke-width=\"1.4\"/>",
            ],
        ),
        Marker::ErZeroOrMany => push_parts(
            &mut out,
            &[
                "viewBox=\"0 0 18 14\" refX=\"18\" refY=\"7\" markerWidth=\"14\" markerHeight=\"11\" orient=\"auto-start-reverse\"><circle cx=\"4.5\" cy=\"7\" r=\"3.2\" fill=\"",
                background,
                "\" stroke=\"",
                ink,
                "\" stroke-width=\"1.4\"/><path d=\"M8.5 7 L18 2 M8.5 7 L18 7 M8.5 7 L18 12\" fill=\"none\" stroke=\"",
                ink,
                "\" stroke-width=\"1.4\"/>",
            ],
        ),
    }
    out
}

fn push_point_list(out: &mut String, points: &[(f64, f64)]) {
    for (i, &(x, y)) in points.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        push_num(out, x);
        out.push(',');
        push_num(out, y);
    }
}

#[cfg(test)]
mod width_tests {
    use super::*;

    #[test]
    fn text_width_uses_the_measured_table() {
        assert_eq!(text_width(""), 0.0);
        assert!(text_width("中") > text_width("a"));
        assert_eq!(text_width("a\u{0301}"), text_width("a"));
    }
}
