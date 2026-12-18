use std::sync::Arc;

use crate::VecResult;
use crate::scene::{
    ClipPath, Color, Fill, FillRule, GradientStop, GradientUnits, LinearGradient, Paint, PathSeg,
    RadialGradient, SpreadMethod, Stroke, Transform,
};
use crate::svg_path::{parse_transform, path_bounds};

use super::shape::transform_path;
use super::style::{PaintSpec, StyleState, parse_fraction, parse_length};
use super::{CachedClip, Child, MAX_GRADIENT_STOPS, Node, SvgParser, ViewportCacheKey, limit_err};

impl SvgParser<'_> {
    fn resolve_paint(&mut self, spec: &PaintSpec, current_color: Color) -> Option<Paint> {
        match spec {
            PaintSpec::Color(c) => Some(Paint::Solid(*c)),
            PaintSpec::CurrentColor => Some(Paint::Solid(current_color)),
            PaintSpec::Url(id, fallback) => {
                if let Some(paint) = self.resolve_gradient(id) {
                    Some(paint)
                } else {
                    if let Some(&target_id) = self.ids.get(id)
                        && let Some(node) = self.nodes.get(target_id)
                        && node.tag.eq_ignore_ascii_case("pattern")
                    {
                        self.note_unsupported(
                            "pattern",
                            weavon_ast::join_text!(
                                "pattern paint server url(#",
                                id,
                                ") is not supported"
                            ),
                        );
                    }
                    fallback.map(Paint::Solid)
                }
            }
        }
    }

    pub(super) fn resolve_fill(&mut self, style: &StyleState) -> Option<Fill> {
        let spec = style.fill.as_ref()?.clone();
        let paint = self.resolve_paint(&spec, style.color)?;
        Some(Fill {
            paint,
            rule: style.fill_rule,
            opacity: style.fill_opacity,
        })
    }

    pub(super) fn resolve_stroke(&mut self, style: &StyleState) -> Option<Stroke> {
        if !(style.stroke_width > 0.0 && style.stroke_width.is_finite()) {
            return None;
        }
        let spec = style.stroke.as_ref()?.clone();
        let paint = self.resolve_paint(&spec, style.color)?;
        Some(Stroke {
            paint,
            width: style.stroke_width,
            cap: style.stroke_linecap,
            join: style.stroke_linejoin,
            miter_limit: style.stroke_miterlimit,
            dash_array: style.stroke_dasharray.clone(),
            dash_offset: style.stroke_dashoffset,
            opacity: style.stroke_opacity,
        })
    }

    fn viewport_cache_key(&self, node_id: usize) -> ViewportCacheKey {
        (
            node_id,
            self.viewport_w.to_bits(),
            self.viewport_h.to_bits(),
        )
    }

    fn resolve_gradient(&mut self, id: &str) -> Option<Paint> {
        let &node_id = self.ids.get(id)?;
        let key = self.viewport_cache_key(node_id);
        if let Some((_, cached)) = self.gradient_cache.iter().find(|(k, _)| *k == key) {
            return cached.clone();
        }
        let paint = self.resolve_gradient_uncached(node_id);
        self.gradient_cache.push((key, paint.clone()));
        paint
    }

    fn resolve_gradient_uncached(&self, node_id: usize) -> Option<Paint> {
        let node = self.nodes.get(node_id)?;
        let is_linear = node.tag.eq_ignore_ascii_case("linearGradient");
        let is_radial = node.tag.eq_ignore_ascii_case("radialGradient");
        if !is_linear && !is_radial {
            return None;
        }

        // Collect href inheritance chain (derived -> base), guarded against cycles.
        let mut chain = Vec::new();
        let mut cur = Some(node_id);
        while let Some(cid) = cur {
            if chain.contains(&cid) || chain.len() >= 16 {
                break;
            }
            chain.push(cid);
            cur = self
                .nodes
                .get(cid)
                .and_then(Node::href)
                .and_then(|h| h.trim().strip_prefix('#'))
                .and_then(|name| self.ids.get(name).copied());
        }

        let attr_chain = |name: &str| -> Option<&str> {
            chain
                .iter()
                .find_map(|&cid| self.nodes.get(cid)?.attr(name))
        };

        let units = match attr_chain("gradientUnits") {
            Some(v) if v.eq_ignore_ascii_case("userSpaceOnUse") => GradientUnits::UserSpaceOnUse,
            _ => GradientUnits::ObjectBoundingBox,
        };
        let spread = match attr_chain("spreadMethod") {
            Some(v) if v.eq_ignore_ascii_case("reflect") => SpreadMethod::Reflect,
            Some(v) if v.eq_ignore_ascii_case("repeat") => SpreadMethod::Repeat,
            _ => SpreadMethod::Pad,
        };
        let transform = attr_chain("gradientTransform")
            .map(parse_transform)
            .unwrap_or_default();

        // First gradient in the chain that has `<stop>` children provides stops.
        let mut stops = Vec::new();
        let mut previous_offset = 0.0;
        for &cid in &chain {
            let Some(gnode) = self.nodes.get(cid) else {
                continue;
            };
            for child in &gnode.children {
                let Child::Element(sid) = *child else {
                    continue;
                };
                let Some(snode) = self.nodes.get(sid) else {
                    continue;
                };
                if !snode.tag.eq_ignore_ascii_case("stop") {
                    continue;
                }
                if stops.len() >= MAX_GRADIENT_STOPS {
                    break;
                }
                let sprops = self.collect_properties(sid);
                let offset = sprops
                    .get("offset")
                    .and_then(|v| parse_fraction(v))
                    .unwrap_or(0.0)
                    .clamp(previous_offset, 1.0);
                previous_offset = offset;
                let color = sprops
                    .get("stop-color")
                    .and_then(|v| Color::parse(v))
                    .unwrap_or(Color::BLACK);
                let stop_opacity = sprops
                    .get("stop-opacity")
                    .and_then(|v| parse_fraction(v))
                    .unwrap_or(1.0);
                stops.push(GradientStop {
                    offset,
                    color: color.with_opacity(stop_opacity),
                });
            }
            if !stops.is_empty() {
                break;
            }
        }

        let grad_coord = |name: &str, default_val: f64, ref_len: f64| -> f64 {
            match attr_chain(name) {
                Some(raw) => match units {
                    GradientUnits::ObjectBoundingBox => parse_fraction(raw).unwrap_or(default_val),
                    GradientUnits::UserSpaceOnUse => {
                        parse_length(raw, ref_len, 16.0).unwrap_or(default_val)
                    }
                },
                None => match units {
                    GradientUnits::ObjectBoundingBox => default_val,
                    GradientUnits::UserSpaceOnUse => default_val * ref_len,
                },
            }
        };

        if is_linear {
            Some(Paint::LinearGradient(LinearGradient {
                x1: grad_coord("x1", 0.0, self.viewport_w),
                y1: grad_coord("y1", 0.0, self.viewport_h),
                x2: grad_coord("x2", 1.0, self.viewport_w),
                y2: grad_coord("y2", 0.0, self.viewport_h),
                units,
                spread,
                transform,
                stops,
            }))
        } else {
            let ref_r = (self.viewport_w * self.viewport_w + self.viewport_h * self.viewport_h)
                .sqrt()
                / std::f64::consts::SQRT_2;
            let cx = grad_coord("cx", 0.5, self.viewport_w);
            let cy = grad_coord("cy", 0.5, self.viewport_h);
            let r = grad_coord("r", 0.5, ref_r).max(0.0);
            let fx = attr_chain("fx")
                .map(|_| grad_coord("fx", 0.5, self.viewport_w))
                .unwrap_or(cx);
            let fy = attr_chain("fy")
                .map(|_| grad_coord("fy", 0.5, self.viewport_h))
                .unwrap_or(cy);
            Some(Paint::RadialGradient(RadialGradient {
                cx,
                cy,
                r,
                fx,
                fy,
                units,
                spread,
                transform,
                stops,
            }))
        }
    }

    pub(super) fn resolve_clip_path(&mut self, id: &str, depth: usize) -> VecResult<CachedClip> {
        let Some(&node_id) = self.ids.get(id) else {
            return Ok(None);
        };
        let key = self.viewport_cache_key(node_id);
        if let Some((_, cached)) = self.clip_cache.iter().find(|(k, _)| *k == key) {
            return Ok(cached.clone());
        }
        let (is_clip, clip_xform, is_obb, children) = {
            let Some(node) = self.nodes.get(node_id) else {
                return Ok(None);
            };
            let is_clip = node.tag.eq_ignore_ascii_case("clipPath");
            let clip_xform = node
                .attr("transform")
                .map(parse_transform)
                .unwrap_or_default();
            let is_obb = node
                .attr("clipPathUnits")
                .is_some_and(|u| u.eq_ignore_ascii_case("objectBoundingBox"));
            let children = self.element_children(node_id);
            (is_clip, clip_xform, is_obb, children)
        };
        if !is_clip {
            self.clip_cache.push((key, None));
            return Ok(None);
        }
        let mut paths = Vec::new();
        for cid in children {
            self.collect_clip_shapes(cid, Transform::identity(), depth + 1, &mut paths)?;
        }
        let resolved = if paths.is_empty() {
            None
        } else {
            let shared: Arc<[(Vec<PathSeg>, FillRule)]> = Arc::from(paths);
            Some((shared, clip_xform, is_obb))
        };
        self.clip_cache.push((key, resolved.clone()));
        Ok(resolved)
    }

    pub(super) fn resolve_obb_clip(
        &mut self,
        id: &str,
        segs: &[PathSeg],
        item_xform: Transform,
        depth: usize,
    ) -> VecResult<Option<ClipPath>> {
        let Some([min_x, min_y, max_x, max_y]) = path_bounds(segs) else {
            return Ok(None);
        };
        let Some((paths, clip_xform, _)) = self.resolve_clip_path(id, depth)? else {
            return Ok(None);
        };
        let obb = Transform([max_x - min_x, 0.0, 0.0, max_y - min_y, min_x, min_y]);
        Ok(Some(ClipPath {
            paths,
            transform: item_xform.multiply(obb).multiply(clip_xform),
        }))
    }

    fn collect_clip_shapes(
        &mut self,
        node_id: usize,
        parent_xform: Transform,
        depth: usize,
        out: &mut Vec<(Vec<PathSeg>, FillRule)>,
    ) -> VecResult<()> {
        if depth > self.limits.max_depth {
            return Err(limit_err("max_depth"));
        }
        let (tag, local_xform, clip_rule, href) = {
            let Some(node) = self.nodes.get(node_id) else {
                return Ok(());
            };
            let props = self.collect_properties(node_id);
            let rule = match props.get("clip-rule").map(String::as_str) {
                Some(r) if r.eq_ignore_ascii_case("evenodd") => FillRule::EvenOdd,
                _ => FillRule::NonZero,
            };
            (
                node.tag.clone(),
                node.attr("transform")
                    .map(parse_transform)
                    .unwrap_or_default(),
                rule,
                node.href().map(str::to_owned),
            )
        };
        let xform = parent_xform.multiply(local_xform);
        weavon_ast::match_name! { tag.to_ascii_lowercase().as_str(),
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                let mut segs = self.extract_shape_path(node_id, &tag, 16.0)?;
                if !segs.is_empty() {
                    if !xform.is_identity() {
                        transform_path(&mut segs, xform);
                    }
                    out.push((segs, clip_rule));
                }
            },
            "use" => {
                if let Some(href) = href
                    && let Some(name) = href.trim().strip_prefix('#')
                    && let Some(&tid) = self.ids.get(name)
                    && !self.use_stack.contains(&tid)
                {
                    self.use_expansions = self.use_expansions.saturating_add(1);
                    if self.use_expansions > self.limits.max_use_expansions {
                        return Err(limit_err("max_use_expansions"));
                    }
                    self.use_stack.push(tid);
                    let res = self.collect_clip_shapes(tid, xform, depth + 1, out);
                    self.use_stack.pop();
                    res?;
                }
            },
            _ => {}
        }
        Ok(())
    }
}
