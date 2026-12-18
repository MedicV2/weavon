use weavon_archive::xml::XmlElement;

use crate::shield::color::{Rgb, parse_css, parse_hex};
use crate::shield::rules;
use crate::shield::{Sink, Site};

use super::package::{Package, paragraph_text, relationship_id, union};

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
        let point = |name: &str, x: &str, y: &str| {
            xfrm.child_local(name).map(|element| {
                (
                    number(element.attr_unqualified(x)),
                    number(element.attr_unqualified(y)),
                )
            })
        };
        let (Some(off), Some(ext), Some(child_off), Some(child_ext)) = (
            point("off", "x", "y"),
            point("ext", "cx", "cy"),
            point("chOff", "x", "y"),
            point("chExt", "cx", "cy"),
        ) else {
            return self;
        };
        let scale_x = if child_ext.0 > 0.0 {
            ext.0 / child_ext.0
        } else {
            1.0
        };
        let scale_y = if child_ext.1 > 0.0 {
            ext.1 / child_ext.1
        } else {
            1.0
        };
        let local = Transform {
            scale_x,
            scale_y,
            dx: off.0 - child_off.0 * scale_x,
            dy: off.1 - child_off.1 * scale_y,
        };
        Transform {
            scale_x: local.scale_x * self.scale_x,
            scale_y: local.scale_y * self.scale_y,
            dx: local.dx * self.scale_x + self.dx,
            dy: local.dy * self.scale_y + self.dy,
        }
    }
}

fn number(value: Option<&str>) -> f64 {
    value.and_then(|value| value.parse().ok()).unwrap_or(0.0)
}

#[derive(Default)]
struct Shape {
    rect: Option<Rect>,
    fill: Fill,
    visible: String,
    hidden: String,
}

impl Shape {
    fn covers(&self) -> bool {
        match self.fill {
            Fill::Solid(color) => color.alpha >= 0.9,
            Fill::Opaque => true,
            Fill::Clear => false,
        }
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
        "prstClr" => value.and_then(|name| parse_css(&name.to_ascii_lowercase()))?,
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

/// The part types of the hidden parts that the slides and the presentation
/// relate, with the rule of each.
const HIDDEN_PARTS: [(&str, rules::Rule); 4] = [
    ("notesSlide", rules::OFFICE_COMMENT),
    ("comments", rules::OFFICE_COMMENT),
    ("slideLayout", rules::OFFICE_HIDDEN),
    ("slideMaster", rules::OFFICE_HIDDEN),
];

const HIDDEN_PREFIXES: [(&str, rules::Rule); 4] = [
    ("ppt/notesSlides/", rules::OFFICE_COMMENT),
    ("ppt/comments/", rules::OFFICE_COMMENT),
    ("ppt/slideLayouts/", rules::OFFICE_HIDDEN),
    ("ppt/slideMasters/", rules::OFFICE_HIDDEN),
];

pub(super) fn scan(sink: &mut Sink<'_>, package: &mut Package<'_>, main: &str, root: &XmlElement) {
    let size = root.child_local("sldSz").map(|size| {
        (
            number(size.attr_unqualified("cx")),
            number(size.attr_unqualified("cy")),
        )
    });
    let relationships = package.relationships(sink, main);
    let mut slides: Vec<String> = root
        .child_local("sldIdLst")
        .map(|list| {
            list.children_local("sldId")
                .filter_map(relationship_id)
                .filter_map(|id| {
                    relationships
                        .iter()
                        .find(|relationship| relationship.id == id)
                })
                .map(|relationship| relationship.target.clone())
                .collect()
        })
        .unwrap_or_default();
    union(&mut slides, package.names("ppt/slides/slide", ".xml"));
    let mut hidden_parts: Vec<(String, rules::Rule)> = Vec::new();
    let mut budget = Budget {
        checks: RECT_CHECKS,
        spent: false,
    };
    for part in std::iter::once(main).chain(slides.iter().map(String::as_str)) {
        for relationship in package.relationships(sink, part) {
            if let Some(&(_, rule)) = HIDDEN_PARTS.iter().find(|(kind, _)| relationship.is(kind)) {
                add_hidden_part(&mut hidden_parts, relationship.target, rule);
            }
        }
    }
    for (prefix, rule) in HIDDEN_PREFIXES {
        for name in package.names(prefix, ".xml") {
            if !name.to_ascii_lowercase().contains("/_rels/") {
                add_hidden_part(&mut hidden_parts, name, rule);
            }
        }
    }
    for (index, name) in slides.iter().enumerate() {
        if !package.has(name) {
            continue;
        }
        let Some(root) = package.xml(sink, name) else {
            continue;
        };
        let background = slide_background(sink, package, name, &root);
        let site =
            Site::part(name.as_str()).with_locator(Some(weavon_ast::join_text!("p", index + 1)));
        let hidden_slide = root
            .attr_unqualified("show")
            .is_some_and(|show| matches!(show, "0" | "false"));
        if hidden_slide {
            let text = paragraph_text(&root);
            if text.chars().any(char::is_alphanumeric) {
                sink.hidden(rules::OFFICE_HIDDEN_PART, &site, &text);
            }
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
        if !package.has(&name) {
            continue;
        }
        if let Some(root) = package.xml(sink, &name) {
            let text = paragraph_text(&root);
            if text.chars().any(char::is_alphanumeric) {
                sink.hidden(rule, &Site::part(name.as_str()), &text);
            }
        }
    }
}

fn add_hidden_part(parts: &mut Vec<(String, rules::Rule)>, name: String, rule: rules::Rule) {
    if !parts
        .iter()
        .any(|(part, _)| part.eq_ignore_ascii_case(&name))
    {
        parts.push((name, rule));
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
    for kind in ["/slideLayout", "/slideMaster"] {
        let Some(next) = package
            .relationships(sink, &part)
            .into_iter()
            .find(|relationship| relationship.kind.ends_with(kind))
            .map(|relationship| relationship.target)
        else {
            break;
        };
        if !package.has(&next) {
            break;
        }
        if let Some(fill) = package.xml(sink, &next).as_ref().and_then(background_of) {
            return fill;
        }
        part = next;
    }
    Fill::Solid(Rgb::WHITE)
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
                    let shown = element
                        .child_local("Choice")
                        .or_else(|| element.child_local("Fallback"));
                    for branch in element.elements() {
                        if shown.is_some_and(|shown| std::ptr::eq(shown, branch)) {
                            self.tree(branch, transform);
                        } else {
                            self.fallback += 1;
                            self.tree(branch, transform);
                            self.fallback -= 1;
                        }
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
            let off = xfrm.child_local("off")?;
            let ext = xfrm.child_local("ext")?;
            Some(transform.apply(Rect {
                x: number(off.attr_unqualified("x")),
                y: number(off.attr_unqualified("y")),
                width: number(ext.attr_unqualified("cx")),
                height: number(ext.attr_unqualified("cy")),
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
        let names = element
            .elements()
            .find(|child| child.name.local.starts_with("nv"))
            .and_then(|names| names.child_local("cNvPr"));
        let hidden_shape = names
            .and_then(|names| names.attr_unqualified("hidden"))
            .is_some_and(|hidden| matches!(hidden, "1" | "true"));
        for attribute in ["descr", "title"] {
            if let Some(text) = names.and_then(|names| names.attr_unqualified(attribute)) {
                self.sink.hidden(rules::OFFICE_ATTR, &self.site, text);
            }
        }
        let background = match fill {
            Fill::Clear => self.under(rect),
            fill => fill,
        };
        let mut shape = Shape {
            rect,
            fill,
            ..Shape::default()
        };
        bodies(element, background, &mut shape);
        if hidden_shape || self.fallback > 0 {
            let visible = std::mem::take(&mut shape.visible);
            shape.hidden.push_str(&visible);
        }
        self.shapes.push(shape);
    }

    fn under(&mut self, rect: Option<Rect>) -> Fill {
        let Some(rect) = rect else {
            return self.background;
        };
        let mut checked = 0;
        let found = self
            .shapes
            .iter()
            .rev()
            .take(self.budget.checks)
            .find(|shape| {
                checked += 1;
                shape.covers() && shape.rect.is_some_and(|cover| cover.contains(rect))
            })
            .map(|shape| shape.fill);
        self.spend(checked, found.is_none() && checked < self.shapes.len());
        found.unwrap_or(self.background)
    }

    fn covered(&mut self, rect: Rect, later: &[Shape]) -> bool {
        let mut checked = 0;
        let covered = later.iter().take(self.budget.checks).any(|shape| {
            checked += 1;
            shape.covers() && shape.rect.is_some_and(|cover| cover.contains(rect))
        });
        self.spend(checked, !covered && checked < later.len());
        covered
    }

    fn spend(&mut self, checked: usize, stopped: bool) {
        self.budget.checks = self.budget.checks.saturating_sub(checked);
        if stopped && !self.budget.spent {
            self.budget.spent = true;
            self.sink.incomplete(
                &self.site,
                "The presentation has more shapes than the scan compares, so the scan did not check which shapes cover the rest of the text.".to_owned(),
            );
        }
    }

    fn finish(&mut self) {
        let shapes = std::mem::take(&mut self.shapes);
        for (index, shape) in shapes.iter().enumerate() {
            if shape.hidden.chars().any(char::is_alphanumeric) {
                self.sink
                    .hidden(rules::OFFICE_HIDDEN, &self.site, &shape.hidden);
            }
            if !shape.visible.chars().any(char::is_alphanumeric) {
                continue;
            }
            let covered = shape
                .rect
                .is_some_and(|rect| self.covered(rect, shapes.get(index + 1..).unwrap_or(&[])));
            let outside = match (shape.rect, self.size) {
                (Some(rect), Some((width, height))) => {
                    rect.x >= width
                        || rect.y >= height
                        || rect.x + rect.width <= 0.0
                        || rect.y + rect.height <= 0.0
                }
                _ => false,
            };
            if covered {
                self.sink
                    .hidden(rules::OFFICE_OCCLUDED, &self.site, &shape.visible);
            } else if outside {
                self.sink
                    .hidden(rules::OFFICE_HIDDEN, &self.site, &shape.visible);
            } else {
                self.sink.visible(&self.site, &shape.visible);
            }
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
    let hidden_shape = element
        .elements()
        .find(|child| child.name.local.starts_with("nv"))
        .and_then(|names| names.child_local("cNvPr"))
        .and_then(|names| names.attr_unqualified("hidden"))
        .is_some_and(|hidden| matches!(hidden, "1" | "true"));
    if hidden_shape {
        let visible = std::mem::take(&mut shape.visible);
        shape.hidden.push_str(&visible);
    }
    (shape.visible, shape.hidden)
}

fn bodies(element: &XmlElement, background: Fill, shape: &mut Shape) {
    for child in element.elements() {
        match child.name.local.as_str() {
            "txBody" => body(child, background, shape),
            "tc" => {
                let fill = child
                    .child_local("tcPr")
                    .and_then(fill_of)
                    .filter(|fill| !matches!(fill, Fill::Clear))
                    .unwrap_or(background);
                bodies(child, fill, shape);
            }
            _ => bodies(child, background, shape),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Ink {
    None,
    Color(Rgb),
    Unknown,
}

/// The run properties that can hide text, from `a:rPr` or `a:defRPr`.
#[derive(Debug, Clone, Copy, Default)]
struct Look {
    /// The font size in hundredths of a point.
    size: Option<u32>,
    ink: Option<Ink>,
}

impl Look {
    fn read(properties: Option<&XmlElement>) -> Look {
        let Some(properties) = properties else {
            return Look::default();
        };
        Look {
            size: properties
                .attr_unqualified("sz")
                .and_then(|size| size.parse().ok()),
            ink: properties.elements().find_map(|element| {
                weavon_ast::match_name! { element.name.local.as_str(),
                    "noFill" => Some(Ink::None),
                    "solidFill" => Some(color_of(element).map_or(Ink::Unknown, Ink::Color)),
                    "gradFill" | "pattFill" | "blipFill" => Some(Ink::Unknown),
                    _ => None,
                }
            }),
        }
    }

    fn over(self, base: Look) -> Look {
        Look {
            size: self.size.or(base.size),
            ink: self.ink.or(base.ink),
        }
    }

    fn hides(self, background: Fill) -> bool {
        let blends = match (self.ink, background) {
            (Some(Ink::None), _) => true,
            (Some(Ink::Color(color)), Fill::Solid(background)) => color.hides_on(background),
            (Some(Ink::Color(color)), _) => color.alpha < 0.1,
            _ => false,
        };
        blends || self.size.is_some_and(|size| size <= 150)
    }
}

fn list_look(body: &XmlElement, paragraph: &XmlElement) -> Look {
    let level = paragraph
        .child_local("pPr")
        .and_then(|properties| properties.attr_unqualified("lvl"))
        .and_then(|level| level.parse::<u8>().ok())
        .unwrap_or(0);
    let name = weavon_ast::join_text!("lvl", u16::from(level) + 1, "pPr");
    let defaults = |properties: Option<&XmlElement>| {
        Look::read(properties.and_then(|properties| properties.child_local("defRPr")))
    };
    let own = defaults(paragraph.child_local("pPr"));
    let list = body.child_local("lstStyle");
    own.over(defaults(list.and_then(|list| list.child_local(&name))))
        .over(defaults(list.and_then(|list| list.child_local("defPPr"))))
}

fn body(body: &XmlElement, background: Fill, shape: &mut Shape) {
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
            let look = Look::read(run.child_local("rPr")).over(base);
            let target = if look.hides(background) {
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
