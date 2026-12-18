use std::collections::HashMap;
use std::sync::Arc;

use crate::scene::{ClipPath, Color, FillRule, LineCap, LineJoin, TextAnchor};
use crate::svg_path::Cursor;

/// Inherited SVG presentation state during traversal.
#[derive(Clone)]
pub(super) struct StyleState {
    pub(super) color: Color,
    pub(super) fill: Option<PaintSpec>,
    pub(super) fill_opacity: f64,
    pub(super) fill_rule: FillRule,
    pub(super) stroke: Option<PaintSpec>,
    pub(super) stroke_width: f64,
    pub(super) stroke_opacity: f64,
    pub(super) stroke_linecap: LineCap,
    pub(super) stroke_linejoin: LineJoin,
    pub(super) stroke_miterlimit: f64,
    pub(super) stroke_dasharray: Vec<f64>,
    pub(super) stroke_dashoffset: f64,
    pub(super) opacity: f64,
    pub(super) font_family: String,
    pub(super) font_size: f64,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) text_anchor: TextAnchor,
    pub(super) dominant_baseline: BaselineAlign,
    pub(super) baseline_shift: f64,
    pub(super) preserve_space: bool,
    pub(super) visible: bool,
    pub(super) clip: Option<Arc<[ClipPath]>>,
}

#[derive(Clone, Copy)]
pub(super) enum BaselineAlign {
    Auto,
    Central,
    Hanging,
    TextAfterEdge,
}

#[derive(Clone)]
pub(super) enum PaintSpec {
    Color(Color),
    CurrentColor,
    Url(String, Option<Color>),
}

/// The font size that the SVG initial value gives to `em` and `ex` units.
pub(super) const ROOT_FONT_SIZE: f64 = 16.0;

impl Default for StyleState {
    fn default() -> Self {
        Self {
            color: Color::BLACK,
            fill: Some(PaintSpec::Color(Color::BLACK)),
            fill_opacity: 1.0,
            fill_rule: FillRule::NonZero,
            stroke: None,
            stroke_width: 1.0,
            stroke_opacity: 1.0,
            stroke_linecap: LineCap::Butt,
            stroke_linejoin: LineJoin::Miter,
            stroke_miterlimit: 4.0,
            stroke_dasharray: Vec::new(),
            stroke_dashoffset: 0.0,
            opacity: 1.0,
            font_family: "sans-serif".to_owned(),
            font_size: ROOT_FONT_SIZE,
            bold: false,
            italic: false,
            text_anchor: TextAnchor::Start,
            dominant_baseline: BaselineAlign::Auto,
            baseline_shift: 0.0,
            preserve_space: false,
            visible: true,
            clip: None,
        }
    }
}

pub(super) fn apply_properties(parent: &StyleState, props: &HashMap<String, String>) -> StyleState {
    let mut s = parent.clone();

    if let Some(v) = props.get("color")
        && let Some(c) = Color::parse(v)
    {
        s.color = c;
    }
    if let Some(v) = props.get("font-family")
        && !v.is_empty()
    {
        s.font_family = v.clone();
    }
    if let Some(v) = props.get("font-size")
        && let Some(sz) = parse_length(v, parent.font_size, parent.font_size)
        && sz > 0.0
    {
        s.font_size = sz;
    }
    if let Some(v) = props.get("font-weight") {
        let lower = v.to_ascii_lowercase();
        s.bold = weavon_ast::match_name! { lower.as_str(),
            "bold" | "bolder" => true,
            "normal" | "lighter" => false,
            _ => lower.parse::<u32>().is_ok_and(|w| w >= 600),
        };
    }
    if let Some(v) = props.get("font-style") {
        let lower = v.to_ascii_lowercase();
        s.italic = matches!(lower.as_str(), "italic" | "oblique");
    }
    if let Some(v) = props.get("text-anchor") {
        weavon_ast::match_name! { v.to_ascii_lowercase().as_str(),
            "start" => s.text_anchor = TextAnchor::Start,
            "middle" => s.text_anchor = TextAnchor::Middle,
            "end" => s.text_anchor = TextAnchor::End,
            _ => {}
        }
    }
    if let Some(v) = props.get("dominant-baseline") {
        weavon_ast::match_name! { v.to_ascii_lowercase().as_str(),
            "central" | "middle" | "mathematical" => s.dominant_baseline = BaselineAlign::Central,
            "hanging" | "text-before-edge" => s.dominant_baseline = BaselineAlign::Hanging,
            "text-after-edge" | "ideographic" => s.dominant_baseline = BaselineAlign::TextAfterEdge,
            "auto" | "alphabetic" | "baseline" => s.dominant_baseline = BaselineAlign::Auto,
            _ => {}
        }
    }
    if let Some(v) = props.get("baseline-shift") {
        let lower = v.trim().to_ascii_lowercase();
        let shift = weavon_ast::match_name! { lower.as_str(),
            "baseline" => Some(0.0),
            "sub" => Some(s.font_size * 0.28),
            "super" => Some(-s.font_size * 0.4),
            _ => parse_length(&lower, s.font_size, s.font_size).map(|len| -len),
        };
        if let Some(delta) = shift {
            if lower == "baseline" {
                s.baseline_shift = 0.0;
            } else {
                s.baseline_shift += delta;
            }
        }
    }
    if let Some(v) = props.get("xml:space") {
        match v.trim().to_ascii_lowercase().as_str() {
            "preserve" => s.preserve_space = true,
            "default" => s.preserve_space = false,
            _ => {}
        }
    }
    if let Some(v) = props.get("white-space") {
        weavon_ast::match_name! { v.trim().to_ascii_lowercase().as_str(),
            "pre" | "pre-wrap" | "break-spaces" => s.preserve_space = true,
            "normal" | "nowrap" => s.preserve_space = false,
            _ => {}
        }
    }
    if let Some(v) = props.get("visibility") {
        weavon_ast::match_name! { v.to_ascii_lowercase().as_str(),
            "hidden" | "collapse" => s.visible = false,
            "visible" => s.visible = true,
            _ => {}
        }
    }
    if let Some(v) = props.get("fill") {
        s.fill = parse_paint_spec(v);
    }
    if let Some(v) = props.get("fill-opacity")
        && let Some(op) = parse_fraction(v)
    {
        s.fill_opacity = op.clamp(0.0, 1.0);
    }
    if let Some(v) = props.get("fill-rule") {
        match v.to_ascii_lowercase().as_str() {
            "evenodd" => s.fill_rule = FillRule::EvenOdd,
            "nonzero" => s.fill_rule = FillRule::NonZero,
            _ => {}
        }
    }
    if let Some(v) = props.get("stroke") {
        s.stroke = parse_paint_spec(v);
    }
    if let Some(v) = props.get("stroke-width")
        && let Some(w) = parse_length(v, 100.0, s.font_size)
        && w >= 0.0
    {
        s.stroke_width = w;
    }
    if let Some(v) = props.get("stroke-opacity")
        && let Some(op) = parse_fraction(v)
    {
        s.stroke_opacity = op.clamp(0.0, 1.0);
    }
    if let Some(v) = props.get("stroke-linecap") {
        weavon_ast::match_name! { v.to_ascii_lowercase().as_str(),
            "butt" => s.stroke_linecap = LineCap::Butt,
            "round" => s.stroke_linecap = LineCap::Round,
            "square" => s.stroke_linecap = LineCap::Square,
            _ => {}
        }
    }
    if let Some(v) = props.get("stroke-linejoin") {
        weavon_ast::match_name! { v.to_ascii_lowercase().as_str(),
            "miter" => s.stroke_linejoin = LineJoin::Miter,
            "round" => s.stroke_linejoin = LineJoin::Round,
            "bevel" => s.stroke_linejoin = LineJoin::Bevel,
            _ => {}
        }
    }
    if let Some(v) = props.get("stroke-miterlimit")
        && let Ok(ml) = v.trim().parse::<f64>()
        && ml.is_finite()
        && ml >= 1.0
    {
        s.stroke_miterlimit = ml;
    }
    if let Some(v) = props.get("stroke-dasharray") {
        if v.eq_ignore_ascii_case("none") {
            s.stroke_dasharray.clear();
        } else {
            let mut cur = Cursor::new(v);
            let mut dashes = Vec::new();
            let mut valid = true;
            while let Some(d) = cur.next_number() {
                if !d.is_finite() || d < 0.0 {
                    valid = false;
                    break;
                }
                dashes.push(d);
                if dashes.len() >= 128 {
                    break;
                }
            }
            if valid && !dashes.is_empty() && dashes.iter().sum::<f64>() > 0.0 {
                s.stroke_dasharray = dashes;
            } else if !valid {
                s.stroke_dasharray.clear();
            }
        }
    }
    if let Some(v) = props.get("stroke-dashoffset")
        && let Some(off) = parse_length(v, 100.0, s.font_size)
    {
        s.stroke_dashoffset = off;
    }
    if let Some(v) = props.get("opacity")
        && let Some(op) = parse_fraction(v)
    {
        s.opacity = (parent.opacity * op.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    }
    s
}

fn parse_paint_spec(raw: &str) -> Option<PaintSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("currentcolor") {
        return Some(PaintSpec::CurrentColor);
    }
    if let Some(id) = extract_url_id(trimmed) {
        let fallback = trimmed
            .find(')')
            .and_then(|idx| trimmed.get(idx + 1..))
            .and_then(Color::parse);
        return Some(PaintSpec::Url(id, fallback));
    }
    Color::parse(trimmed).map(PaintSpec::Color)
}

pub(super) fn extract_url_id(raw: &str) -> Option<String> {
    let (prefix, after) = raw.trim().split_once('(')?;
    if !prefix.trim().eq_ignore_ascii_case("url") {
        return None;
    }
    let (inner, _) = after.split_once(')')?;
    let inner = inner.trim().trim_matches(|c| c == '\'' || c == '"');
    inner.strip_prefix('#').map(str::to_owned)
}

pub(super) fn parse_view_box(raw: &str) -> Option<[f64; 4]> {
    let mut cur = Cursor::new(raw);
    let x = cur.next_number()?;
    let y = cur.next_number()?;
    let w = cur.next_number()?;
    let h = cur.next_number()?;
    (w > 0.0 && h > 0.0).then_some([x, y, w, h])
}

pub(super) fn parse_first_length(raw: &str, ref_len: f64, font_size: f64) -> Option<f64> {
    let first = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .find(|s| !s.is_empty())?;
    parse_length(first, ref_len, font_size)
}

pub(super) fn parse_length(raw: &str, ref_len: f64, font_size: f64) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(s) = t.strip_suffix('%') {
        let val: f64 = s.trim().parse().ok()?;
        let out = (val / 100.0) * ref_len;
        return out.is_finite().then_some(out);
    }
    let (num_str, factor) = if let Some(s) = t.strip_suffix("px") {
        (s, 1.0)
    } else if let Some(s) = t.strip_suffix("pt") {
        (s, 96.0 / 72.0)
    } else if let Some(s) = t.strip_suffix("pc") {
        (s, 16.0)
    } else if let Some(s) = t.strip_suffix("in") {
        (s, 96.0)
    } else if let Some(s) = t.strip_suffix("cm") {
        (s, 96.0 / 2.54)
    } else if let Some(s) = t.strip_suffix("mm") {
        (s, 96.0 / 25.4)
    } else if let Some(s) = t.strip_suffix("em") {
        (s, font_size)
    } else if let Some(s) = t.strip_suffix("ex") {
        (s, font_size * 0.5)
    } else {
        (t, 1.0)
    };
    let val: f64 = num_str.trim().parse().ok()?;
    let out = val * factor;
    out.is_finite().then_some(out)
}

pub(super) fn parse_fraction(raw: &str) -> Option<f64> {
    let t = raw.trim();
    let val = if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f64>().ok()? / 100.0
    } else {
        t.parse::<f64>().ok()?
    };
    val.is_finite().then_some(val)
}
