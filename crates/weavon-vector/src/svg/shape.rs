use std::f64::consts::PI;

use crate::VecResult;
use crate::scene::{Item, PathSeg, Transform};
use crate::svg_path::{ellipse_path, parse_path_data, parse_points, rect_path};

use super::style::{StyleState, parse_length, parse_view_box};
use super::{SvgParser, limit_err};

pub(super) fn transform_path(segs: &mut [PathSeg], xform: Transform) {
    for seg in segs {
        match seg {
            PathSeg::MoveTo(x, y) | PathSeg::LineTo(x, y) => {
                (*x, *y) = xform.apply(*x, *y);
            }
            PathSeg::QuadTo(x1, y1, x, y) => {
                (*x1, *y1) = xform.apply(*x1, *y1);
                (*x, *y) = xform.apply(*x, *y);
            }
            PathSeg::CubicTo(x1, y1, x2, y2, x, y) => {
                (*x1, *y1) = xform.apply(*x1, *y1);
                (*x2, *y2) = xform.apply(*x2, *y2);
                (*x, *y) = xform.apply(*x, *y);
            }
            PathSeg::Close => {}
        }
    }
}

/// Computes the endpoint position and tangent angle (radians) at the start or
/// end of a path, for orienting SVG markers.
pub(super) fn path_endpoint_tangent(segs: &[PathSeg], at_start: bool) -> Option<(f64, f64, f64)> {
    let mut points = Vec::new();
    let mut cur = (0.0, 0.0);
    let mut start = (0.0, 0.0);
    for &seg in segs {
        match seg {
            PathSeg::MoveTo(x, y) => {
                cur = (x, y);
                start = (x, y);
                points.push((x, y));
            }
            PathSeg::LineTo(x, y) => {
                cur = (x, y);
                points.push((x, y));
            }
            PathSeg::QuadTo(x1, y1, x, y) => {
                points.push((x1, y1));
                cur = (x, y);
                points.push((x, y));
            }
            PathSeg::CubicTo(x1, y1, x2, y2, x, y) => {
                points.push((x1, y1));
                points.push((x2, y2));
                cur = (x, y);
                points.push((x, y));
            }
            PathSeg::Close => {
                cur = start;
                points.push(start);
            }
        }
    }
    let _ = cur;
    if points.len() < 2 {
        return None;
    }
    if at_start {
        let p0 = points[0];
        let p1 = points
            .iter()
            .skip(1)
            .copied()
            .find(|p| (p.0 - p0.0).hypot(p.1 - p0.1) > 1e-9)?;
        Some((p0.0, p0.1, (p1.1 - p0.1).atan2(p1.0 - p0.0)))
    } else {
        let pn = *points.last()?;
        let prev = points
            .iter()
            .rev()
            .skip(1)
            .copied()
            .find(|p| (pn.0 - p.0).hypot(pn.1 - p.1) > 1e-9)?;
        Some((pn.0, pn.1, (pn.1 - prev.1).atan2(pn.0 - prev.0)))
    }
}

impl SvgParser<'_> {
    pub(super) fn extract_shape_path(
        &mut self,
        node_id: usize,
        tag: &str,
        font_size: f64,
    ) -> VecResult<Vec<PathSeg>> {
        let Some(node) = self.nodes.get(node_id) else {
            return Ok(Vec::new());
        };
        let vw = self.viewport_w;
        let vh = self.viewport_h;
        let diag = (vw * vw + vh * vh).sqrt() / std::f64::consts::SQRT_2;
        let get_len = |name: &str, ref_len: f64| -> Option<f64> {
            node.attr(name)
                .and_then(|v| parse_length(v, ref_len, font_size))
        };

        let segs = weavon_ast::match_name! { tag.to_ascii_lowercase().as_str(),
            "rect" => {
                let x = get_len("x", vw).unwrap_or(0.0);
                let y = get_len("y", vh).unwrap_or(0.0);
                let w = get_len("width", vw).unwrap_or(0.0);
                let h = get_len("height", vh).unwrap_or(0.0);
                let rx_opt = get_len("rx", vw);
                let ry_opt = get_len("ry", vh);
                let (rx, ry) = match (rx_opt, ry_opt) {
                    (Some(rx), Some(ry)) => (rx, ry),
                    (Some(rx), None) => (rx, rx),
                    (None, Some(ry)) => (ry, ry),
                    (None, None) => (0.0, 0.0),
                };
                if w > 0.0 && h > 0.0 {
                    let needed = if rx > 0.0 && ry > 0.0 { 10 } else { 5 };
                    self.charge_segments(needed)?;
                    rect_path(x, y, w, h, rx, ry)
                } else {
                    Vec::new()
                }
            },
            "circle" => {
                let cx = get_len("cx", vw).unwrap_or(0.0);
                let cy = get_len("cy", vh).unwrap_or(0.0);
                let r = get_len("r", diag).unwrap_or(0.0);
                if r > 0.0 {
                    self.charge_segments(6)?;
                    ellipse_path(cx, cy, r, r)
                } else {
                    Vec::new()
                }
            },
            "ellipse" => {
                let cx = get_len("cx", vw).unwrap_or(0.0);
                let cy = get_len("cy", vh).unwrap_or(0.0);
                let rx = get_len("rx", vw).unwrap_or(0.0);
                let ry = get_len("ry", vh).unwrap_or(0.0);
                if rx > 0.0 && ry > 0.0 {
                    self.charge_segments(6)?;
                    ellipse_path(cx, cy, rx, ry)
                } else {
                    Vec::new()
                }
            },
            "line" => {
                let x1 = get_len("x1", vw).unwrap_or(0.0);
                let y1 = get_len("y1", vh).unwrap_or(0.0);
                let x2 = get_len("x2", vw).unwrap_or(0.0);
                let y2 = get_len("y2", vh).unwrap_or(0.0);
                self.charge_segments(2)?;
                vec![PathSeg::MoveTo(x1, y1), PathSeg::LineTo(x2, y2)]
            },
            "polyline" => {
                let pts = node.attr("points").unwrap_or("").to_owned();
                parse_points(&pts, false, self.limits, &mut self.total_segments)?
            },
            "polygon" => {
                let pts = node.attr("points").unwrap_or("").to_owned();
                parse_points(&pts, true, self.limits, &mut self.total_segments)?
            },
            "path" => {
                let d = node.attr("d").unwrap_or("").to_owned();
                parse_path_data(&d, self.limits, &mut self.total_segments)?
            },
            _ => Vec::new(),
        };
        Ok(segs)
    }

    fn charge_segments(&mut self, count: usize) -> VecResult<()> {
        self.total_segments = self.total_segments.saturating_add(count);
        if self.total_segments > self.limits.max_path_segments {
            return Err(limit_err("max_path_segments"));
        }
        Ok(())
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "a marker takes its end point and the stroke width, the style and the transform of its parent path"
    )]
    pub(super) fn emit_marker(
        &mut self,
        marker_id: &str,
        endpoint: (f64, f64, f64),
        at_start: bool,
        stroke_width: f64,
        parent_style: &StyleState,
        parent_xform: Transform,
        depth: usize,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        let Some(&node_id) = self.ids.get(marker_id) else {
            return Ok(());
        };
        let (px, py, angle) = endpoint;
        let (is_marker, view_box, ref_x, ref_y, mw, mh, orient, user_space, children) = {
            let Some(node) = self.nodes.get(node_id) else {
                return Ok(());
            };
            let is_marker = node.tag.eq_ignore_ascii_case("marker");
            let vb = node.attr("viewBox").and_then(parse_view_box);
            let ref_x = node
                .attr("refX")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let ref_y = node
                .attr("refY")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let mw = node
                .attr("markerWidth")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(3.0);
            let mh = node
                .attr("markerHeight")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(3.0);
            let orient = node.attr("orient").unwrap_or("0").trim().to_owned();
            let user_space = node
                .attr("markerUnits")
                .is_some_and(|v| v.eq_ignore_ascii_case("userSpaceOnUse"));
            let children = self.element_children(node_id);
            (
                is_marker, vb, ref_x, ref_y, mw, mh, orient, user_space, children,
            )
        };
        if !is_marker {
            return Ok(());
        }
        let rot = if orient.eq_ignore_ascii_case("auto") {
            angle
        } else if orient.eq_ignore_ascii_case("auto-start-reverse") {
            if at_start { angle + PI } else { angle }
        } else {
            orient.parse::<f64>().unwrap_or(0.0).to_radians()
        };
        let unit_scale = if user_space { 1.0 } else { stroke_width };
        let (sx, sy) = match view_box {
            Some([_, _, vw, vh]) if vw > 0.0 && vh > 0.0 => {
                ((mw * unit_scale) / vw, (mh * unit_scale) / vh)
            }
            _ => (unit_scale, unit_scale),
        };
        let marker_xform = parent_xform
            .multiply(Transform::translate(px, py))
            .multiply(Transform::rotate(rot))
            .multiply(Transform::scale(sx, sy))
            .multiply(Transform::translate(-ref_x, -ref_y));

        let marker_style = StyleState {
            stroke_width: 1.0,
            stroke_dasharray: Vec::new(),
            stroke_dashoffset: 0.0,
            clip: parent_style.clip.clone(),
            ..StyleState::default()
        };
        for cid in children {
            self.visit_element(cid, &marker_style, marker_xform, depth + 1, false, items)?;
        }
        Ok(())
    }
}
