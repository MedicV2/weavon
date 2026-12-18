use std::collections::{HashMap, HashSet};

use weavon_ast::SortCold as _;

use crate::shield::color::{Rgb, Shade, parse_css, without_important};
use crate::shield::{Sink, Site};

use super::html::{Cascade, Painted, Tag, find_ci};
use super::{Words, decode_entities};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Property {
    Display,
    Visibility,
    Opacity,
    FontSize,
    Width,
    Height,
    MaxWidth,
    MaxHeight,
    Overflow,
    Position,
    Left,
    Top,
    Right,
    MarginLeft,
    TextIndent,
    Transform,
    Scale,
    ClipPath,
    Clip,
    Color,
    BackgroundColor,
    BackgroundImage,
    Background,
}

const PROPERTY_NAMES: Words = Words(
    "display visibility opacity font-size width height max-width max-height overflow position left top right margin-left text-indent transform scale clip-path clip color background-color background-image background",
);

impl Property {
    const ALL: [Property; 23] = {
        use Property::*;
        [
            Display,
            Visibility,
            Opacity,
            FontSize,
            Width,
            Height,
            MaxWidth,
            MaxHeight,
            Overflow,
            Position,
            Left,
            Top,
            Right,
            MarginLeft,
            TextIndent,
            Transform,
            Scale,
            ClipPath,
            Clip,
            Color,
            BackgroundColor,
            BackgroundImage,
            Background,
        ]
    };

    fn named(name: &str) -> Option<Property> {
        let position = PROPERTY_NAMES
            .0
            .split(' ')
            .position(|known| known.eq_ignore_ascii_case(name))?;
        Property::ALL.get(position).copied()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Paint {
    background: Shade,
    color: Rgb,
}

impl Paint {
    const ROOT: Paint = Paint {
        background: Shade::Known(Rgb::WHITE),
        color: Rgb::new(0.0, 0.0, 0.0),
    };
}

#[derive(Debug, Default)]
pub(crate) struct Style {
    declarations: Vec<(Property, String)>,
}

impl Style {
    fn parse(body: &str) -> Style {
        let mut style = Style::default();
        style.add(body);
        style
    }

    pub(crate) fn add(&mut self, body: &str) {
        for declaration in strip_comments(body).split(';') {
            if let Some((property, value)) = declaration.split_once(':')
                && let Some(known) = Property::named(property.trim())
            {
                let value = value.to_ascii_lowercase();
                self.set(known, without_important(&value).to_owned());
            }
        }
    }

    fn set(&mut self, property: Property, value: String) {
        match self
            .declarations
            .iter_mut()
            .find(|(known, _)| *known == property)
        {
            Some((_, old)) => *old = value,
            None => self.declarations.push((property, value)),
        }
    }

    fn merge(&mut self, other: &Style) {
        for (property, value) in &other.declarations {
            self.set(*property, value.clone());
        }
    }

    fn get(&self, property: Property) -> Option<&str> {
        self.declarations
            .iter()
            .find(|(known, _)| *known == property)
            .map(|(_, value)| value.as_str())
    }

    pub(crate) fn hides(&self) -> bool {
        use Property::*;
        let value = |property| self.get(property).unwrap_or("");
        let length = |property| pixels(value(property)).unwrap_or(f32::NAN);
        let tiny = |property| length(property) <= 1.0;
        let far = |property| length(property) <= -1000.0;
        let clip = value(Clip)
            .replace("px", "")
            .replace(|c: char| c.is_whitespace() || c == ',', "");
        value(Display).starts_with("none")
            || matches!(value(Visibility), "hidden" | "collapse")
            || fraction(value(Opacity)).unwrap_or(f32::NAN) <= 0.05
            || is_tiny_size(value(FontSize))
            || (tiny(Width) && tiny(Height))
            || (matches!(value(Overflow), "hidden" | "clip")
                && (tiny(Height) || tiny(Width) || tiny(MaxHeight) || tiny(MaxWidth)))
            || (matches!(value(Position), "absolute" | "fixed")
                && (far(Left) || far(Top) || far(Right) || far(MarginLeft)))
            || length(TextIndent) <= -999.0
            || transform_hides(value(Transform))
            || function_hides("scale", value(Scale))
            || clip_path_hides(value(ClipPath))
            || clip.starts_with("rect(0000")
            || clip.starts_with("rect(1111")
    }

    pub(crate) fn paints(&self) -> bool {
        self.declarations.iter().any(|(property, _)| {
            matches!(
                property,
                Property::Color
                    | Property::BackgroundColor
                    | Property::BackgroundImage
                    | Property::Background
            )
        })
    }

    fn background(&self) -> Option<Shade> {
        if let Some(value) = self.get(Property::BackgroundColor)
            && let Some(color) = parse_css(value)
        {
            return (color.alpha > 0.0).then_some(Shade::Known(color));
        }
        let image = self
            .get(Property::BackgroundImage)
            .filter(|value| *value != "none");
        if image.is_some() {
            return Some(Shade::Unknown);
        }
        let shorthand = self.get(Property::Background)?;
        if shorthand.contains("url(") || shorthand.contains("gradient(") {
            return Some(Shade::Unknown);
        }
        shorthand
            .split_whitespace()
            .find_map(parse_css)
            .filter(|color| color.alpha > 0.0)
            .map(Shade::Known)
    }
}

fn number(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok()
}

/// Reads a number, or a percentage divided by one hundred, as a fraction.
fn fraction(value: &str) -> Option<f32> {
    let value = value.trim();
    match value.strip_suffix('%') {
        Some(percent) => number(percent).map(|percent| percent / 100.0),
        None => number(value),
    }
}

/// The units of a CSS length and their sizes in CSS pixels (CSS Values 4,
/// clause 6). The sizes take 16 pixels for `em` and a viewport that is 1000
/// pixels wide.
const UNITS: Words = Words("px rem em pt pc in cm mm q ch ex vw vh vmin vmax");
const UNIT_PIXELS: [f32; 15] = [
    1.0,
    16.0,
    16.0,
    96.0 / 72.0,
    16.0,
    96.0,
    96.0 / 2.54,
    96.0 / 25.4,
    96.0 / 101.6,
    8.0,
    8.0,
    10.0,
    10.0,
    10.0,
    10.0,
];

pub(crate) fn pixels(value: &str) -> Option<f32> {
    let value = value.trim();
    let mut longest: Option<(&str, f32)> = None;
    for (unit, size) in UNITS.0.split(' ').zip(UNIT_PIXELS) {
        if value.ends_with(unit) && longest.is_none_or(|(known, _)| unit.len() > known.len()) {
            longest = Some((unit, size));
        }
    }
    longest
        .and_then(|(unit, size)| Some(number(value.strip_suffix(unit)?)? * size))
        .or_else(|| number(value).filter(|&n| n == 0.0))
}

fn is_tiny_size(value: &str) -> bool {
    let value = value.trim();
    match value.strip_suffix('%') {
        Some(percent) => number(percent).is_some_and(|percent| percent <= 10.0),
        None => pixels(value).is_some_and(|px| px <= 2.4),
    }
}

fn tiny_factor(factor: Option<f32>) -> bool {
    factor.is_some_and(|factor| factor.abs() <= 0.05)
}

/// Tells if a basic shape of `clip-path` has no area (CSS Shapes 1,
/// clause 3.1). An `inset()` hides when its top and bottom, or its left and
/// right, meet or overlap.
fn clip_path_hides(value: &str) -> bool {
    let Some((name, rest)) = value.split_once('(') else {
        return false;
    };
    let mut tokens = Vec::new();
    for token in arguments(rest.split(')').next().unwrap_or("")) {
        match token {
            "nonzero" | "evenodd" => {}
            "at" | "round" => break,
            token => tokens.push(token),
        }
    }
    let size = |index: usize| {
        let token = tokens.get(index)?;
        pixels(token).or_else(|| fraction(token))
    };
    let side = |index: usize| {
        tokens
            .get(index)
            .or_else(|| tokens.get(index & 1))
            .or_else(|| tokens.first())
            .and_then(|token| token.strip_suffix('%'))
            .and_then(number)
            .unwrap_or(0.0)
    };
    match arguments(name).last().unwrap_or("") {
        "circle" | "ellipse" => (0..tokens.len()).any(|index| size(index) == Some(0.0)),
        "inset" => side(0) + side(2) >= 100.0 || side(1) + side(3) >= 100.0,
        "polygon" => {
            let corners = tokens.len() / 2;
            let mut twice_area = 0.0;
            for index in 0..corners {
                let next = (index + 1) % corners;
                let (Some(ax), Some(ay), Some(bx), Some(by)) = (
                    size(index * 2),
                    size(index * 2 + 1),
                    size(next * 2),
                    size(next * 2 + 1),
                ) else {
                    return false;
                };
                twice_area += ax * by - bx * ay;
            }
            twice_area.abs() < 1e-6
        }
        _ => false,
    }
}

fn arguments(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|argument| !argument.is_empty())
}

/// Reads each function of a `transform` value and returns `true` when one
/// scales the text to almost nothing or moves it far off the page.
fn transform_hides(value: &str) -> bool {
    value.contains("-9999")
        || value.split(')').any(|function| {
            function.split_once('(').is_some_and(|(name, arguments)| {
                let start = name
                    .bytes()
                    .rposition(|byte| !byte.is_ascii_alphanumeric())
                    .map_or(0, |at| at + 1);
                function_hides(name.get(start..).unwrap_or(""), arguments)
            })
        })
}

fn function_hides(name: &str, arguments: &str) -> bool {
    let mut factors = [None; 4];
    let mut far = false;
    for (index, argument) in self::arguments(arguments).enumerate() {
        if let Some(factor) = factors.get_mut(index) {
            *factor = fraction(argument);
        }
        far |= pixels(argument).is_some_and(|px| px <= -1000.0);
    }
    let factor = |index: usize| factors.get(index).copied().flatten();
    weavon_ast::match_name! { name,
        "scale" | "scale3d" => tiny_factor(factor(0)) || tiny_factor(factor(1)),
        "scalex" | "scaley" => tiny_factor(factor(0)),
        "matrix" => {
            let length = |a: Option<f32>, b: Option<f32>| {
                Some((a? * a? + b? * b?).sqrt()).filter(|length| *length <= 0.05)
            };
            length(factor(0), factor(1)).is_some() || length(factor(2), factor(3)).is_some()
        },
        "translate" | "translatex" | "translatey" | "translate3d" => far,
        _ => false,
    }
}

#[derive(Debug)]
struct Test {
    operator: Option<char>,
    value: String,
}

impl Test {
    fn accepts(&self, value: &str) -> bool {
        let value = value.to_ascii_lowercase();
        let want = self.value.as_str();
        match self.operator {
            None => true,
            Some('~') => value.split_whitespace().any(|word| word == want),
            Some('^') => value.starts_with(want),
            Some('$') => value.ends_with(want),
            Some('*') => value.contains(want),
            Some('|') => {
                value == want
                    || value
                        .strip_prefix(want)
                        .is_some_and(|rest| rest.starts_with('-'))
            }
            Some(_) => value == want,
        }
    }
}

#[derive(Debug)]
enum Simple {
    Id(String),
    Class(String),
    Attribute(String, Test),
    Tag(String),
}

impl Simple {
    fn key(&self) -> (usize, &str) {
        match self {
            Simple::Id(name) => (BY_ID, name),
            Simple::Class(name) => (BY_CLASS, name),
            Simple::Attribute(name, _) => (BY_ATTRIBUTE, name),
            Simple::Tag(name) => (BY_TAG, name),
        }
    }

    fn matches(&self, element: &Element<'_>) -> bool {
        match self {
            Simple::Id(want) => Some(want.as_str()) == element.id,
            Simple::Class(want) => element.classes.contains(want.as_str()),
            Simple::Attribute(name, test) => element
                .attributes
                .iter()
                .any(|(known, value)| known == name && test.accepts(value)),
            Simple::Tag(want) => want == element.tag,
        }
    }
}

/// The parts of an element that a selector reads. Attribute names are in
/// lowercase and values have their character references decoded.
struct Element<'e> {
    tag: &'e str,
    id: Option<&'e str>,
    classes: &'e HashSet<&'e str>,
    attributes: &'e [(&'e str, String)],
}

impl Element<'_> {
    fn keys(&self) -> impl Iterator<Item = (usize, &str)> + '_ {
        self.id
            .map(|id| (BY_ID, id))
            .into_iter()
            .chain(self.classes.iter().map(|class| (BY_CLASS, *class)))
            .chain(
                self.attributes
                    .iter()
                    .map(|(name, _)| (BY_ATTRIBUTE, *name)),
            )
            .chain([(BY_TAG, self.tag)])
    }
}

#[derive(Debug)]
struct CssRule {
    last_compound: Vec<Simple>,
    style_index: usize,
}

const MAX_AT_RULE_DEPTH: usize = 16;

const CSS_BUDGET: usize = 1 << 22;

const BY_ID: usize = 0;
const BY_CLASS: usize = 1;
const BY_ATTRIBUTE: usize = 2;
const BY_TAG: usize = 3;

#[derive(Debug, Default)]
pub(crate) struct Sheet {
    rules: Vec<CssRule>,
    styles: Vec<Style>,
    index: [HashMap<String, Vec<usize>>; 4],
    any: Vec<usize>,
    incomplete: bool,
    budget: usize,
}

impl Cascade for Sheet {
    type Paint = Paint;

    fn page(sheets: Option<&Sheet>, sink: &mut Sink<'_>, text: &str, base: &Site) -> Sheet {
        let mut page = Sheet {
            budget: CSS_BUDGET,
            ..Sheet::default()
        };
        let mut from = 0;
        while let Some(open) = find_ci(text, from, "<", "style") {
            let body_start = text
                .get(open..)
                .and_then(|rest| rest.find('>'))
                .map_or(text.len(), |offset| open + offset + 1);
            let body_end = find_ci(text, body_start, "</", "style").unwrap_or(text.len());
            page.add(text.get(body_start..body_end).unwrap_or(""));
            from = body_end;
        }
        if page.incomplete || sheets.is_some_and(|sheets| sheets.incomplete) {
            sink.incomplete(
                base,
                "The style sheet nests its rules too deep, so the scan did not read the deepest rules."
                    .to_owned(),
            );
        }
        page
    }

    fn style_of(
        &mut self,
        sheets: Option<&Sheet>,
        sink: &mut Sink<'_>,
        base: &Site,
        tag: &Tag<'_>,
    ) -> Style {
        if self.budget == 0 {
            return Style::default();
        }
        let mut names = HashSet::new();
        let mut decoded = Vec::new();
        // A browser keeps the first of two attributes with one name (HTML,
        // clause 13.2.2, duplicate-attribute).
        for attribute in &tag.attributes {
            if names.insert(attribute.name.as_str()) {
                decoded.push((attribute.name.as_str(), decode_entities(attribute.value)));
            }
        }
        let value = |name: &str| {
            decoded
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| value.as_str())
        };
        let classes: HashSet<&str> = value("class")
            .map(|value| value.split_whitespace().collect())
            .unwrap_or_default();
        let element = Element {
            tag: &tag.name,
            id: value("id"),
            classes: &classes,
            attributes: &decoded,
        };
        let mut budget = self.budget;
        let style = match sheets {
            Some(sheets) => sheets.matching(&element, &mut budget),
            None => Some(Style::default()),
        };
        let style = style.and_then(|mut style| {
            style.merge(&self.matching(&element, &mut budget)?);
            Some(style)
        });
        match style {
            Some(style) => {
                self.budget = budget;
                style
            }
            None => {
                self.budget = 0;
                sink.incomplete(
                    base,
                    "The page has more style rules for its elements than the scan tests, so the scan did not test the rest.".to_owned(),
                );
                Style::default()
            }
        }
    }

    fn paint(_: &mut Sink<'_>, _: &Site, style: &Style, parent: Option<Paint>) -> Painted<Paint> {
        let parent = parent.unwrap_or(Paint::ROOT);
        let own_background = style.background();
        let own_color = style.get(Property::Color).and_then(parse_css);
        let background = match (own_background, parent.background) {
            (Some(Shade::Known(color)), Shade::Known(under)) => Shade::Known(color.over(under)),
            (Some(shade), _) => shade,
            (None, inherited) => inherited,
        };
        let color = own_color.unwrap_or(parent.color);
        let hides = (own_color.is_some() || own_background.is_some())
            && background
                .known()
                .is_some_and(|background| color.hides_on(background));
        Painted {
            paint: Paint { background, color },
            hidden_by_color: hides,
        }
    }
}

impl Sheet {
    pub(crate) fn add(&mut self, css: &str) {
        self.add_rules(&strip_comments(css), 0);
    }

    fn add_rules(&mut self, css: &str, depth: usize) {
        let mut rest = css;
        while let Some(open) = rest.find('{') {
            let prelude = rest.get(..open).unwrap_or("").trim();
            let Some(close) = matching_brace(rest, open) else {
                break;
            };
            let body = rest.get(open + 1..close).unwrap_or("");
            rest = rest.get(close + 1..).unwrap_or("");
            let prelude = prelude.rsplit([';', '}']).next().unwrap_or(prelude).trim();
            if let Some(at_rule) = prelude.strip_prefix('@') {
                if !groups_rules(at_rule) {
                    continue;
                }
                if depth < MAX_AT_RULE_DEPTH {
                    self.add_rules(body, depth + 1);
                } else {
                    self.incomplete = true;
                }
                continue;
            }
            let style = Style::parse(body);
            if style.declarations.is_empty() {
                continue;
            }
            let position = self.styles.len();
            self.styles.push(style);
            for selector in split_outside(prelude, |c| c == ',') {
                if let Some(last_compound) = compound(selector) {
                    self.push(CssRule {
                        last_compound,
                        style_index: position,
                    });
                }
            }
        }
    }

    fn push(&mut self, rule: CssRule) {
        let position = self.rules.len();
        let key = rule.last_compound.last().map(Simple::key);
        match key.and_then(|(kind, name)| Some((self.index.get_mut(kind)?, name))) {
            Some((index, name)) => index.entry(name.to_owned()).or_default().push(position),
            None => self.any.push(position),
        }
        self.rules.push(rule);
    }

    /// Returns the style that the rules give the element, in the order of
    /// the rules. Each rule that the scan tests takes one step of `budget`.
    /// When the budget is empty, or the element has more candidate rules
    /// than the budget, the scan stops and returns `None`.
    fn matching(&self, element: &Element<'_>, budget: &mut usize) -> Option<Style> {
        let mut candidates: Vec<usize> = self.any.clone();
        for (kind, name) in element.keys() {
            if let Some(bucket) = self.index.get(kind).and_then(|index| index.get(name)) {
                if candidates.len() + bucket.len() > *budget {
                    return None;
                }
                candidates.extend_from_slice(bucket);
            }
        }
        if !candidates.is_sorted() {
            candidates.sort_cold();
        }
        debug_assert!(
            candidates.is_sorted_by(|before, after| before < after),
            "an element meets each rule once"
        );
        let mut style = Style::default();
        for position in candidates {
            *budget = budget.checked_sub(1)?;
            if let Some(rule) = self.rules.get(position)
                && rule
                    .last_compound
                    .iter()
                    .all(|simple| simple.matches(element))
                && let Some(rule_style) = self.styles.get(rule.style_index)
            {
                style.merge(rule_style);
            }
        }
        Some(style)
    }
}

/// Returns `true` for an at-rule whose block holds style rules that apply
/// on a screen, for example `@media screen` or `@supports`.
fn groups_rules(at_rule: &str) -> bool {
    let lower = at_rule.to_ascii_lowercase();
    let name_end = lower
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(lower.len());
    let (name, condition) = lower.split_at(name_end);
    let condition = condition.trim();
    weavon_ast::match_name! { name,
        "media" => {
            let print = condition.starts_with("print") || condition.starts_with("only print");
            !print || condition.contains(',')
        },
        "supports" | "layer" | "container" | "scope" | "document" | "starting-style" => true,
        _ => false,
    }
}

fn matching_brace(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, byte) in text.bytes().enumerate().skip(open) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(rest.get(..start).unwrap_or(""));
        rest = match rest.get(start + 2..).and_then(|after| after.find("*/")) {
            Some(end) => rest.get(start + 2 + end + 2..).unwrap_or(""),
            None => "",
        };
    }
    out.push_str(rest);
    out
}

fn split_outside(text: &str, split: fn(char) -> bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, c) in text.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 && split(c) => {
                parts.push(text.get(start..index).unwrap_or(""));
                start = index + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(text.get(start..).unwrap_or(""));
    parts
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii()
}

fn compound(selector: &str) -> Option<Vec<Simple>> {
    let text = split_outside(selector.trim(), |c| {
        c.is_whitespace() || matches!(c, '>' | '+' | '~')
    })
    .pop()
    .unwrap_or("");
    if text.is_empty() {
        return None;
    }
    let mut simples = Vec::new();
    let name_end = text
        .find(|c: char| !(is_name_char(c) || c == '*'))
        .unwrap_or(text.len());
    let tag = text.get(..name_end).unwrap_or("");
    if !tag.is_empty() && tag != "*" {
        simples.push(Simple::Tag(tag.to_ascii_lowercase()));
    }
    let mut rest = text.get(name_end..).unwrap_or("");
    while let Some(kind) = rest.chars().next() {
        let after = rest.get(kind.len_utf8()..).unwrap_or("");
        match kind {
            '.' | '#' => {
                let end = after
                    .find(|c: char| !is_name_char(c))
                    .unwrap_or(after.len());
                let name = after.get(..end).unwrap_or("").to_owned();
                simples.push(if kind == '#' {
                    Simple::Id(name)
                } else {
                    Simple::Class(name)
                });
                rest = after.get(end..).unwrap_or("");
            }
            '[' => {
                let end = after.find(']').unwrap_or(after.len());
                let (name, test) = attribute_test(after.get(..end).unwrap_or(""));
                simples.push(Simple::Attribute(name, test));
                rest = after.get(end + 1..).unwrap_or("");
            }
            ':' => {
                let element = after.starts_with(':');
                let name_text = after.trim_start_matches(':');
                let end = name_text
                    .find(|c: char| !is_name_char(c))
                    .unwrap_or(name_text.len());
                let name = name_text.get(..end).unwrap_or("");
                let named = |names: &str| {
                    names
                        .split(' ')
                        .any(|known| known.eq_ignore_ascii_case(name))
                };
                if named("before after")
                    || (element && named("marker placeholder selection backdrop"))
                {
                    return None;
                }
                rest = skip_arguments(name_text.get(end..).unwrap_or(""));
            }
            _ => return None,
        }
    }
    Some(simples)
}

fn skip_arguments(text: &str) -> &str {
    if !text.starts_with('(') {
        return text;
    }
    let mut depth = 0usize;
    for (index, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return text.get(index + 1..).unwrap_or("");
                }
            }
            _ => {}
        }
    }
    ""
}

fn attribute_test(inner: &str) -> (String, Test) {
    let inner = inner.trim();
    let Some(equals) = inner.find('=') else {
        let test = Test {
            operator: None,
            value: String::new(),
        };
        return (inner.to_ascii_lowercase(), test);
    };
    let (left, right) = inner.split_at(equals);
    let operator = left
        .chars()
        .last()
        .filter(|c| matches!(c, '~' | '^' | '$' | '*' | '|'));
    let name = left
        .get(..left.len() - operator.map_or(0, char::len_utf8))
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let value = right.get(1..).unwrap_or("").trim();
    let value = value
        .strip_suffix(" i")
        .or_else(|| value.strip_suffix(" s"))
        .unwrap_or(value)
        .trim()
        .trim_matches(['"', '\''])
        .to_ascii_lowercase();
    let operator = Some(operator.unwrap_or('='));
    (name, Test { operator, value })
}

#[cfg(test)]
mod tests {
    use super::{PROPERTY_NAMES, Property, UNIT_PIXELS, UNITS, pixels};

    #[test]
    fn each_property_has_its_name() {
        let names: Vec<&str> = PROPERTY_NAMES.0.split(' ').collect();
        assert_eq!(names.len(), Property::ALL.len());
        for (name, property) in names.into_iter().zip(Property::ALL) {
            let pascal: String = name
                .split('-')
                .map(|part| part[..1].to_ascii_uppercase() + &part[1..])
                .collect();
            assert_eq!(format!("{property:?}"), pascal);
        }
    }

    #[test]
    fn each_unit_has_its_size_in_pixels() {
        assert_eq!(UNITS.0.split(' ').count(), UNIT_PIXELS.len());
        for (length, want) in [
            ("3px", 3.0),
            ("1rem", 16.0),
            ("1em", 16.0),
            ("72pt", 96.0),
            ("6pc", 96.0),
            ("1in", 96.0),
            ("2.54cm", 96.0),
            ("25.4mm", 96.0),
            ("101.6q", 96.0),
            ("1ch", 8.0),
            ("1ex", 8.0),
            ("1vw", 10.0),
            ("1vh", 10.0),
            ("1vmin", 10.0),
            ("1vmax", 10.0),
            ("0", 0.0),
        ] {
            let found = pixels(length).unwrap_or(f32::NAN);
            assert!((found - want).abs() < 0.001, "{length}: {found}");
        }
    }
}
