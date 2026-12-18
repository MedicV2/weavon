//! Pure-Rust SVG subset parser built on `weavon-tagsoup`.

use weavon_ast::sort::SortCold;

use std::collections::HashMap;
use std::sync::Arc;

use weavon_tagsoup::{BorrowedTokenKind, tokenize_borrowed};

/// Global upper bound on emitted [`Item`]s in a parsed [`Scene`].
pub const MAX_SCENE_ITEMS: usize = 50_000;

/// Maximum number of `<stop>` entries retained for a single SVG gradient.
pub const MAX_GRADIENT_STOPS: usize = 256;

/// Upper bound on total text bytes emitted across all [`TextItem`]s in a [`Scene`].
const MAX_SCENE_TEXT_BYTES: usize = 4 * 1024 * 1024;

use crate::scene::{ClipPath, FillRule, Item, Paint, PathSeg, Scene, Transform};
use crate::svg_path::parse_transform;
use crate::{BoxVecErr, SvgLimits, UnsupportedFeature, VecResult, VectorError};

mod css;
mod paint;
mod shape;
mod style;
mod text;

use css::{
    CssRule, parse_simple_selector, parse_style_decls, skip_css_at_rule, strip_css_comments,
};
use shape::path_endpoint_tangent;
use style::{
    ROOT_FONT_SIZE, StyleState, apply_properties, extract_url_id, parse_length, parse_view_box,
};

#[cold]
#[inline(never)]
fn limit_err(limit: &'static str) -> BoxVecErr {
    BoxVecErr(Box::new(VectorError::LimitExceeded(limit)))
}

/// One node in the flat SVG DOM arena.
struct Node {
    tag: String,
    attrs: Vec<(String, String)>,
    children: Vec<Child>,
}

enum Child {
    Element(usize),
    Text(String),
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn href(&self) -> Option<&str> {
        self.attr("href").or_else(|| self.attr("xlink:href"))
    }
}

/// Parses an SVG byte slice into a [`Scene`] and a list of non-fatal
/// [`UnsupportedFeature`] notices, enforcing all limits in `limits`.
///
/// # Errors
///
/// Returns [`VectorError`] if the input exceeds `limits.max_bytes`,
/// `limits.max_elements`, `limits.max_depth`, `limits.max_path_segments`, or
/// `limits.max_use_expansions`, contains invalid UTF-8, lacks a root `<svg>`
/// element, or contains a cyclic `<use>` reference.
pub fn parse_svg(
    bytes: &[u8],
    limits: &SvgLimits,
) -> Result<(Scene, Vec<UnsupportedFeature>), VectorError> {
    if bytes.len() > limits.max_bytes {
        return Err(VectorError::LimitExceeded("max_bytes"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| VectorError::InvalidUtf8)?;
    let (nodes, root_id) = build_dom(text, limits)?;
    let svg_id = find_svg_root(&nodes, root_id)
        .ok_or_else(|| VectorError::InvalidSvg("missing <svg> root element".to_owned()))?;

    let mut parser = SvgParser::new(nodes, limits);
    parser.index_dom(svg_id);
    let scene = parser.build_scene(svg_id)?;
    Ok((scene, parser.unsupported))
}

fn local_tag_name(raw: &str) -> &str {
    raw.rsplit_once(':').map_or(raw, |(_, local)| local)
}

fn build_dom(text: &str, limits: &SvgLimits) -> VecResult<(Vec<Node>, usize)> {
    let tokens = tokenize_borrowed(text);
    let mut nodes = vec![Node {
        tag: String::new(),
        attrs: Vec::new(),
        children: Vec::new(),
    }];
    let mut stack: Vec<usize> = vec![0];
    let mut element_count: usize = 0;

    for tok in &tokens.tokens {
        match &tok.kind {
            BorrowedTokenKind::Open(raw_name, attr_range) => {
                // Skip XML processing instructions (`?xml`) and declarations (`!DOCTYPE`).
                if raw_name.starts_with('?') || raw_name.starts_with('!') {
                    continue;
                }
                element_count = element_count.saturating_add(1);
                if element_count > limits.max_elements {
                    return Err(limit_err("max_elements"));
                }
                let depth = stack.len(); // 0 is synthetic document root
                if depth > limits.max_depth {
                    return Err(limit_err("max_depth"));
                }
                let tag = local_tag_name(raw_name).to_owned();
                let attrs = tokens
                    .attrs(*attr_range)
                    .iter()
                    .map(|(k, v)| (k.as_ref().to_owned(), v.as_ref().to_owned()))
                    .collect();
                let id = nodes.len();
                nodes.push(Node {
                    tag,
                    attrs,
                    children: Vec::new(),
                });
                if let Some(&parent) = stack.last()
                    && let Some(parent_node) = nodes.get_mut(parent)
                {
                    parent_node.children.push(Child::Element(id));
                }
                stack.push(id);
            }
            BorrowedTokenKind::Close(raw_name) => {
                if raw_name.starts_with('?') || raw_name.starts_with('!') {
                    continue;
                }
                let name = local_tag_name(raw_name);
                if let Some(pos) = stack
                    .iter()
                    .enumerate()
                    .skip(1)
                    .rev()
                    .find(|(_, id)| {
                        nodes
                            .get(**id)
                            .is_some_and(|n| n.tag.eq_ignore_ascii_case(name))
                    })
                    .map(|(idx, _)| idx)
                {
                    stack.truncate(pos);
                }
            }
            BorrowedTokenKind::Text(t) => {
                if let Some(&parent) = stack.last()
                    && let Some(parent_node) = nodes.get_mut(parent)
                {
                    parent_node
                        .children
                        .push(Child::Text(t.as_ref().to_owned()));
                }
            }
            BorrowedTokenKind::Comment(_) => {}
        }
    }
    Ok((nodes, 0))
}

fn find_svg_root(nodes: &[Node], node_id: usize) -> Option<usize> {
    let mut queue = vec![node_id];
    let mut head = 0;
    while head < queue.len() {
        let cur = queue[head];
        head += 1;
        let node = nodes.get(cur)?;
        if node.tag.eq_ignore_ascii_case("svg") {
            return Some(cur);
        }
        for child in &node.children {
            if let Child::Element(cid) = *child {
                queue.push(cid);
            }
        }
    }
    None
}

type CachedClip = Option<(Arc<[(Vec<PathSeg>, FillRule)]>, Transform, bool)>;
type ViewportCacheKey = (usize, u64, u64);

struct SvgParser<'a> {
    nodes: Vec<Node>,
    limits: &'a SvgLimits,
    ids: HashMap<String, usize>,
    css_rules: Vec<CssRule>,
    unsupported: Vec<UnsupportedFeature>,
    total_segments: usize,
    total_items: usize,
    total_text_bytes: usize,
    visited_elements: usize,
    use_expansions: usize,
    use_stack: Vec<usize>,
    ancestors: Vec<usize>,
    clip_cache: Vec<(ViewportCacheKey, CachedClip)>,
    gradient_cache: Vec<(ViewportCacheKey, Option<Paint>)>,
    viewport_w: f64,
    viewport_h: f64,
}

impl<'a> SvgParser<'a> {
    fn new(nodes: Vec<Node>, limits: &'a SvgLimits) -> Self {
        Self {
            nodes,
            limits,
            ids: HashMap::new(),
            css_rules: Vec::new(),
            unsupported: Vec::new(),
            total_segments: 0,
            total_items: 0,
            total_text_bytes: 0,
            visited_elements: 0,
            use_expansions: 0,
            use_stack: Vec::new(),
            ancestors: Vec::new(),
            clip_cache: Vec::new(),
            gradient_cache: Vec::new(),
            viewport_w: 300.0,
            viewport_h: 150.0,
        }
    }

    fn charge_visit(&mut self) -> VecResult<()> {
        self.visited_elements = self.visited_elements.saturating_add(1);
        let limit = self
            .limits
            .max_elements
            .saturating_mul(4)
            .max(MAX_SCENE_ITEMS);
        if self.visited_elements > limit {
            return Err(limit_err("max_scene_items"));
        }
        Ok(())
    }

    fn charge_item(&mut self) -> VecResult<()> {
        self.total_items = self.total_items.saturating_add(1);
        if self.total_items > MAX_SCENE_ITEMS {
            return Err(limit_err("max_scene_items"));
        }
        Ok(())
    }

    fn charge_text_bytes(&mut self, bytes: usize) -> VecResult<()> {
        let limit = self.limits.max_bytes.min(MAX_SCENE_TEXT_BYTES);
        self.total_text_bytes = self.total_text_bytes.saturating_add(bytes);
        if self.total_text_bytes > limit {
            return Err(limit_err("max_text_bytes"));
        }
        Ok(())
    }

    fn remaining_text_bytes(&self) -> usize {
        self.limits
            .max_bytes
            .min(MAX_SCENE_TEXT_BYTES)
            .saturating_sub(self.total_text_bytes)
    }

    fn note_unsupported(&mut self, feature: &str, detail: impl Into<String>) {
        self.unsupported.push(UnsupportedFeature {
            feature: feature.to_owned(),
            detail: detail.into(),
        });
    }

    /// Indexes all `id` attributes and parses `<style>` stylesheets across the SVG tree.
    fn index_dom(&mut self, root_id: usize) {
        let mut stack = vec![root_id];
        let mut style_blocks = Vec::new();
        while let Some(id) = stack.pop() {
            let Some(node) = self.nodes.get(id) else {
                continue;
            };
            if let Some(elem_id) = node.attr("id")
                && !elem_id.is_empty()
            {
                self.ids.entry(elem_id.to_owned()).or_insert(id);
            }
            if node.tag.eq_ignore_ascii_case("style") {
                let mut css = String::new();
                for child in &node.children {
                    if let Child::Text(t) = child {
                        css.push_str(t);
                    }
                }
                if !css.is_empty() {
                    style_blocks.push(css);
                }
            }
            for child in node.children.iter().rev() {
                if let Child::Element(cid) = *child {
                    stack.push(cid);
                }
            }
        }
        for css in style_blocks {
            self.parse_stylesheet(&css);
        }
    }

    fn parse_stylesheet(&mut self, css: &str) {
        let stripped = strip_css_comments(css);
        let mut rest = stripped.as_str();
        while !rest.is_empty() {
            rest = rest.trim_start();
            if rest.is_empty() {
                break;
            }
            if rest.starts_with('@') {
                let is_font_face = rest
                    .get(..10)
                    .is_some_and(|s| s.eq_ignore_ascii_case("@font-face"));
                if is_font_face {
                    self.note_unsupported("@font-face", "CSS @font-face rule ignored");
                }
                rest = skip_css_at_rule(rest);
                continue;
            }
            let Some((selectors_str, after_open)) = rest.split_once('{') else {
                break;
            };
            let Some((body, tail)) = after_open.split_once('}') else {
                break;
            };
            rest = tail;

            let decls = parse_style_decls(body);
            if decls.is_empty() {
                continue;
            }
            let shared_decls: Arc<[(String, String)]> = Arc::from(decls);
            for sel_raw in selectors_str.split(',') {
                if self.css_rules.len() >= 16_384 {
                    break;
                }
                if let Some(selector) = parse_simple_selector(sel_raw) {
                    self.css_rules.push(CssRule {
                        selector,
                        decls: Arc::clone(&shared_decls),
                    });
                }
            }
        }
    }

    fn build_scene(&mut self, svg_id: usize) -> VecResult<Scene> {
        let (view_box, width, height) = {
            let root = self.nodes.get(svg_id).ok_or_else(|| {
                BoxVecErr(Box::new(VectorError::InvalidSvg(
                    "invalid root node".to_owned(),
                )))
            })?;
            let view_box = root.attr("viewBox").and_then(parse_view_box);
            let default_w = view_box.map_or(300.0, |vb| vb[2]);
            let default_h = view_box.map_or(150.0, |vb| vb[3]);
            let width = root
                .attr("width")
                .and_then(|v| parse_length(v, default_w, 16.0))
                .filter(|&v| v > 0.0)
                .unwrap_or(default_w);
            let height = root
                .attr("height")
                .and_then(|v| parse_length(v, default_h, 16.0))
                .filter(|&v| v > 0.0)
                .unwrap_or(default_h);
            (view_box, width, height)
        };
        self.viewport_w = view_box.map_or(width, |vb| vb[2]);
        self.viewport_h = view_box.map_or(height, |vb| vb[3]);

        let mut items = Vec::new();
        let base_style = StyleState::default();
        self.visit_element(
            svg_id,
            &base_style,
            Transform::identity(),
            0,
            true,
            &mut items,
        )?;

        let baseline = self.root_baseline(svg_id, height);
        Ok(Scene {
            width,
            height,
            view_box,
            baseline,
            items,
        })
    }

    /// The root `vertical-align` in the units of `height`, measured from the
    /// bottom edge. A negative value puts the baseline above the bottom edge,
    /// which is how MathJax reports the depth of a formula. A percentage, or
    /// a shift larger than `height`, gives no baseline.
    fn root_baseline(&self, svg_id: usize, height: f64) -> Option<f64> {
        let props = self.collect_properties(svg_id);
        let lower = props.get("vertical-align")?.trim().to_ascii_lowercase();
        let shift = match lower.as_str() {
            "baseline" => 0.0,
            "sub" => -0.28 * ROOT_FONT_SIZE,
            "super" => 0.4 * ROOT_FONT_SIZE,
            // CSS resolves a percentage against the line height, which an
            // SVG image does not know.
            _ if lower.ends_with('%') => return None,
            _ => parse_length(&lower, height, ROOT_FONT_SIZE)?,
        };
        (shift.abs() <= height).then_some(-shift)
    }

    fn visit_element(
        &mut self,
        node_id: usize,
        parent_style: &StyleState,
        parent_xform: Transform,
        depth: usize,
        is_root_svg: bool,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        if depth > self.limits.max_depth {
            return Err(limit_err("max_depth"));
        }
        self.charge_visit()?;
        let Some(node) = self.nodes.get(node_id) else {
            return Ok(());
        };
        let tag = node.tag.clone();
        let props = self.collect_properties(node_id);
        if self.skip_element(node_id, &tag, &props) {
            return Ok(());
        }

        let local_xform = self
            .nodes
            .get(node_id)
            .and_then(|n| n.attr("transform"))
            .map(parse_transform)
            .unwrap_or_default();
        let xform = parent_xform.multiply(local_xform);

        let mut style = apply_properties(parent_style, &props);
        let bbox_clip_id = self.apply_clip_path(&props, xform, depth, &mut style)?;

        weavon_ast::match_name! { tag.to_ascii_lowercase().as_str(),
            "svg" => self.visit_svg_element(node_id, &style, xform, depth, is_root_svg, items)?,
            "g" | "a" | "symbol" => {
                if bbox_clip_id.is_some() {
                    self.note_unsupported(
                        "clipPathUnits",
                        "objectBoundingBox clips on containers and text are not supported",
                    );
                }
                self.visit_children(node_id, &style, xform, depth, items)?;
            },
            "use" => self.visit_use(node_id, &style, xform, depth, items)?,
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                if !style.visible {
                    return Ok(());
                }
                let segs = self.extract_shape_path(node_id, &tag, style.font_size)?;
                if segs.is_empty() {
                    return Ok(());
                }
                let clip = if let Some(cid) = bbox_clip_id {
                    match self.resolve_obb_clip(&cid, &segs, xform, depth)? {
                        Some(obb_clip) => Some(push_clip(&style.clip, obb_clip)),
                        None => style.clip.clone(),
                    }
                } else {
                    style.clip.clone()
                };
                let fill = self.resolve_fill(&style);
                let stroke = self.resolve_stroke(&style);
                let stroke_w = stroke.as_ref().map_or(1.0, |s| s.width);
                let marker_start = props
                    .get("marker-start")
                    .and_then(|v| extract_url_id(v))
                    .and_then(|ms| path_endpoint_tangent(&segs, true).map(|ep| (ms, ep)));
                let marker_end = props
                    .get("marker-end")
                    .and_then(|v| extract_url_id(v))
                    .and_then(|me| path_endpoint_tangent(&segs, false).map(|ep| (me, ep)));
                if fill.is_some() || stroke.is_some() {
                    self.charge_item()?;
                    items.push(Item::Path {
                        segs,
                        fill,
                        stroke,
                        transform: xform,
                        clip,
                        opacity: style.opacity,
                    });
                }
                // Expand `marker-start` / `marker-end` (used by Weavon diagrams).
                if let Some((ms, ep)) = marker_start {
                    self.emit_marker(&ms, ep, true, stroke_w, &style, xform, depth, items)?;
                }
                if let Some((me, ep)) = marker_end {
                    self.emit_marker(&me, ep, false, stroke_w, &style, xform, depth, items)?;
                }
            },
            "text" => {
                if bbox_clip_id.is_some() {
                    self.note_unsupported(
                        "clipPathUnits",
                        "objectBoundingBox clips on containers and text are not supported",
                    );
                }
                if !style.visible {
                    return Ok(());
                }
                self.emit_text_element(node_id, &style, xform, depth, items)?;
            },
            // Unknown container element: still traverse children gracefully.
            _ => self.visit_children(node_id, &style, xform, depth, items)?,
        }
        Ok(())
    }

    fn skip_element(&mut self, node_id: usize, tag: &str, props: &HashMap<String, String>) -> bool {
        // Check `display: none` before descending into children.
        if props
            .get("display")
            .is_some_and(|v| v.eq_ignore_ascii_case("none"))
        {
            return true;
        }

        // Record unsupported attributes on visible elements.
        if let Some(f) = props.get("filter")
            && !f.eq_ignore_ascii_case("none")
        {
            self.note_unsupported("filter", weavon_ast::join_text!("filter=\"", f, "\""));
        }
        if let Some(m) = props.get("mask")
            && !m.eq_ignore_ascii_case("none")
        {
            self.note_unsupported("mask", weavon_ast::join_text!("mask=\"", m, "\""));
        }

        // Handle non-rendered container or unsupported element tags.
        match tag.to_ascii_lowercase().as_str() {
            "defs" | "style" | "title" | "desc" | "metadata" | "clippath" | "lineargradient"
            | "radialgradient" | "marker" => true,
            // A symbol is drawn only as the target of a `<use>` element.
            "symbol" if self.use_stack.last() != Some(&node_id) => true,
            "filter" => {
                self.note_unsupported("filter", "<filter> element is not supported");
                true
            }
            "mask" => {
                self.note_unsupported("mask", "<mask> element is not supported");
                true
            }
            "pattern" => {
                self.note_unsupported("pattern", "<pattern> element is not supported");
                true
            }
            "foreignobject" => {
                self.note_unsupported("foreignObject", "<foreignObject> element is not supported");
                true
            }
            "image" => {
                let href = self
                    .nodes
                    .get(node_id)
                    .and_then(Node::href)
                    .unwrap_or("")
                    .to_owned();
                self.note_unsupported(
                    "image",
                    weavon_ast::join_text!("<image> reference \"", href, "\" is not supported"),
                );
                true
            }
            _ => false,
        }
    }

    fn apply_clip_path(
        &mut self,
        props: &HashMap<String, String>,
        xform: Transform,
        depth: usize,
        style: &mut StyleState,
    ) -> VecResult<Option<String>> {
        if let Some(clip_attr) = props.get("clip-path")
            && let Some(cid) = extract_url_id(clip_attr)
            && let Some((clip_paths, clip_xform, is_obb)) = self.resolve_clip_path(&cid, depth)?
        {
            if is_obb {
                return Ok(Some(cid));
            }
            style.clip = Some(push_clip(
                &style.clip,
                ClipPath {
                    paths: clip_paths,
                    transform: xform.multiply(clip_xform),
                },
            ));
        }
        Ok(None)
    }

    fn visit_children(
        &mut self,
        node_id: usize,
        style: &StyleState,
        xform: Transform,
        depth: usize,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        let children = self.element_children(node_id);
        self.ancestors.push(node_id);
        let mut res = Ok(());
        for cid in children {
            if let Err(err) = self.visit_element(cid, style, xform, depth + 1, false, items) {
                res = Err(err);
                break;
            }
        }
        self.ancestors.pop();
        res
    }

    fn visit_svg_element(
        &mut self,
        node_id: usize,
        style: &StyleState,
        mut xform: Transform,
        depth: usize,
        is_root_svg: bool,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        let parent_viewport = (self.viewport_w, self.viewport_h);
        if !is_root_svg {
            let Some(node) = self.nodes.get(node_id) else {
                return Ok(());
            };
            let length = |name, reference| {
                node.attr(name)
                    .and_then(|v| parse_length(v, reference, style.font_size))
            };
            let x = length("x", self.viewport_w).unwrap_or(0.0);
            let y = length("y", self.viewport_h).unwrap_or(0.0);
            let width = length("width", self.viewport_w).unwrap_or(self.viewport_w);
            let height = length("height", self.viewport_h).unwrap_or(self.viewport_h);
            if width <= 0.0 || height <= 0.0 {
                return Ok(());
            }
            xform = xform.multiply(Transform::translate(x, y));
            let view_box = node.attr("viewBox").and_then(parse_view_box);
            if view_box.is_some() {
                let sub = Scene {
                    width,
                    height,
                    view_box,
                    baseline: None,
                    items: Vec::new(),
                };
                xform = xform.multiply(sub.view_box_transform());
            }
            self.viewport_w = view_box.map_or(width, |vb| vb[2]);
            self.viewport_h = view_box.map_or(height, |vb| vb[3]);
        }
        let res = self.visit_children(node_id, style, xform, depth, items);
        (self.viewport_w, self.viewport_h) = parent_viewport;
        res
    }

    fn visit_use(
        &mut self,
        node_id: usize,
        style: &StyleState,
        xform: Transform,
        depth: usize,
        items: &mut Vec<Item>,
    ) -> VecResult<()> {
        let (href, ux, uy) = self
            .nodes
            .get(node_id)
            .map(|n| {
                let href = n.href().map(str::to_owned);
                let ux = n
                    .attr("x")
                    .and_then(|v| parse_length(v, self.viewport_w, style.font_size))
                    .unwrap_or(0.0);
                let uy = n
                    .attr("y")
                    .and_then(|v| parse_length(v, self.viewport_h, style.font_size))
                    .unwrap_or(0.0);
                (href, ux, uy)
            })
            .unwrap_or((None, 0.0, 0.0));
        let Some(href) = href else {
            return Ok(());
        };
        let Some(target_name) = href.trim().strip_prefix('#') else {
            return Ok(());
        };
        let Some(&target_id) = self.ids.get(target_name) else {
            return Ok(());
        };
        if self.use_stack.contains(&target_id) {
            return Err(BoxVecErr(Box::new(VectorError::UseCycle(
                target_name.to_owned(),
            ))));
        }
        self.use_expansions = self.use_expansions.saturating_add(1);
        if self.use_expansions > self.limits.max_use_expansions {
            return Err(limit_err("max_use_expansions"));
        }
        let mut use_xform = xform.multiply(Transform::translate(ux, uy));
        let parent_viewport = (self.viewport_w, self.viewport_h);
        if let Some(symbol) = self
            .nodes
            .get(target_id)
            .filter(|n| n.tag.eq_ignore_ascii_case("symbol"))
        {
            // The symbol is drawn like a nested `<svg>`. Its width and height come
            // from the `<use>` element, or else fill the current viewport.
            let size = |name, reference| {
                self.nodes
                    .get(node_id)
                    .and_then(|n| n.attr(name))
                    .and_then(|v| parse_length(v, reference, style.font_size))
                    .unwrap_or(reference)
            };
            let width = size("width", self.viewport_w);
            let height = size("height", self.viewport_h);
            if width <= 0.0 || height <= 0.0 {
                return Ok(());
            }
            let view_box = symbol.attr("viewBox").and_then(parse_view_box);
            let viewport = Scene {
                width,
                height,
                view_box,
                baseline: None,
                items: Vec::new(),
            };
            use_xform = use_xform.multiply(viewport.view_box_transform());
            self.viewport_w = view_box.map_or(width, |vb| vb[2]);
            self.viewport_h = view_box.map_or(height, |vb| vb[3]);
        }
        self.use_stack.push(target_id);
        let res = self.visit_element(target_id, style, use_xform, depth + 1, false, items);
        self.use_stack.pop();
        (self.viewport_w, self.viewport_h) = parent_viewport;
        res
    }

    fn element_children(&self, node_id: usize) -> Vec<usize> {
        self.nodes
            .get(node_id)
            .map(|n| {
                n.children
                    .iter()
                    .filter_map(|c| match *c {
                        Child::Element(id) => Some(id),
                        Child::Text(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Computes cascaded style properties for `node_id`:
    /// presentation attributes < `<style>` rules (by specificity) < inline `style="..."`.
    fn collect_properties(&self, node_id: usize) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let Some(node) = self.nodes.get(node_id) else {
            return map;
        };
        // 1. Presentation attributes (lowest precedence).
        for (k, v) in &node.attrs {
            let lower = k.to_ascii_lowercase();
            if lower != "style" && lower != "class" && lower != "id" && lower != "transform" {
                map.insert(lower, v.trim().to_owned());
            }
        }
        // 2. `<style>` rules ordered by specificity then source order.
        let mut matched: Vec<_> = self
            .css_rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.selector.matches(node, &self.nodes, &self.ancestors))
            .map(|(idx, rule)| (rule.selector.specificity(), idx, &*rule.decls))
            .collect();
        matched.sort_cold_by_key(|&(spec, idx, _)| (spec, idx));
        for (_, _, decls) in matched {
            for (k, v) in decls {
                map.insert(k.clone(), v.clone());
            }
        }
        // 3. Inline `style="..."` (highest precedence).
        if let Some(inline) = node.attr("style") {
            for (k, v) in parse_style_decls(inline) {
                map.insert(k, v);
            }
        }
        map
    }
}

fn push_clip(existing: &Option<Arc<[ClipPath]>>, clip: ClipPath) -> Arc<[ClipPath]> {
    match existing {
        Some(prev) => {
            let mut list = Vec::with_capacity(prev.len() + 1);
            list.extend(prev.iter().cloned());
            list.push(clip);
            Arc::from(list)
        }
        None => Arc::from([clip]),
    }
}
