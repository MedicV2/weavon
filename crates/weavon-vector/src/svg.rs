//! Pure-Rust SVG subset parser built on `weavon-tagsoup`.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::Arc;

use weavon_tagsoup::{BorrowedTokenKind, tokenize_borrowed};

/// Global upper bound on emitted [`Item`]s in a parsed [`Scene`].
pub const MAX_SCENE_ITEMS: usize = 50_000;

/// Maximum number of `<stop>` entries retained for a single SVG gradient.
pub const MAX_GRADIENT_STOPS: usize = 256;

/// Upper bound on total text bytes emitted across all [`TextItem`]s in a [`Scene`].
const MAX_SCENE_TEXT_BYTES: usize = 4 * 1024 * 1024;

use crate::scene::{
    ClipPath, Color, Fill, FillRule, GradientStop, GradientUnits, Item, LineCap, LineJoin,
    LinearGradient, Paint, PathSeg, RadialGradient, Scene, SpreadMethod, Stroke, TextAnchor,
    TextItem, Transform, path_bounds,
};
use crate::svg_path::{
    Cursor, ellipse_path, parse_path_data, parse_points, parse_transform, rect_path,
};
use crate::{SvgLimits, UnsupportedFeature, VectorError};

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

/// Simple CSS rule parsed from `<style>` blocks.
struct CssRule {
    selector: Selector,
    decls: Arc<[(String, String)]>,
}

enum Selector {
    Tag(String),
    Class(String),
    TagClass(String, String),
    Id(String),
}

impl Selector {
    fn specificity(&self) -> u8 {
        match self {
            Selector::Tag(_) => 1,
            Selector::Class(_) => 2,
            Selector::TagClass(_, _) => 3,
            Selector::Id(_) => 4,
        }
    }

    fn matches(&self, node: &Node) -> bool {
        match self {
            Selector::Tag(t) => node.tag.eq_ignore_ascii_case(t),
            Selector::Class(c) => node
                .attr("class")
                .is_some_and(|classes| classes.split_ascii_whitespace().any(|tok| tok == c)),
            Selector::TagClass(t, c) => {
                node.tag.eq_ignore_ascii_case(t)
                    && node
                        .attr("class")
                        .is_some_and(|classes| classes.split_ascii_whitespace().any(|tok| tok == c))
            }
            Selector::Id(id) => node.attr("id").is_some_and(|nid| nid == id),
        }
    }
}

/// Inherited SVG presentation state during traversal.
#[derive(Clone)]
struct StyleState {
    color: Color,
    fill: Option<PaintSpec>,
    fill_opacity: f64,
    fill_rule: FillRule,
    stroke: Option<PaintSpec>,
    stroke_width: f64,
    stroke_opacity: f64,
    stroke_linecap: LineCap,
    stroke_linejoin: LineJoin,
    stroke_miterlimit: f64,
    stroke_dasharray: Vec<f64>,
    stroke_dashoffset: f64,
    opacity: f64,
    font_family: String,
    font_size: f64,
    bold: bool,
    italic: bool,
    text_anchor: TextAnchor,
    dominant_baseline: BaselineAlign,
    visible: bool,
    clip: Option<Arc<[ClipPath]>>,
}

#[derive(Clone, Copy)]
enum BaselineAlign {
    Auto,
    Central,
    Hanging,
}

#[derive(Clone)]
enum PaintSpec {
    Color(Color),
    CurrentColor,
    Url(String, Option<Color>),
}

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
            font_size: 16.0,
            bold: false,
            italic: false,
            text_anchor: TextAnchor::Start,
            dominant_baseline: BaselineAlign::Auto,
            visible: true,
            clip: None,
        }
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

fn build_dom(text: &str, limits: &SvgLimits) -> Result<(Vec<Node>, usize), VectorError> {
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
                    return Err(VectorError::LimitExceeded("max_elements"));
                }
                let depth = stack.len(); // 0 is synthetic document root
                if depth > limits.max_depth {
                    return Err(VectorError::LimitExceeded("max_depth"));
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
                    .find(|(_, id)| nodes[**id].tag.eq_ignore_ascii_case(name))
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

struct CachedGradient {
    viewport: (f64, f64),
    paint: Option<Paint>,
}

#[allow(clippy::type_complexity)]
type CachedClip = Option<(Arc<[(Vec<PathSeg>, FillRule)]>, Transform, bool)>;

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
    clip_cache: HashMap<usize, CachedClip>,
    gradient_cache: HashMap<usize, CachedGradient>,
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
            clip_cache: HashMap::new(),
            gradient_cache: HashMap::new(),
            viewport_w: 300.0,
            viewport_h: 150.0,
        }
    }

    fn charge_visit(&mut self) -> Result<(), VectorError> {
        self.visited_elements = self.visited_elements.saturating_add(1);
        let limit = self
            .limits
            .max_elements
            .saturating_mul(4)
            .max(MAX_SCENE_ITEMS);
        if self.visited_elements > limit {
            return Err(VectorError::LimitExceeded("max_scene_items"));
        }
        Ok(())
    }

    fn charge_item(&mut self) -> Result<(), VectorError> {
        self.total_items = self.total_items.saturating_add(1);
        if self.total_items > MAX_SCENE_ITEMS {
            return Err(VectorError::LimitExceeded("max_scene_items"));
        }
        Ok(())
    }

    fn charge_text_bytes(&mut self, bytes: usize) -> Result<(), VectorError> {
        let limit = self.limits.max_bytes.min(MAX_SCENE_TEXT_BYTES);
        self.total_text_bytes = self.total_text_bytes.saturating_add(bytes);
        if self.total_text_bytes > limit {
            return Err(VectorError::LimitExceeded("max_text_bytes"));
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
            let Some(open) = rest.find('{') else { break };
            let selectors_str = &rest[..open];
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('}') else {
                break;
            };
            let body = &after_open[..close];
            rest = &after_open[close + 1..];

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

    fn build_scene(&mut self, svg_id: usize) -> Result<Scene, VectorError> {
        let (view_box, width, height) = {
            let root = self
                .nodes
                .get(svg_id)
                .ok_or_else(|| VectorError::InvalidSvg("invalid root node".to_owned()))?;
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

        Ok(Scene {
            width,
            height,
            view_box,
            items,
        })
    }

    fn visit_element(
        &mut self,
        node_id: usize,
        parent_style: &StyleState,
        parent_xform: Transform,
        depth: usize,
        is_root_svg: bool,
        items: &mut Vec<Item>,
    ) -> Result<(), VectorError> {
        if depth > self.limits.max_depth {
            return Err(VectorError::LimitExceeded("max_depth"));
        }
        self.charge_visit()?;
        let Some(node) = self.nodes.get(node_id) else {
            return Ok(());
        };
        let tag = node.tag.clone();

        // Check `display: none` before descending into children.
        let props = self.collect_properties(node_id);
        if props
            .get("display")
            .is_some_and(|v| v.eq_ignore_ascii_case("none"))
        {
            return Ok(());
        }

        // Record unsupported attributes on visible elements.
        if let Some(f) = props.get("filter")
            && !f.eq_ignore_ascii_case("none")
        {
            self.note_unsupported("filter", format!("filter=\"{f}\""));
        }
        if let Some(m) = props.get("mask")
            && !m.eq_ignore_ascii_case("none")
        {
            self.note_unsupported("mask", format!("mask=\"{m}\""));
        }

        // Handle non-rendered container or unsupported element tags.
        match tag.to_ascii_lowercase().as_str() {
            "defs" | "style" | "title" | "desc" | "metadata" | "clippath" | "lineargradient"
            | "radialgradient" | "marker" | "symbol" => return Ok(()),
            "filter" => {
                self.note_unsupported("filter", "<filter> element is not supported");
                return Ok(());
            }
            "mask" => {
                self.note_unsupported("mask", "<mask> element is not supported");
                return Ok(());
            }
            "pattern" => {
                self.note_unsupported("pattern", "<pattern> element is not supported");
                return Ok(());
            }
            "foreignobject" => {
                self.note_unsupported("foreignObject", "<foreignObject> element is not supported");
                return Ok(());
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
                    format!("<image> reference \"{href}\" is not supported"),
                );
                return Ok(());
            }
            _ => {}
        }

        let local_xform = self
            .nodes
            .get(node_id)
            .and_then(|n| n.attr("transform"))
            .map(parse_transform)
            .unwrap_or_default();
        let mut xform = parent_xform.multiply(local_xform);

        let mut style = apply_properties(parent_style, &props);

        // Resolve element-level clip-path (in post-transform user space).
        let mut bbox_clip_id: Option<String> = None;
        if let Some(clip_attr) = props.get("clip-path")
            && let Some(cid) = extract_url_id(clip_attr)
            && let Some((clip_paths, clip_xform, is_obb)) = self.resolve_clip_path(&cid, depth)?
        {
            if is_obb {
                bbox_clip_id = Some(cid);
            } else {
                style.clip = Some(push_clip(
                    &style.clip,
                    ClipPath {
                        paths: clip_paths,
                        transform: xform.multiply(clip_xform),
                    },
                ));
            }
        }

        match tag.to_ascii_lowercase().as_str() {
            "svg" => {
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
                            items: Vec::new(),
                        };
                        xform = xform.multiply(sub.view_box_transform());
                    }
                    self.viewport_w = view_box.map_or(width, |vb| vb[2]);
                    self.viewport_h = view_box.map_or(height, |vb| vb[3]);
                }
                let children = self.element_children(node_id);
                for cid in children {
                    self.visit_element(cid, &style, xform, depth + 1, false, items)?;
                }
                (self.viewport_w, self.viewport_h) = parent_viewport;
            }
            "g" | "a" => {
                let children = self.element_children(node_id);
                for cid in children {
                    self.visit_element(cid, &style, xform, depth + 1, false, items)?;
                }
            }
            "use" => {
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
                if let Some(href) = href
                    && let Some(target_name) = href.trim().strip_prefix('#')
                    && let Some(&target_id) = self.ids.get(target_name)
                {
                    if self.use_stack.contains(&target_id) {
                        return Err(VectorError::UseCycle(target_name.to_owned()));
                    }
                    self.use_expansions = self.use_expansions.saturating_add(1);
                    if self.use_expansions > self.limits.max_use_expansions {
                        return Err(VectorError::LimitExceeded("max_use_expansions"));
                    }
                    let use_xform = xform.multiply(Transform::translate(ux, uy));
                    self.use_stack.push(target_id);
                    let res =
                        self.visit_element(target_id, &style, use_xform, depth + 1, false, items);
                    self.use_stack.pop();
                    res?;
                }
            }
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
            }
            "text" => {
                if !style.visible {
                    return Ok(());
                }
                self.emit_text_element(node_id, &style, xform, items)?;
            }
            _ => {
                // Unknown container element: still traverse children gracefully.
                let children = self.element_children(node_id);
                for cid in children {
                    self.visit_element(cid, &style, xform, depth + 1, false, items)?;
                }
            }
        }
        Ok(())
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
            .filter(|(_, rule)| rule.selector.matches(node))
            .map(|(idx, rule)| (rule.selector.specificity(), idx, &*rule.decls))
            .collect();
        matched.sort_by_key(|&(spec, idx, _)| (spec, idx));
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

    fn extract_shape_path(
        &mut self,
        node_id: usize,
        tag: &str,
        font_size: f64,
    ) -> Result<Vec<PathSeg>, VectorError> {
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

        let segs = match tag.to_ascii_lowercase().as_str() {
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
            }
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
            }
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
            }
            "line" => {
                let x1 = get_len("x1", vw).unwrap_or(0.0);
                let y1 = get_len("y1", vh).unwrap_or(0.0);
                let x2 = get_len("x2", vw).unwrap_or(0.0);
                let y2 = get_len("y2", vh).unwrap_or(0.0);
                self.charge_segments(2)?;
                vec![PathSeg::MoveTo(x1, y1), PathSeg::LineTo(x2, y2)]
            }
            "polyline" => {
                let pts = node.attr("points").unwrap_or("").to_owned();
                parse_points(&pts, false, self.limits, &mut self.total_segments)?
            }
            "polygon" => {
                let pts = node.attr("points").unwrap_or("").to_owned();
                parse_points(&pts, true, self.limits, &mut self.total_segments)?
            }
            "path" => {
                let d = node.attr("d").unwrap_or("").to_owned();
                parse_path_data(&d, self.limits, &mut self.total_segments)?
            }
            _ => Vec::new(),
        };
        Ok(segs)
    }

    fn charge_segments(&mut self, count: usize) -> Result<(), VectorError> {
        self.total_segments = self.total_segments.saturating_add(count);
        if self.total_segments > self.limits.max_path_segments {
            return Err(VectorError::LimitExceeded("max_path_segments"));
        }
        Ok(())
    }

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
                            format!("pattern paint server url(#{id}) is not supported"),
                        );
                    }
                    fallback.map(Paint::Solid)
                }
            }
        }
    }

    fn resolve_fill(&mut self, style: &StyleState) -> Option<Fill> {
        let spec = style.fill.as_ref()?.clone();
        let paint = self.resolve_paint(&spec, style.color)?;
        Some(Fill {
            paint,
            rule: style.fill_rule,
            opacity: style.fill_opacity,
        })
    }

    fn resolve_stroke(&mut self, style: &StyleState) -> Option<Stroke> {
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

    fn resolve_gradient(&mut self, id: &str) -> Option<Paint> {
        let &node_id = self.ids.get(id)?;
        let viewport = (self.viewport_w, self.viewport_h);
        if let Some(cached) = self.gradient_cache.get(&node_id)
            && cached.viewport == viewport
        {
            return cached.paint.clone();
        }
        let paint = self.resolve_gradient_uncached(node_id);
        self.gradient_cache.insert(
            node_id,
            CachedGradient {
                viewport,
                paint: paint.clone(),
            },
        );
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

    #[allow(clippy::type_complexity)]
    fn resolve_clip_path(
        &mut self,
        id: &str,
        depth: usize,
    ) -> Result<Option<(Arc<[(Vec<PathSeg>, FillRule)]>, Transform, bool)>, VectorError> {
        let Some(&node_id) = self.ids.get(id) else {
            return Ok(None);
        };
        if let Some(cached) = self.clip_cache.get(&node_id) {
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
            self.clip_cache.insert(node_id, None);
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
        self.clip_cache.insert(node_id, resolved.clone());
        Ok(resolved)
    }

    fn resolve_obb_clip(
        &mut self,
        id: &str,
        segs: &[PathSeg],
        item_xform: Transform,
        depth: usize,
    ) -> Result<Option<ClipPath>, VectorError> {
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
    ) -> Result<(), VectorError> {
        if depth > self.limits.max_depth {
            return Err(VectorError::LimitExceeded("max_depth"));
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
        match tag.to_ascii_lowercase().as_str() {
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                let mut segs = self.extract_shape_path(node_id, &tag, 16.0)?;
                if !segs.is_empty() {
                    if !xform.is_identity() {
                        transform_path(&mut segs, xform);
                    }
                    out.push((segs, clip_rule));
                }
            }
            "use" => {
                if let Some(href) = href
                    && let Some(name) = href.trim().strip_prefix('#')
                    && let Some(&tid) = self.ids.get(name)
                    && !self.use_stack.contains(&tid)
                {
                    self.use_expansions = self.use_expansions.saturating_add(1);
                    if self.use_expansions > self.limits.max_use_expansions {
                        return Err(VectorError::LimitExceeded("max_use_expansions"));
                    }
                    self.use_stack.push(tid);
                    let res = self.collect_clip_shapes(tid, xform, depth + 1, out);
                    self.use_stack.pop();
                    res?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_marker(
        &mut self,
        marker_id: &str,
        endpoint: (f64, f64, f64),
        at_start: bool,
        stroke_width: f64,
        parent_style: &StyleState,
        parent_xform: Transform,
        depth: usize,
        items: &mut Vec<Item>,
    ) -> Result<(), VectorError> {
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

    fn emit_text_element(
        &mut self,
        node_id: usize,
        style: &StyleState,
        xform: Transform,
        items: &mut Vec<Item>,
    ) -> Result<(), VectorError> {
        let (base_x, base_y, child_count) = {
            let Some(node) = self.nodes.get(node_id) else {
                return Ok(());
            };
            let x = node
                .attr("x")
                .and_then(|v| parse_first_length(v, self.viewport_w, style.font_size))
                .unwrap_or(0.0);
            let y = node
                .attr("y")
                .and_then(|v| parse_first_length(v, self.viewport_h, style.font_size))
                .unwrap_or(0.0);
            let dx = node
                .attr("dx")
                .and_then(|v| parse_first_length(v, self.viewport_w, style.font_size))
                .unwrap_or(0.0);
            let dy = node
                .attr("dy")
                .and_then(|v| parse_first_length(v, self.viewport_h, style.font_size))
                .unwrap_or(0.0);
            (x + dx, y + dy, node.children.len())
        };
        let mut cur_x = base_x;
        let mut cur_y = base_y;

        for child_idx in 0..child_count {
            let child_kind = match self
                .nodes
                .get(node_id)
                .and_then(|n| n.children.get(child_idx))
            {
                Some(Child::Text(_)) => EitherText::TextIndex(child_idx),
                Some(Child::Element(id)) => EitherText::Elem(*id),
                None => continue,
            };
            match child_kind {
                EitherText::TextIndex(idx) => {
                    let cleaned = {
                        let Some(Child::Text(raw)) =
                            self.nodes.get(node_id).and_then(|n| n.children.get(idx))
                        else {
                            continue;
                        };
                        collapse_svg_text(raw, self.remaining_text_bytes())?
                    };
                    if cleaned.is_empty() {
                        continue;
                    }
                    self.push_text_item(cleaned, cur_x, cur_y, style, xform, items)?;
                }
                EitherText::Elem(cid) => {
                    let is_tspan = self
                        .nodes
                        .get(cid)
                        .is_some_and(|n| n.tag.eq_ignore_ascii_case("tspan"));
                    if !is_tspan {
                        continue;
                    }
                    self.charge_visit()?;
                    let tprops = self.collect_properties(cid);
                    let tstyle = apply_properties(style, &tprops);
                    let max_rem = self.remaining_text_bytes();
                    let max_depth = self.limits.max_depth;
                    let (tx, ty, text) = {
                        let Some(tnode) = self.nodes.get(cid) else {
                            continue;
                        };
                        let x = tnode
                            .attr("x")
                            .and_then(|v| parse_first_length(v, self.viewport_w, tstyle.font_size))
                            .unwrap_or(cur_x);
                        let y = tnode
                            .attr("y")
                            .and_then(|v| parse_first_length(v, self.viewport_h, tstyle.font_size))
                            .unwrap_or(cur_y);
                        let dx = tnode
                            .attr("dx")
                            .and_then(|v| parse_first_length(v, self.viewport_w, tstyle.font_size))
                            .unwrap_or(0.0);
                        let dy = tnode
                            .attr("dy")
                            .and_then(|v| parse_first_length(v, self.viewport_h, tstyle.font_size))
                            .unwrap_or(0.0);
                        let mut buf = String::new();
                        collect_nested_text(&self.nodes, cid, 0, max_depth, max_rem, &mut buf)?;
                        (x + dx, y + dy, buf)
                    };
                    cur_x = tx;
                    cur_y = ty;
                    let cleaned = collapse_svg_text(&text, max_rem)?;
                    if cleaned.is_empty() || !tstyle.visible {
                        continue;
                    }
                    self.push_text_item(cleaned, cur_x, cur_y, &tstyle, xform, items)?;
                }
            }
        }
        Ok(())
    }

    fn push_text_item(
        &mut self,
        text: String,
        x: f64,
        y: f64,
        style: &StyleState,
        xform: Transform,
        items: &mut Vec<Item>,
    ) -> Result<(), VectorError> {
        self.charge_item()?;
        self.charge_text_bytes(text.len())?;
        let baseline_y = match style.dominant_baseline {
            BaselineAlign::Auto => y,
            BaselineAlign::Central => y + style.font_size * 0.35,
            BaselineAlign::Hanging => y + style.font_size * 0.8,
        };
        let fill = self.resolve_fill(style).map(|mut f| {
            f.opacity *= style.opacity;
            f
        });
        let stroke = self.resolve_stroke(style).map(|mut s| {
            s.opacity *= style.opacity;
            s
        });
        items.push(Item::Text(TextItem {
            text,
            x,
            y: baseline_y,
            font_family: style.font_family.clone(),
            font_size: style.font_size,
            bold: style.bold,
            italic: style.italic,
            anchor: style.text_anchor,
            fill,
            stroke,
            transform: xform,
        }));
        Ok(())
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

enum EitherText {
    TextIndex(usize),
    Elem(usize),
}

fn collect_nested_text(
    nodes: &[Node],
    id: usize,
    depth: usize,
    max_depth: usize,
    max_bytes: usize,
    out: &mut String,
) -> Result<(), VectorError> {
    if depth > max_depth {
        return Err(VectorError::LimitExceeded("max_depth"));
    }
    let Some(node) = nodes.get(id) else {
        return Ok(());
    };
    for child in &node.children {
        match child {
            Child::Text(t) => {
                if out.len().saturating_add(t.len()) > max_bytes.saturating_mul(2).max(4096) {
                    return Err(VectorError::LimitExceeded("max_text_bytes"));
                }
                out.push_str(t);
            }
            Child::Element(cid) => {
                collect_nested_text(nodes, *cid, depth + 1, max_depth, max_bytes, out)?;
            }
        }
    }
    Ok(())
}

fn collapse_svg_text(raw: &str, max_bytes: usize) -> Result<String, VectorError> {
    let trimmed = raw.trim_matches(|c: char| c.is_ascii_whitespace());
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::with_capacity(trimmed.len().min(max_bytes.min(4096)));
    let mut prev_ws = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_whitespace() {
            if !prev_ws {
                if out.len() >= max_bytes {
                    return Err(VectorError::LimitExceeded("max_text_bytes"));
                }
                out.push(' ');
                prev_ws = true;
            }
        } else {
            if out.len().saturating_add(ch.len_utf8()) > max_bytes {
                return Err(VectorError::LimitExceeded("max_text_bytes"));
            }
            out.push(ch);
            prev_ws = false;
        }
    }
    Ok(out)
}

fn apply_properties(parent: &StyleState, props: &HashMap<String, String>) -> StyleState {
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
        s.bold = match lower.as_str() {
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
        match v.to_ascii_lowercase().as_str() {
            "start" => s.text_anchor = TextAnchor::Start,
            "middle" => s.text_anchor = TextAnchor::Middle,
            "end" => s.text_anchor = TextAnchor::End,
            _ => {}
        }
    }
    if let Some(v) = props.get("dominant-baseline") {
        match v.to_ascii_lowercase().as_str() {
            "central" | "middle" => s.dominant_baseline = BaselineAlign::Central,
            "hanging" | "text-before-edge" => s.dominant_baseline = BaselineAlign::Hanging,
            "auto" | "alphabetic" | "baseline" => s.dominant_baseline = BaselineAlign::Auto,
            _ => {}
        }
    }
    if let Some(v) = props.get("visibility") {
        match v.to_ascii_lowercase().as_str() {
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
        match v.to_ascii_lowercase().as_str() {
            "butt" => s.stroke_linecap = LineCap::Butt,
            "round" => s.stroke_linecap = LineCap::Round,
            "square" => s.stroke_linecap = LineCap::Square,
            _ => {}
        }
    }
    if let Some(v) = props.get("stroke-linejoin") {
        match v.to_ascii_lowercase().as_str() {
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

fn extract_url_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let open = trimmed.find('(')?;
    if !trimmed[..open].trim().eq_ignore_ascii_case("url") {
        return None;
    }
    let after = &trimmed[open + 1..];
    let close = after.find(')')?;
    let inner = after[..close]
        .trim()
        .trim_matches(|c| c == '\'' || c == '"');
    inner.strip_prefix('#').map(str::to_owned)
}

fn parse_view_box(raw: &str) -> Option<[f64; 4]> {
    let mut cur = Cursor::new(raw);
    let x = cur.next_number()?;
    let y = cur.next_number()?;
    let w = cur.next_number()?;
    let h = cur.next_number()?;
    (w > 0.0 && h > 0.0).then_some([x, y, w, h])
}

fn parse_first_length(raw: &str, ref_len: f64, font_size: f64) -> Option<f64> {
    let first = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .find(|s| !s.is_empty())?;
    parse_length(first, ref_len, font_size)
}

fn parse_length(raw: &str, ref_len: f64, font_size: f64) -> Option<f64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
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
    } else if let Some(s) = t.strip_suffix('%') {
        (s, ref_len * 0.01)
    } else {
        (t, 1.0)
    };
    let val: f64 = num_str.trim().parse().ok()?;
    let out = val * factor;
    out.is_finite().then_some(out)
}

fn parse_fraction(raw: &str) -> Option<f64> {
    let t = raw.trim();
    let val = if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f64>().ok()? * 0.01
    } else {
        t.parse::<f64>().ok()?
    };
    val.is_finite().then_some(val)
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn skip_css_at_rule(rest: &str) -> &str {
    let bytes = rest.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b';' if depth == 0 => return &rest[i + 1..],
            b'{' => depth += 1,
            b'}' => {
                if depth <= 1 {
                    return &rest[i + 1..];
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    ""
}

fn parse_style_decls(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for decl in input.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        let val = val
            .strip_suffix("!important")
            .map_or(val, str::trim)
            .to_owned();
        if !key.is_empty() && !val.is_empty() {
            out.push((key, val));
        }
    }
    out
}

fn parse_simple_selector(raw: &str) -> Option<Selector> {
    let sel = raw.trim();
    if sel.is_empty()
        || sel
            .contains(|c: char| c.is_ascii_whitespace() || matches!(c, '>' | '+' | '~' | '[' | ':'))
    {
        return None;
    }
    if let Some(id) = sel.strip_prefix('#') {
        return (!id.is_empty()).then(|| Selector::Id(id.to_owned()));
    }
    if let Some(cls) = sel.strip_prefix('.') {
        return (!cls.is_empty()).then(|| Selector::Class(cls.to_owned()));
    }
    if let Some((tag, cls)) = sel.split_once('.') {
        if !tag.is_empty() && !cls.is_empty() && !cls.contains('.') {
            return Some(Selector::TagClass(tag.to_owned(), cls.to_owned()));
        }
        return None;
    }
    Some(Selector::Tag(sel.to_owned()))
}

fn transform_path(segs: &mut [PathSeg], xform: Transform) {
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
fn path_endpoint_tangent(segs: &[PathSeg], at_start: bool) -> Option<(f64, f64, f64)> {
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
