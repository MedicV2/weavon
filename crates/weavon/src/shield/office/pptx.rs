use weavon_archive::xml::XmlElement;

use crate::shield::color::{Rgb, Shade, parse_css, parse_hex};
use crate::shield::markup::Words;
use crate::shield::rules;
use crate::shield::{Sink, Site};

use super::package::{
    Package, PartKind, alternative_text, branches, check_part, children, has_text, paragraph_text,
    parts, related, report, target_of, union,
};
use super::style::{Look, TINY_POINTS};

#[derive(Debug, Clone, Copy, Default)]
enum Fill {
    #[default]
    Clear,
    Solid(Rgb),
    Opaque,
}

/// A rectangle on the slide, in English Metric Units.
#[derive(Debug, Clone, Copy)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Rect {
    fn contains(self, other: Rect) -> bool {
        self.x <= other.x
            && self.y <= other.y
            && self.x + self.width >= other.x + other.width
            && self.y + self.height >= other.y + other.height
    }
}

#[derive(Debug, Clone, Copy)]
struct Transform {
    scale_x: f64,
    scale_y: f64,
    dx: f64,
    dy: f64,
}

impl Transform {
    const IDENTITY: Transform = Transform {
        scale_x: 1.0,
        scale_y: 1.0,
        dx: 0.0,
        dy: 0.0,
    };

    fn apply(self, rect: Rect) -> Rect {
        Rect {
            x: rect.x * self.scale_x + self.dx,
            y: rect.y * self.scale_y + self.dy,
            width: rect.width * self.scale_x,
            height: rect.height * self.scale_y,
        }
    }

    fn group(self, xfrm: &XmlElement) -> Transform {
        let point = |name: &str, x: &str, y: &str| pair(xfrm.child_local(name), x, y);
        let (Some(off), Some(ext), Some(child_off), Some(child_ext)) = (
            point("off", "x", "y"),
            point("ext", "cx", "cy"),
            point("chOff", "x", "y"),
            point("chExt", "cx", "cy"),
        ) else {
            return self;
        };
        let scale = |outer: f64, inner: f64| if inner > 0.0 { outer / inner } else { 1.0 };
        let scale_x = scale(ext.0, child_ext.0);
        let scale_y = scale(ext.1, child_ext.1);
        Transform {
            scale_x: scale_x * self.scale_x,
            scale_y: scale_y * self.scale_y,
            dx: (off.0 - child_off.0 * scale_x) * self.scale_x + self.dx,
            dy: (off.1 - child_off.1 * scale_y) * self.scale_y + self.dy,
        }
    }
}

fn number(value: Option<&str>) -> f64 {
    value.and_then(|value| value.parse().ok()).unwrap_or(0.0)
}

fn pair(element: Option<&XmlElement>, x: &str, y: &str) -> Option<(f64, f64)> {
    let element = element?;
    Some((
        number(element.attr_unqualified(x)),
        number(element.attr_unqualified(y)),
    ))
}

#[derive(Default)]
struct Shape {
    rect: Option<Rect>,
    fill: Fill,
    visible: String,
    hidden: String,
}

impl Shape {
    fn covers(&self, rect: Rect) -> bool {
        let opaque = match self.fill {
            Fill::Solid(color) => color.alpha >= 0.9,
            Fill::Opaque => true,
            Fill::Clear => false,
        };
        opaque && self.rect.is_some_and(|cover| cover.contains(rect))
    }
}

fn color_of(holder: &XmlElement) -> Option<Rgb> {
    let element = holder.elements().next()?;
    let value = element.attr_unqualified("val");
    let mut color = weavon_ast::match_name! { element.name.local.as_str(),
        "srgbClr" => value.and_then(parse_hex)?,
        "schemeClr" => weavon_ast::match_name! { value?,
            "bg1" | "lt1" => Rgb::WHITE,
            "tx1" | "dk1" => Rgb::new(0.0, 0.0, 0.0),
            _ => return None,
        },
        "prstClr" => value.and_then(parse_css)?,
        "sysClr" => match element.attr_unqualified("lastClr").and_then(parse_hex) {
            Some(color) => color,
            None if value == Some("window") => Rgb::WHITE,
            None => Rgb::new(0.0, 0.0, 0.0),
        },
        _ => return None,
    };
    if let Some(alpha) = element
        .child_local("alpha")
        .and_then(|alpha| alpha.attr_unqualified("val"))
        .and_then(|value| value.parse::<f32>().ok())
    {
        color.alpha = alpha / 100_000.0;
    }
    Some(color)
}

fn fill_of(holder: &XmlElement) -> Option<Fill> {
    holder.elements().find_map(|element| {
        weavon_ast::match_name! { element.name.local.as_str(),
            "noFill" => Some(Fill::Clear),
            "solidFill" => Some(color_of(element).map_or(Fill::Opaque, Fill::Solid)),
            "gradFill" | "blipFill" | "pattFill" => Some(Fill::Opaque),
            _ => None,
        }
    })
}

fn background_of(root: &XmlElement) -> Option<Fill> {
    let background = root.child_local("cSld")?.child_local("bg")?;
    if let Some(properties) = background.child_local("bgPr") {
        return fill_of(properties);
    }
    let reference = background.child_local("bgRef")?;
    Some(color_of(reference).map_or(Fill::Opaque, Fill::Solid))
}

/// The count of rectangle tests that one presentation may run to find the
/// shapes that cover text.
const RECT_CHECKS: usize = 1 << 22;

struct Budget {
    checks: usize,
    spent: bool,
}

struct Slide<'s, 'o> {
    sink: &'s mut Sink<'o>,
    budget: &'s mut Budget,
    background: Fill,
    size: Option<(f64, f64)>,
    shapes: Vec<Shape>,
    site: Site,
    fallback: usize,
}

const HIDDEN_PARTS: [PartKind; 4] = [
    PartKind {
        relationship: "notesSlide",
        prefix: "ppt/notesSlides/",
        rule: Some(rules::OFFICE_COMMENT),
    },
    PartKind {
        relationship: "comments",
        prefix: "ppt/comments/",
        rule: Some(rules::OFFICE_COMMENT),
    },
    PartKind {
        relationship: "slideLayout",
        prefix: "ppt/slideLayouts/",
        rule: Some(rules::OFFICE_HIDDEN),
    },
    PartKind {
        relationship: "slideMaster",
        prefix: "ppt/slideMasters/",
        rule: Some(rules::OFFICE_HIDDEN),
    },
];

pub(super) fn scan(sink: &mut Sink<'_>, package: &mut Package<'_>, main: &str, root: &XmlElement) {
    let size = pair(root.child_local("sldSz"), "cx", "cy");
    let relationships = package.relationships(sink, main);
    let mut sources = vec![main.to_owned()];
    for slide in children(root, "sldIdLst", "sldId") {
        if let Some(target) = target_of(&relationships, slide) {
            sources.push(target);
        }
    }
    union(&mut sources, package.names("ppt/slides/slide", ".xml"));
    let hidden_parts = parts(sink, package, &sources, &HIDDEN_PARTS);
    let slides = sources.get(1..).unwrap_or(&[]);
    let mut budget = Budget {
        checks: RECT_CHECKS,
        spent: false,
    };
    for (index, name) in slides.iter().enumerate() {
        let Some(root) = package.xml(sink, name) else {
            continue;
        };
        let background = slide_background(sink, package, name, &root);
        let site =
            Site::part(name.as_str()).with_locator(Some(weavon_ast::join_text!("p", index + 1)));
        if root
            .attr_unqualified("show")
            .is_some_and(|show| matches!(show, "0" | "false"))
        {
            report(
                sink,
                Some(rules::OFFICE_HIDDEN_PART),
                &site,
                &paragraph_text(&root),
            );
            continue;
        }
        let mut slide = Slide {
            sink: &mut *sink,
            budget: &mut budget,
            background,
            size,
            shapes: Vec::new(),
            site,
            fallback: 0,
        };
        if let Some(tree) = root
            .child_local("cSld")
            .and_then(|data| data.child_local("spTree"))
        {
            slide.tree(tree, Transform::IDENTITY);
        }
        slide.finish();
    }
    for (name, rule) in hidden_parts {
        check_part(sink, package, &name, rule);
    }
}

fn slide_background(
    sink: &mut Sink<'_>,
    package: &mut Package<'_>,
    name: &str,
    root: &XmlElement,
) -> Fill {
    if let Some(fill) = background_of(root) {
        return fill;
    }
    let mut part = name.to_owned();
    for kind in ["slideLayout", "slideMaster"] {
        let Some(next) = related(sink, package, &part, &[kind]).into_iter().next() else {
            break;
        };
        if let Some(fill) = package.xml(sink, &next).as_ref().and_then(background_of) {
            return fill;
        }
        part = next;
    }
    Fill::Solid(Rgb::WHITE)
}

fn non_visual_properties(element: &XmlElement) -> Option<&XmlElement> {
    element
        .elements()
        .find(|child| child.name.local.starts_with("nv"))?
        .child_local("cNvPr")
}

fn hidden_shape(properties: Option<&XmlElement>) -> bool {
    properties
        .and_then(|properties| properties.attr_unqualified("hidden"))
        .is_some_and(|hidden| matches!(hidden, "1" | "true"))
}

impl Slide<'_, '_> {
    fn tree(&mut self, tree: &XmlElement, transform: Transform) {
        for element in tree.elements() {
            weavon_ast::match_name! { element.name.local.as_str(),
                "grpSp" => {
                    let inner = element
                        .child_local("grpSpPr")
                        .and_then(|properties| properties.child_local("xfrm"))
                        .map_or(transform, |xfrm| transform.group(xfrm));
                    self.tree(element, inner);
                },
                "sp" | "pic" | "graphicFrame" | "cxnSp" => self.shape(element, transform),
                "AlternateContent" => {
                    for (branch, hidden) in branches(element) {
                        self.fallback += hidden;
                        self.tree(branch, transform);
                        self.fallback -= hidden;
                    }
                },
                _ => {}
            }
        }
    }

    fn shape(&mut self, element: &XmlElement, transform: Transform) {
        let properties = element.child_local("spPr");
        let xfrm = properties
            .and_then(|properties| properties.child_local("xfrm"))
            .or_else(|| element.child_local("xfrm"));
        let rect = xfrm.and_then(|xfrm| {
            let (x, y) = pair(xfrm.child_local("off"), "x", "y")?;
            let (width, height) = pair(xfrm.child_local("ext"), "cx", "cy")?;
            Some(transform.apply(Rect {
                x,
                y,
                width,
                height,
            }))
        });
        let themed = element
            .child_local("style")
            .and_then(|style| style.child_local("fillRef"))
            .and_then(|reference| reference.attr_unqualified("idx"))
            .is_some_and(|index| index != "0");
        let fill = if element.name.local == "pic" {
            Fill::Opaque
        } else {
            properties
                .and_then(fill_of)
                .or(themed.then_some(Fill::Opaque))
                .unwrap_or(Fill::Clear)
        };
        let non_visual = non_visual_properties(element);
        if let Some(properties) = non_visual {
            alternative_text(self.sink, &self.site, properties);
        }
        let background = match (fill, rect) {
            (Fill::Clear, Some(rect)) => {
                let shapes = std::mem::take(&mut self.shapes);
                let under = self.cover(rect, &shapes);
                self.shapes = shapes;
                under.unwrap_or(self.background)
            }
            (Fill::Clear, None) => self.background,
            (fill, _) => fill,
        };
        let mut shape = Shape {
            rect,
            fill,
            ..Shape::default()
        };
        bodies(element, background, &mut shape);
        if hidden_shape(non_visual) || self.fallback > 0 {
            let visible = std::mem::take(&mut shape.visible);
            shape.hidden.push_str(&visible);
        }
        self.shapes.push(shape);
    }

    fn cover(&mut self, rect: Rect, shapes: &[Shape]) -> Option<Fill> {
        let mut checked = 0;
        let mut found = None;
        for shape in shapes.iter().rev() {
            if checked == self.budget.checks {
                break;
            }
            checked += 1;
            if shape.covers(rect) {
                found = Some(shape.fill);
                break;
            }
        }
        self.budget.checks -= checked;
        if found.is_none() && checked < shapes.len() && !self.budget.spent {
            self.budget.spent = true;
            self.sink.incomplete(
                &self.site,
                "The presentation has more shapes than the scan compares, so the scan did not check which shapes cover the rest of the text.".to_owned(),
            );
        }
        found
    }

    fn finish(&mut self) {
        let shapes = std::mem::take(&mut self.shapes);
        for (index, shape) in shapes.iter().enumerate() {
            report(
                self.sink,
                Some(rules::OFFICE_HIDDEN),
                &self.site,
                &shape.hidden,
            );
            if !has_text(&shape.visible) {
                continue;
            }
            let covered = shape.rect.is_some_and(|rect| {
                self.cover(rect, shapes.get(index + 1..).unwrap_or(&[]))
                    .is_some()
            });
            let outside = match (shape.rect, self.size) {
                (Some(rect), Some((width, height))) => {
                    rect.x >= width
                        || rect.y >= height
                        || rect.x + rect.width <= 0.0
                        || rect.y + rect.height <= 0.0
                }
                _ => false,
            };
            let rule = if covered {
                Some(rules::OFFICE_OCCLUDED)
            } else if outside {
                Some(rules::OFFICE_HIDDEN)
            } else {
                None
            };
            report(self.sink, rule, &self.site, &shape.visible);
        }
    }
}

/// Returns the shown text and the hidden text of a shape outside a slide, as
/// in a spreadsheet drawing, on a white page.
pub(super) fn shape_text(element: &XmlElement) -> (String, String) {
    let background = element
        .child_local("spPr")
        .and_then(fill_of)
        .filter(|fill| !matches!(fill, Fill::Clear))
        .unwrap_or(Fill::Solid(Rgb::WHITE));
    let mut shape = Shape::default();
    bodies(element, background, &mut shape);
    if hidden_shape(non_visual_properties(element)) {
        let visible = std::mem::take(&mut shape.visible);
        shape.hidden.push_str(&visible);
    }
    (shape.visible, shape.hidden)
}

fn bodies(element: &XmlElement, background: Fill, shape: &mut Shape) {
    for child in element.elements() {
        weavon_ast::match_name! { child.name.local.as_str(),
            "txBody" => body(child, background, shape),
            "tc" => {
                let fill = child
                    .child_local("tcPr")
                    .and_then(fill_of)
                    .filter(|fill| !matches!(fill, Fill::Clear))
                    .unwrap_or(background);
                bodies(child, fill, shape);
            },
            _ => bodies(child, background, shape),
        }
    }
}

fn run_look(properties: Option<&XmlElement>) -> Look {
    let Some(properties) = properties else {
        return Look::default();
    };
    Look {
        tiny: properties
            .attr_unqualified("sz")
            .and_then(|size| size.parse::<u32>().ok())
            .map(|hundredths| hundredths as f32 / 100.0 <= TINY_POINTS),
        color: fill_of(properties).map(|fill| match fill {
            Fill::Clear => Shade::Known(Rgb::TRANSPARENT),
            Fill::Solid(color) => Shade::Known(color),
            Fill::Opaque => Shade::Unknown,
        }),
        ..Look::default()
    }
}

const LEVELS: Words =
    Words("lvl1pPr lvl2pPr lvl3pPr lvl4pPr lvl5pPr lvl6pPr lvl7pPr lvl8pPr lvl9pPr");

fn list_look(body: &XmlElement, paragraph: &XmlElement) -> Look {
    let properties = paragraph.child_local("pPr");
    let level = properties
        .and_then(|properties| properties.attr_unqualified("lvl"))
        .and_then(|level| level.parse::<u8>().ok())
        .unwrap_or(0);
    let defaults = |properties: Option<&XmlElement>| {
        run_look(properties.and_then(|properties| properties.child_local("defRPr")))
    };
    let list = body.child_local("lstStyle");
    let level = LEVELS.0.split(' ').nth(usize::from(level));
    defaults(properties)
        .over(defaults(list.and_then(|list| list.child_local(level?))))
        .over(defaults(list.and_then(|list| list.child_local("defPPr"))))
}

fn body(body: &XmlElement, background: Fill, shape: &mut Shape) {
    let page = match background {
        Fill::Solid(color) => Some(color),
        Fill::Clear | Fill::Opaque => None,
    };
    for paragraph in body.children_local("p") {
        let base = list_look(body, paragraph);
        for run in paragraph.elements() {
            let text = weavon_ast::match_name! { run.name.local.as_str(),
                "r" | "fld" => run
                    .child_local("t")
                    .map(|text| text.text().to_string())
                    .unwrap_or_default(),
                "br" => "\n".to_owned(),
                _ => continue,
            };
            let target = if run_look(run.child_local("rPr")).over(base).hides(page) {
                &mut shape.hidden
            } else {
                &mut shape.visible
            };
            target.push_str(&text);
        }
        shape.visible.push('\n');
        shape.hidden.push('\n');
    }
}
